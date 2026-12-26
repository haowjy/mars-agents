use mars_schema::item::ItemKind;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::compiler::hooks::HookRank;
use crate::config::EffectiveConfig;
use crate::diagnostic::{DiagnosticCategory, DiagnosticCollector, DiagnosticLevel};
use crate::discover;
use crate::error::MarsError;
use crate::hash;
use crate::layer::{ClaimOrder, Layer};
use crate::lock::{CANONICAL_TARGET_ROOT, ItemId, LockIndex};
use crate::resolve::ResolvedGraph;
use crate::sync::kept_hooks::{InvalidDependencyHook, KeptHook};
use crate::sync::machine_local::ClaimKey;
use crate::sync::package_dir::PackageDir;
use crate::types::{ContentHash, DestPath, SourceName};
use mars_schema::names::{ItemName, RenameMap};
use mars_schema::selection::{Rename, renames_of};

#[derive(Debug, Clone)]
pub struct TargetState {
    pub items: IndexMap<DestPath, TargetItem>,
    // Selection is intent, not proof of installation. Keep it when an unmanaged
    // canonical path prunes `items` so post-sync lowering can report the missing winner.
    selected_hooks: IndexMap<DestPath, SelectedHook>,
    selected_mcp: Vec<SelectedMcp>,
    // Every hook that passed the package filters and visibility, kept even when no managed
    // target takes it: plugin diagnostics and the sync's skip report need that omission.
    accepted_hooks: Vec<crate::compiler::hooks::ParsedHookItem>,
    // What `select` and `machine_local` left out, for `.mars/machine.lock`.
    yielded_items: Vec<crate::lock::YieldedRecord>,
    // Project-package items (agents, skills, hooks, dir-backed MCP servers) that yielded to a
    // machine-local layer. `mars.lock` keeps their canonical `.mars` records, because without
    // them `mars sync --frozen` fails on a machine that has no such layer and installs them.
    displaced_items: Vec<TargetItem>,
    // Items left out whose source text is the winner's. Whether the winner stands in for them is
    // known only once package rules and renames are applied to both ([`Self::settle_copies`]).
    same_source: Vec<SameSource>,
    pub(super) kept_hooks: Vec<KeptHook>,
    // A dependency's MCP scan failed, so its servers are unknown: MCP records of the last
    // sync stay installed instead of being read as "wants no servers".
    pub(super) mcp_scan_failed: bool,
}

/// An item left out for another with the same source text.
#[derive(Debug, Clone)]
struct SameSource {
    item: TargetItem,
    /// What to say if the winner installs something else.
    otherwise: (DiagnosticLevel, String),
    same: (DiagnosticLevel, String),
}

#[derive(Debug, Clone)]
pub(crate) struct SelectedHook {
    pub(crate) dir: PackageDir,
    pub(crate) item: crate::compiler::hooks::ParsedHookItem,
    pub(crate) rank: HookRank,
}

#[derive(Debug, Clone)]
pub(super) struct SelectedMcp {
    pub(super) dir: PackageDir,
    pub(super) item: crate::compiler::mcp::ParsedMcpItem,
    /// The server's own directory, for a server that names it (`uses_dir_token`).
    installs: Option<TargetItem>,
}

/// One thing a source offers at one destination in `.mars/`, before [`TargetState::select`]
/// decides which source installs there.
pub(super) enum Candidate {
    Item(TargetItem),
    Hook {
        dir: PackageDir,
        item: TargetItem,
        parsed: crate::compiler::hooks::ParsedHookItem,
        /// An unmanaged path holds its place: it still wins the name, and installs nothing.
        blocked: bool,
    },
    Mcp(SelectedMcp),
}

impl Candidate {
    fn dest(&self) -> DestPath {
        match self {
            Self::Item(item) | Self::Hook { item, .. } => item.dest_path.clone(),
            Self::Mcp(server) => server.dir.canonical(),
        }
    }

    fn source(&self) -> &str {
        match self {
            Self::Item(item) | Self::Hook { item, .. } => item.source_name.as_str(),
            Self::Mcp(server) => &server.item.source_name,
        }
    }

    fn key(&self) -> ClaimKey {
        match self {
            Self::Item(item) => (
                item.id.kind,
                CANONICAL_TARGET_ROOT.to_string(),
                item.id.name.to_string(),
            ),
            Self::Hook { dir, .. } | Self::Mcp(SelectedMcp { dir, .. }) => {
                (dir.kind(), dir.target().to_string(), dir.name().to_string())
            }
        }
    }

    /// The `rename` that gave it its name.
    fn renamed(&self) -> Option<Renamed> {
        match self {
            Self::Item(item) => item.renamed,
            Self::Hook { .. } | Self::Mcp(_) => None,
        }
    }

    /// The item it installs, if it installs files.
    fn into_item(self) -> Option<TargetItem> {
        match self {
            Self::Item(item) | Self::Hook { item, .. } => Some(item),
            Self::Mcp(server) => server.installs,
        }
    }

    /// Whether both sources ship the same thing. For an agent or a skill that is not yet the same
    /// installed copy: see [`TargetState::settle_copies`].
    fn same_source(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Mcp(a), Self::Mcp(b)) => {
                let files = |server: &SelectedMcp| {
                    server
                        .installs
                        .as_ref()
                        .map(|item| item.source_hash.clone())
                };
                a.item.def == b.item.def && files(a) == files(b)
            }
            (
                Self::Item(a) | Self::Hook { item: a, .. },
                Self::Item(b) | Self::Hook { item: b, .. },
            ) => a.source_hash == b.source_hash,
            _ => false,
        }
    }
}

/// `skill `x``, or `hook `x` on `.claude`` for a kind that is chosen per target.
fn describe_claim((kind, target, name): &ClaimKey) -> String {
    let noun = match kind {
        ItemKind::McpServer => "MCP server".to_string(),
        kind => kind.to_string(),
    };
    if target == CANONICAL_TARGET_ROOT {
        format!("{noun} `{name}`")
    } else {
        format!("{noun} `{name}` on `{target}`")
    }
}

/// Everything the sources offer, the project's own items included.
#[derive(Default)]
pub(crate) struct Offered {
    pub(super) candidates: Vec<Candidate>,
    accepted_hooks: Vec<crate::compiler::hooks::ParsedHookItem>,
}

impl Offered {
    pub(super) fn item(&mut self, item: TargetItem) {
        self.candidates.push(Candidate::Item(item));
    }

    pub(super) fn accept_hook(&mut self, hook: &crate::compiler::hooks::ParsedHookItem) {
        self.accepted_hooks.push(hook.clone());
    }

    pub(super) fn hook(
        &mut self,
        target_root: &str,
        item: TargetItem,
        parsed: crate::compiler::hooks::ParsedHookItem,
        blocked: bool,
    ) {
        let dir = PackageDir::new(ItemKind::Hook, target_root, &parsed.def.name)
            .expect("a hook installs one directory per target");
        self.candidates.push(Candidate::Hook {
            dir,
            item,
            parsed,
            blocked,
        });
    }

    /// Offer `item` to each of `targets` it does not leave out.
    pub(super) fn mcp(
        &mut self,
        item: crate::compiler::mcp::ParsedMcpItem,
        targets: &[String],
        staged_dir: &Path,
        authored_dir: &Path,
        ignore_base: &Path,
    ) -> Result<(), MarsError> {
        let files = if item.uses_dir_token() {
            Some((
                ContentHash::from(hash::compute_hash(staged_dir, ItemKind::McpServer)?),
                build_item_ignore_meta(
                    ItemKind::McpServer,
                    staged_dir,
                    authored_dir,
                    ignore_base,
                    false,
                )?,
            ))
        } else {
            None
        };
        let source_name = SourceName::from(item.source_name.clone());
        for target_root in targets {
            if !item.def.targets.is_empty() && !item.def.targets.contains(target_root) {
                continue;
            }
            let dir = PackageDir::new(ItemKind::McpServer, target_root, &item.name)
                .expect("an MCP server installs one directory per target");
            let installs = files.as_ref().map(|(source_hash, ignore_meta)| {
                package_dir_target_item(
                    &dir,
                    staged_dir,
                    &source_name,
                    source_hash,
                    ignore_meta.clone(),
                )
            });
            self.candidates.push(Candidate::Mcp(SelectedMcp {
                dir,
                item: item.clone(),
                installs,
            }));
        }
        Ok(())
    }
}

impl TargetState {
    pub(crate) fn displaced_items(&self) -> &[TargetItem] {
        &self.displaced_items
    }

    /// The installed items, then the project items one of this machine's displaced: the renames and
    /// `[package.tools]` that shape what everyone else installs apply to those too.
    pub(crate) fn with_displaced(&self) -> impl Iterator<Item = &TargetItem> {
        self.items.values().chain(&self.displaced_items)
    }

    /// Every item whose installed text matters, installed or not: [`Self::with_displaced`], then
    /// the ones [`Self::settle_copies`] compares.
    pub(crate) fn with_left_out(&self) -> impl Iterator<Item = &TargetItem> {
        self.with_displaced()
            .chain(self.same_source.iter().map(|copy| &copy.item))
    }

    /// [`Self::with_left_out`], in the same order.
    pub(crate) fn with_left_out_mut(&mut self) -> impl Iterator<Item = &mut TargetItem> {
        self.items
            .values_mut()
            .chain(&mut self.displaced_items)
            .chain(self.same_source.iter_mut().map(|copy| &mut copy.item))
    }

    /// Report the items left out for one with the same source text. Two packages can ship one
    /// file and mean different things by it, through `[package.tools]` or a rename of what it
    /// names, so they are one copy only when what each installs is.
    pub(crate) fn settle_copies(&mut self, diag: &mut DiagnosticCollector) {
        for SameSource {
            item,
            otherwise,
            same,
        } in std::mem::take(&mut self.same_source)
        {
            // With the winner's place taken by an unmanaged file, that is what gets reported.
            let is_same = self
                .items
                .get(&item.dest_path)
                .is_none_or(|winner| winner.nameless_content() == item.nameless_content());
            let (level, why) = if is_same { same } else { otherwise };
            self.leave_out(&Candidate::Item(item), level, why, diag);
        }
    }

    fn leave_out(
        &mut self,
        loser: &Candidate,
        level: DiagnosticLevel,
        why: String,
        diag: &mut DiagnosticCollector,
    ) {
        let key = loser.key();
        self.yielded_items
            .push(crate::sync::machine_local::leave_out(
                diag,
                level,
                "provided-shadowed",
                key.clone(),
                loser.source(),
                describe_claim(&key),
                why,
            ));
    }

    /// Leave `path` to the unmanaged file there: the winning item is not installed, and the
    /// project item it displaced is not recorded in `mars.lock` as installed at that path, or the
    /// next sync would take the file for that item's and overwrite it.
    pub(crate) fn prune_collision(&mut self, path: &crate::types::DestPath) -> Option<TargetItem> {
        self.displaced_items.retain(|item| item.dest_path != *path);
        self.items.shift_remove(path)
    }

    pub(crate) fn kept_hooks(&self) -> &[KeptHook] {
        &self.kept_hooks
    }

    pub(crate) fn mcp_scan_failed(&self) -> bool {
        self.mcp_scan_failed
    }

    pub(crate) fn kept_dirs(&self) -> impl Iterator<Item = &PackageDir> {
        self.kept_hooks.iter().flat_map(|hook| &hook.dirs)
    }

    pub(crate) fn accepted_hooks(&self) -> &[crate::compiler::hooks::ParsedHookItem] {
        &self.accepted_hooks
    }

    /// Whether `hook` gave way to another source's of the same name on `target`, so nothing of it is
    /// installed or lost there.
    pub(crate) fn hook_yielded(
        &self,
        hook: &crate::compiler::hooks::ParsedHookItem,
        target: &str,
    ) -> bool {
        self.yielded_items.iter().any(|record| {
            record.kind == ItemKind::Hook
                && record.target == target
                && record.name == hook.def.name
                && record.source.as_str() == hook.source_name
        })
    }

    /// The (hook, managed target) pairs where `[hooks]` leaves something out and no copy of the
    /// hook is installed on the target. No item records them, so the lock keeps an empty
    /// one (`hook/<name>@<target>`): a change to the hook, or the target becoming new, is what
    /// makes the loss worth reporting again.
    pub(crate) fn unplaced_hook_losses<'a>(
        &'a self,
        managed_targets: &'a [String],
    ) -> impl Iterator<Item = (&'a crate::compiler::hooks::ParsedHookItem, &'a str)> {
        self.accepted_hooks
            .iter()
            .filter(|hook| hook.def.portable().is_some())
            .flat_map(move |hook| {
                managed_targets
                    .iter()
                    .map(String::as_str)
                    .filter(move |target| {
                        crate::layer::offered_to(&hook.source_name, ItemKind::Hook, target)
                            && !self.hook_yielded(hook, target)
                            && self.placed_hook(hook, target).is_none()
                            && !hook.def.skips_for(target).is_empty()
                    })
                    .map(move |target| (hook, target))
            })
    }

    /// The directory that installs `hook` on `target`, if any.
    pub(crate) fn placed_hook(
        &self,
        hook: &crate::compiler::hooks::ParsedHookItem,
        target: &str,
    ) -> Option<&PackageDir> {
        self.selected_hooks_for_target(target)
            .find(|placed| {
                placed.item.source_name == hook.source_name && placed.item.def.name == hook.def.name
            })
            .map(|placed| &placed.dir)
    }

    /// The one pass that decides which source installs each name: of the candidates at one
    /// destination, the first in `order` (`layer::ClaimOrder`) is installed and each other is left
    /// out, with one diagnostic and a record for the lock.
    ///
    /// When this machine's own content wins (the user level's `.mars-src`, a host's), the project
    /// package that would have won without it is kept in `displaced_items`, so `mars.lock` records
    /// the same item on every machine.
    fn select(
        &mut self,
        offered: Vec<Candidate>,
        renames: &[Rename],
        order: &ClaimOrder<'_>,
        config: &EffectiveConfig,
        managed_targets: &[String],
        diag: &mut DiagnosticCollector,
    ) -> Result<(), MarsError> {
        let mut contests: IndexMap<DestPath, Vec<Candidate>> = IndexMap::new();
        for candidate in offered {
            contests
                .entry(candidate.dest())
                .or_default()
                .push(candidate);
        }
        for (dest, mut contest) in contests {
            refuse_ambiguous(&dest, &contest, order)?;
            contest.sort_by(|a, b| {
                let rank = |candidate: &Candidate| candidate.renamed().and_then(Renamed::rank);
                order
                    .rank(a.source())
                    .cmp(&order.rank(b.source()))
                    .then_with(|| rank(a).cmp(&rank(b)))
            });
            let mut contest = contest.into_iter();
            let winner = contest.next().expect("a contest has a candidate");
            let mut displaces = crate::layer::is_machine_local(winner.source());
            let mut without_copy = targets_without_copy(&winner, managed_targets);
            for loser in contest {
                // The first loser written to a target would be there without the winner.
                let (no_copy, rest) = without_copy.into_iter().partition::<Vec<_>, _>(|target| {
                    crate::layer::offered_to(loser.source(), loser.key().0, target)
                });
                without_copy = rest;
                let otherwise = left_out_because(&winner, &loser, &no_copy, renames, order, config);
                // An identical winner is no copy on a target it is not written to.
                let same = if no_copy.is_empty() {
                    (
                        DiagnosticLevel::Info,
                        format!("{} provides the same copy", winner_label(&winner, order)),
                    )
                } else {
                    otherwise.clone()
                };
                match &loser {
                    _ if !winner.same_source(&loser) => {
                        self.leave_out(&loser, otherwise.0, otherwise.1, diag);
                    }
                    Candidate::Item(item) => self.same_source.push(SameSource {
                        item: item.clone(),
                        otherwise,
                        same,
                    }),
                    _ => self.leave_out(&loser, same.0, same.1, diag),
                }
                if displaces && order.layer(loser.source()) == Layer::Project {
                    displaces = false;
                    self.displaced_items.extend(loser.into_item());
                }
            }
            self.install(winner, order);
        }
        self.selected_mcp
            .sort_by(|a, b| a.item.name.cmp(&b.item.name));
        Ok(())
    }

    fn install(&mut self, winner: Candidate, order: &ClaimOrder<'_>) {
        let dest = winner.dest();
        let item = match winner {
            Candidate::Item(item) => Some(item),
            Candidate::Hook {
                dir,
                item,
                parsed,
                blocked,
            } => {
                let rank = HookRank::new(order, &parsed.source_name, parsed.def.order);
                self.selected_hooks.insert(
                    dest.clone(),
                    SelectedHook {
                        dir,
                        item: parsed,
                        rank,
                    },
                );
                (!blocked).then_some(item)
            }
            Candidate::Mcp(server) => {
                let item = server.installs.clone();
                self.selected_mcp.push(server);
                item
            }
        };
        if let Some(item) = item {
            self.items.insert(dest, item);
        }
    }

    /// What the claim rule and `machine_local` left out, with why, for the lock.
    pub(crate) fn yielded_items(&self) -> &[crate::lock::YieldedRecord] {
        &self.yielded_items
    }

    pub(crate) fn selected_hooks(&self) -> impl Iterator<Item = &SelectedHook> {
        self.selected_hooks.values()
    }

    pub(crate) fn selected_hooks_for_target(
        &self,
        target_root: &str,
    ) -> impl Iterator<Item = &SelectedHook> {
        self.selected_hooks
            .values()
            .filter(move |hook| hook.dir.belongs_to(target_root))
    }

    /// Every selected server, one record per receiving target. Callers that
    /// report something about the server itself must deduplicate.
    pub(crate) fn selected_mcp(
        &self,
    ) -> impl Iterator<Item = (&PackageDir, &crate::compiler::mcp::ParsedMcpItem)> {
        self.selected_mcp
            .iter()
            .map(|selected| (&selected.dir, &selected.item))
    }

    pub(crate) fn selected_mcp_targets(&self) -> impl Iterator<Item = &str> {
        self.selected_mcp
            .iter()
            .map(|selected| selected.dir.target())
    }

    pub(crate) fn selected_mcp_for_target(
        &self,
        target_root: &str,
    ) -> impl Iterator<Item = (&PackageDir, &crate::compiler::mcp::ParsedMcpItem)> {
        self.selected_mcp
            .iter()
            .filter(move |selected| selected.dir.belongs_to(target_root))
            .map(|selected| (&selected.dir, &selected.item))
    }
}

#[derive(Debug, Clone)]
pub struct TargetItem {
    pub id: ItemId,
    pub source_name: SourceName,
    pub source_path: PathBuf,
    pub dest_path: DestPath,
    pub source_hash: ContentHash,
    pub is_flat_skill: bool,
    pub rewritten_content: Option<String>,
    /// Covering ancestor `.gitignore` layers and shipped file list for directory items.
    pub(crate) ignore_meta: Option<crate::fs::ignore::InstalledItemIgnore>,
    /// The `rename` that gave it its name, if one did.
    pub(crate) renamed: Option<Renamed>,
}

/// Whose `rename` named an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Renamed {
    /// The entry of the project (of the user level, for its own packages).
    ByEntry,
    /// A package's entry, by its place in `SelectionResult::renames`, nearest first.
    ByPackage(usize),
}

impl Renamed {
    /// Which of one source's items at one destination is first: one no package put there, then the
    /// nearest package's.
    pub(super) fn rank(self) -> Option<usize> {
        match self {
            Self::ByEntry => None,
            Self::ByPackage(place) => Some(place),
        }
    }
}

impl TargetItem {
    /// The text of an Agent, or of a skill's `SKILL.md`, as the sync installs it. An unreadable
    /// file fails or warns where the item is installed.
    pub(crate) fn content(&self) -> String {
        match &self.rewritten_content {
            Some(content) => content.clone(),
            None if self.id.kind == ItemKind::Skill => {
                std::fs::read_to_string(self.source_path.join("SKILL.md")).unwrap_or_default()
            }
            None => std::fs::read_to_string(&self.source_path).unwrap_or_default(),
        }
    }

    /// [`Self::content`] without its `name`, which the file's place gives it and a rename rewrites.
    fn nameless_content(&self) -> String {
        let content = self.content();
        match mars_schema::frontmatter::parse(&content) {
            Ok(mut frontmatter) => {
                frontmatter.remove("name");
                frontmatter.render()
            }
            Err(_) => content,
        }
    }

    pub(crate) fn expected_installed_hash(&self) -> Result<ContentHash, MarsError> {
        let Some(content) = &self.rewritten_content else {
            return Ok(self.source_hash.clone());
        };
        let hash = match self.id.kind {
            ItemKind::Skill => crate::hash::compute_skill_hash_with_override(
                &self.source_path,
                "SKILL.md",
                content.as_bytes(),
                if self.is_flat_skill {
                    crate::fs::FLAT_SKILL_EXCLUDED_TOP_LEVEL
                } else {
                    &[]
                },
            )?,
            _ => crate::hash::hash_bytes(content.as_bytes()),
        };
        Ok(ContentHash::from(hash))
    }
}

/// A name an item had, or a package's `rename` gave it, and the name it installs under.
#[derive(Debug, Clone)]
pub struct ExplicitRename {
    pub original_name: ItemName,
    pub new_name: ItemName,
    /// The item's source.
    pub source_name: SourceName,
    pub kind: ItemKind,
    /// The package whose references mean this item by `original_name`, whatever else has that name:
    /// the item's own source, or the package whose `rename` chose it.
    pub follower: SourceName,
}

/// The target, the renames in claim order, and the hooks that could not be read.
pub(crate) type CollectedTarget = (TargetState, Vec<ExplicitRename>, Vec<InvalidDependencyHook>);

/// Refuse a destination the order can't settle: two items of one source, two kinds, or two
/// `rename`s of one layer that name it. A package's `rename` is never the cause, because the user
/// can't correct it: what it puts there comes after the source's other items.
fn refuse_ambiguous(
    dest: &DestPath,
    contest: &[Candidate],
    order: &ClaimOrder<'_>,
) -> Result<(), MarsError> {
    let renamed = |candidate: &Candidate| candidate.renamed() == Some(Renamed::ByEntry);
    let by_package =
        |candidate: &Candidate| matches!(candidate.renamed(), Some(Renamed::ByPackage(_)));
    for (index, first) in contest.iter().enumerate() {
        for second in &contest[index + 1..] {
            if (first.source() == second.source() && !by_package(first) && !by_package(second))
                || first.key().0 != second.key().0
                || (order.layer(first.source()) == order.layer(second.source())
                    && renamed(first)
                    && renamed(second))
            {
                return Err(MarsError::Collision {
                    item: format!("{} at `{dest}`", describe_claim(&second.key())),
                    source_a: first.source().to_string(),
                    source_b: second.source().to_string(),
                });
            }
        }
    }
    Ok(())
}

/// The source of `winner`, as a reason names it.
fn winner_label(winner: &Candidate, order: &ClaimOrder<'_>) -> String {
    match order.layer(winner.source()) {
        Layer::Own => crate::layout::root_noun().to_string(),
        Layer::Project => format!("`{}`", winner.source()),
        Layer::UserOwn | Layer::Host | Layer::User => crate::layer::source_label(winner.source()),
    }
}

/// The managed targets that get no copy of `winner` though it holds the name for every target: a
/// host's skill is written only where the host's content goes (`layer::offered_to`). Bootstrap docs
/// are copied to no target, and hooks and MCP servers are chosen for each target on its own.
fn targets_without_copy<'t>(winner: &Candidate, managed_targets: &'t [String]) -> Vec<&'t String> {
    let kind = winner.key().0;
    if kind != ItemKind::Skill {
        return Vec::new();
    }
    managed_targets
        .iter()
        .filter(|target| !crate::layer::offered_to(winner.source(), kind, target))
        .collect()
}

/// Why `loser` is not installed when `winner` is something else. Nothing is lost when the user
/// level or a host is meant to stand in for it, unless it stands in on only some targets and the
/// targets in `no_copy` are left with nothing; anything else is a loss, with how to undo it.
fn left_out_because(
    winner: &Candidate,
    loser: &Candidate,
    no_copy: &[&String],
    renames: &[Rename],
    order: &ClaimOrder<'_>,
    config: &EffectiveConfig,
) -> (DiagnosticLevel, String) {
    let by = winner_label(winner, order);
    let undo = given_name(loser, renames) + &keep_or_silence(loser, config);
    if !no_copy.is_empty() {
        let targets: Vec<String> = no_copy.iter().map(|target| format!("`{target}`")).collect();
        return (
            DiagnosticLevel::Warning,
            format!(
                "{by} provides it, but not to {}, so no copy is installed there{undo}",
                targets.join(" or "),
            ),
        );
    }
    if matches!(order.layer(winner.source()), Layer::UserOwn | Layer::Host)
        || order.layer(loser.source()) == Layer::Host
    {
        return (DiagnosticLevel::Info, format!("{by} provides it"));
    }
    (
        DiagnosticLevel::Warning,
        format!("{by} also provides it{undo}"),
    )
}

/// Which item `loser` is, when a package's `rename` gave it the name: the user's own `rename` takes
/// the item's own.
fn given_name(loser: &Candidate, renames: &[Rename]) -> String {
    let Some(Renamed::ByPackage(place)) = loser.renamed() else {
        return String::new();
    };
    let rename = &renames[place];
    format!(
        "; it is `{}` there, and `{}` gives it this name",
        rename.slug,
        crate::layer::source_label(rename.by.as_deref().unwrap_or_default())
    )
}

/// What the user can write to install a left-out item under another name, or to stop hearing
/// about it. Only what works for that source: a hook or an MCP server takes only `exclude`, an entry that picks its items can't also `exclude`, and a package
/// only another package depends on has no entry to write them in yet.
fn keep_or_silence(loser: &Candidate, config: &EffectiveConfig) -> String {
    let source = loser.source();
    let (name, file) = match Layer::of(source) {
        Layer::UserOwn => {
            return ". To keep both, rename yours in the user level's `.mars-src`".to_string();
        }
        Layer::User => (
            &source[crate::layer::USER_PREFIX.len()..],
            "the user level's mars.toml",
        ),
        Layer::Own | Layer::Host | Layer::Project => (source, "mars.toml"),
    };
    let entry = config.dependencies.get(source);
    let rename = RenamableKind::of(loser.key().0).is_some();
    let exclude = entry.is_none_or(|entry| entry.filter.takes_package());
    let how = match (loser, rename, exclude) {
        (_, true, true) => "`rename` it to keep both, or `exclude` it to silence this".to_string(),
        (_, true, false) => "`rename` it to keep both".to_string(),
        // The bare name would not exclude a server.
        (Candidate::Mcp(server), _, true) => format!(
            "write `exclude = [\"{}\"]` to silence this",
            server.item.package_path()
        ),
        (_, false, true) => "`exclude` it to silence this".to_string(),
        (_, false, false) => return String::new(),
    };
    let table = format!("`[dependencies.{}]`", toml_edit::Key::new(name));
    match entry {
        Some(_) => format!(". Under {table} in {file}, {how}"),
        None => format!(". Add `{name}` to {file} as its own {table}, and there {how}"),
    }
}

/// Take the names ending in `__<host>` of a host present at sync away from everyone but hosts. The
/// project's own item is an `Error`, one per item, and stays offered: the sync fails. A
/// dependency's or user-level item is left out, with a warning and the record returned.
fn refuse_reserved_host_suffixes(
    offered: &mut Offered,
    own_names: Vec<(ItemKind, ItemName)>,
    order: &ClaimOrder<'_>,
    present_hosts: &[&str],
    diag: &mut DiagnosticCollector,
) -> Vec<crate::lock::YieldedRecord> {
    let reserved_for = |name: &str| crate::layer::reserved_host_suffix(name, present_hosts);
    let keeps = |source: &str| matches!(order.layer(source), Layer::Own | Layer::Host);

    for (kind, name) in own_names {
        if let Some(host) = reserved_for(&name) {
            diag.error_with_category(
                "reserved-host-suffix",
                format!(
                    "{kind} `{name}` from the project uses the reserved suffix `__{host}` \
                     (reserved for host `{host}`); rename it"
                ),
                DiagnosticCategory::Validation,
            );
        }
    }

    let mut left_out = Vec::new();
    offered.candidates.retain(|candidate| {
        let key = candidate.key();
        let source = candidate.source();
        let Some(host) = reserved_for(&key.2).filter(|_| !keeps(source)) else {
            return true;
        };
        let what = describe_claim(&key);
        left_out.push(crate::sync::machine_local::leave_out(
            diag,
            DiagnosticLevel::Warning,
            "reserved-host-suffix",
            key,
            source,
            what,
            format!("the suffix `__{host}` is reserved for host `{host}`; rename it"),
        ));
        false
    });
    // A hook accepted for a target it claims nothing on is left out with its claims.
    offered
        .accepted_hooks
        .retain(|hook| keeps(&hook.source_name) || reserved_for(&hook.def.name).is_none());
    left_out
}

/// The target of one resolved graph. `local_source` names the consumer's own package, whose items
/// win every name: sync's is `_self`, which `own` offers because it is no graph node, returning the
/// name of each item, installed on a target or not; a plugin build's is its root package.
pub(crate) fn build(
    graph: &ResolvedGraph,
    config: &EffectiveConfig,
    local_source: &SourceName,
    diag: &mut DiagnosticCollector,
    own: impl FnOnce(
        &mut Offered,
        &mut DiagnosticCollector,
    ) -> Result<Vec<(ItemKind, ItemName)>, MarsError>,
) -> Result<CollectedTarget, MarsError> {
    let mut offered = Offered::default();
    let mut mcp_scan_failed = false;
    let mut invalid_hooks = Vec::new();
    let mut explicit_renames = Vec::new();
    let managed_target_roots = crate::config::targets::managed_targets(&config.project.settings);
    let order = ClaimOrder::new(graph, &config.dependencies, local_source.as_str());

    let selected: HashSet<(&str, ItemKind, &str)> = graph
        .selection
        .items
        .iter()
        .filter_map(|item| Some((item.package.as_deref()?, item.kind, item.slug.as_str())))
        .collect();
    let selected_servers: HashSet<(&str, &str)> = graph
        .selection
        .items
        .iter()
        .filter(|item| item.kind == ItemKind::McpServer)
        .filter_map(|item| Some((item.package.as_deref()?, item.path.as_str())))
        .collect();

    for source_name in &graph.order {
        let node = &graph.nodes[source_name];
        let stop_root = node
            .fetch_url
            .is_some()
            .then_some(node.rooted_ref.checkout_root.as_path());
        let ignore_base =
            crate::fs::ignore::resolve_ignore_base_root(&node.rooted_ref.authored_root, stop_root);
        let source_config = config.dependencies.get(source_name);
        let offered_hook_targets: Vec<String> = managed_target_roots
            .iter()
            .filter(|target| crate::layer::offered_to(source_name.as_str(), ItemKind::Hook, target))
            .cloned()
            .collect();
        let offered_mcp_targets: Vec<String> = mcp_config_targets(&managed_target_roots)
            .into_iter()
            .filter(|target| {
                crate::layer::offered_to(source_name.as_str(), ItemKind::McpServer, target)
            })
            .collect();

        // Removed hook schemas are a compatibility error even when dependency
        // filters select no hook. Discovery also supplies the hooks for filters,
        // avoiding a second hook.toml parse. Any other invalid `hook.toml` leaves
        // its hook out and the sync going: see `kept_hooks::settle`.
        let hook_results = crate::compiler::hooks::discover_resolved_hook_items(
            node,
            source_name,
            &offered_hook_targets,
            diag,
        )?;
        let mut parsed_hooks = Vec::new();
        for result in hook_results {
            match result {
                Ok(hook) => parsed_hooks.push(hook),
                // A hook the consumer filtered out or is not shown is not theirs to hear about,
                // and keeps nothing.
                Err(invalid)
                    if invalid.exported != Some(false)
                        && selected.contains(&(
                            source_name.as_str(),
                            ItemKind::Hook,
                            invalid.slug.as_str(),
                        )) =>
                {
                    invalid_hooks.push(InvalidDependencyHook {
                        source_name: source_name.clone(),
                        source_path: crate::sync::kept_hooks::lock_source_path(
                            &node.rooted_ref.package_root,
                            &invalid.hook_dir,
                        ),
                        installed_names: invalid.installed_names,
                        visibility_unread: invalid.exported.is_none(),
                        rank: HookRank::new(&order, source_name.as_str(), invalid.order),
                        message: crate::compiler::hooks::error_message(invalid.error)
                            .trim_end()
                            .to_string(),
                    })
                }
                Err(_) => {}
            }
        }
        let discovered_hooks = parsed_hooks
            .iter()
            .map(|hook| hook.discovered_item(&node.rooted_ref.package_root))
            .collect::<Vec<_>>();
        let discovered = discover::package_items(
            &node.rooted_ref.package_root,
            Some(source_name.as_str()),
            &node.prepared,
            Some(&discovered_hooks),
            true,
            diag,
        )?;

        match crate::compiler::mcp::discover_mcp_items(
            &node.rooted_ref.package_root,
            source_name.as_str(),
            |path| selected_servers.contains(&(source_name.as_str(), path)),
            diag,
        ) {
            Ok(items) => {
                // `local` servers reach the package itself and the consumer that declares it;
                // `exported` ones reach every depth.
                let is_direct = order.depth(source_name.as_str()) <= 1;
                for item in items {
                    if is_direct || item.visibility == mars_schema::visibility::Visibility::Exported
                    {
                        let staged_dir = item.server_dir().to_path_buf();
                        let authored_dir = staged_dir
                            .strip_prefix(&node.rooted_ref.package_root)
                            .map(|rel| node.rooted_ref.authored_root.join(rel))
                            .unwrap_or_else(|_| staged_dir.clone());
                        offered.mcp(
                            item,
                            &offered_mcp_targets,
                            &staged_dir,
                            &authored_dir,
                            &ignore_base,
                        )?;
                    }
                }
            }
            Err(error) => {
                mcp_scan_failed = true;
                diag.warn(
                    "mcp-discover",
                    format!(
                        "failed to scan MCP items in `{}`: {error}; \
                         MCP servers installed by the last sync stay as they are",
                        crate::layer::source_label(source_name)
                    ),
                );
            }
        }

        let filtered = discovered.iter().filter(|item| {
            selected.contains(&(source_name.as_str(), item.id.kind, item.id.name.as_str()))
        });

        let renames = source_config.map(|source| &source.rename);

        for item in filtered {
            if item.id.kind == ItemKind::Hook {
                let hook_dir = node.rooted_ref.package_root.join(&item.source_path);
                let parsed = parsed_hooks
                    .iter()
                    .find(|hook| hook.hook_dir == hook_dir)
                    .expect("discovered hook directory has a parsed definition");
                if parsed.def.visibility != mars_schema::visibility::Visibility::Exported {
                    continue;
                }
                offered.accept_hook(parsed);
                let authored_dir = parsed
                    .hook_dir
                    .strip_prefix(&node.rooted_ref.package_root)
                    .map(|rel| node.rooted_ref.authored_root.join(rel))
                    .unwrap_or_else(|_| parsed.hook_dir.clone());
                let ignore_meta = build_item_ignore_meta(
                    ItemKind::Hook,
                    &parsed.hook_dir,
                    &authored_dir,
                    &ignore_base,
                    false,
                )?;
                for (target_name, _dest_path, target_item) in hook_target_items(
                    parsed,
                    &parsed.hook_dir,
                    source_name,
                    &offered_hook_targets,
                    ignore_meta.as_ref(),
                )? {
                    offered.hook(&target_name, target_item, parsed.clone(), false);
                }
                continue;
            }
            if !crate::layer::offered_to_store(
                source_name.as_str(),
                item.id.kind,
                &managed_target_roots,
            ) {
                continue;
            }
            let is_flat_skill =
                item.id.kind == ItemKind::Skill && item.source_path == Path::new(".");
            let source_content_path = node.rooted_ref.package_root.join(&item.source_path);
            let source_hash = if is_flat_skill {
                ContentHash::from(hash::compute_skill_hash_filtered(
                    &source_content_path,
                    crate::fs::FLAT_SKILL_EXCLUDED_TOP_LEVEL,
                )?)
            } else {
                ContentHash::from(hash::compute_hash(&source_content_path, item.id.kind)?)
            };

            let rename_kind = RenamableKind::of(item.id.kind)
                .expect("hooks and MCP servers install through PackageDir, not a rename");
            let (dest_name, dest_path, renamed) = name_item(
                rename_kind,
                &item.id.name,
                renames,
                source_name,
                &graph.selection.renames,
            )?;
            if renamed != Some(Renamed::ByEntry) {
                report_unusable_renames(graph, source_name, &item.id, diag);
            }
            if item.id.kind == ItemKind::Agent
                && let Err(message) = crate::target::validate_agent_filename(dest_name.as_str())
            {
                diag.error_with_category(
                    "invalid-agent-filename",
                    format!("{message}; skipping agent from source `{source_name}`"),
                    DiagnosticCategory::Validation,
                );
                continue;
            }
            if matches!(item.id.kind, ItemKind::Agent | ItemKind::Skill) {
                let own = std::iter::once((item.id.name.clone(), source_name.clone()));
                // A package that ships an item by the name it gives this one means its own.
                let chosen = renames_of(
                    &graph.selection.renames,
                    source_name,
                    item.id.kind,
                    &item.id.name,
                )
                .filter_map(|(_, rename)| Some((rename.name.as_deref()?, rename.by.as_deref()?)))
                .filter(|(name, by)| !selected.contains(&(*by, item.id.kind, *name)))
                .map(|(name, by)| (ItemName::from(name), SourceName::from(by)));
                explicit_renames.extend(
                    own.chain(chosen)
                        .filter(|(original_name, _)| *original_name != dest_name)
                        .map(|(original_name, follower)| ExplicitRename {
                            original_name,
                            new_name: dest_name.clone(),
                            source_name: source_name.clone(),
                            kind: item.id.kind,
                            follower,
                        }),
                );
            }

            let authored_item_dir = if item.id.kind == ItemKind::Skill {
                if is_flat_skill {
                    node.rooted_ref.authored_root.clone()
                } else {
                    let expected_output = format!(
                        "{}/SKILL.md",
                        crate::fs::ignore::slash_relative(&item.source_path)
                    );
                    node.prepared
                        .definitions
                        .iter()
                        .find(|def| def.output_path == expected_output)
                        .and_then(|def| def.skill_root.as_deref())
                        .map(|root| {
                            if root.is_empty() {
                                node.rooted_ref.authored_root.clone()
                            } else {
                                node.rooted_ref.authored_root.join(root)
                            }
                        })
                        .unwrap_or_else(|| node.rooted_ref.authored_root.join(&item.source_path))
                }
            } else {
                node.rooted_ref.authored_root.join(&item.source_path)
            };
            let ignore_meta = build_item_ignore_meta(
                item.id.kind,
                &source_content_path,
                &authored_item_dir,
                &ignore_base,
                is_flat_skill,
            )?;

            let target_item = TargetItem {
                id: ItemId {
                    kind: item.id.kind,
                    name: dest_name,
                },
                source_name: source_name.clone(),
                source_path: source_content_path,
                dest_path,
                source_hash,
                is_flat_skill,
                rewritten_content: None,
                ignore_meta,
                renamed,
            };

            offered.item(target_item);
        }
    }

    let own_names = own(&mut offered, diag)?;

    let present_hosts: Vec<&str> = graph
        .order
        .iter()
        .filter_map(|source| crate::layer::host_name(source.as_str()))
        .collect();
    let mut left_out = Vec::new();
    if !present_hosts.is_empty() {
        left_out.extend(refuse_reserved_host_suffixes(
            &mut offered,
            own_names,
            &order,
            &present_hosts,
            diag,
        ));
    }
    left_out.extend(crate::sync::machine_local::filter_literal_headers(
        &mut offered.candidates,
        diag,
    ));

    let mut target = TargetState {
        items: IndexMap::new(),
        selected_hooks: IndexMap::new(),
        selected_mcp: Vec::new(),
        accepted_hooks: offered.accepted_hooks,
        yielded_items: left_out,
        displaced_items: Vec::new(),
        same_source: Vec::new(),
        kept_hooks: Vec::new(),
        mcp_scan_failed,
    };
    // Among one source's: its own slugs, then the names packages gave, nearest first.
    explicit_renames.sort_by(|a, b| {
        let given = |rename: &ExplicitRename| rename.follower != rename.source_name;
        order
            .rank(&a.source_name)
            .cmp(&order.rank(&b.source_name))
            .then_with(|| given(a).cmp(&given(b)))
            .then_with(|| order.rank(&a.follower).cmp(&order.rank(&b.follower)))
    });
    target.select(
        offered.candidates,
        &graph.selection.renames,
        &order,
        config,
        &managed_target_roots,
        diag,
    )?;

    Ok((target, explicit_renames, invalid_hooks))
}

pub(crate) fn mcp_config_targets(managed_targets: &[String]) -> Vec<String> {
    managed_targets
        .iter()
        .filter(|target| crate::target::spec(target).is_some_and(|spec| spec.mcp.is_some()))
        .cloned()
        .collect()
}

pub(crate) fn hook_checksum(
    parsed: &crate::compiler::hooks::ParsedHookItem,
) -> Result<ContentHash, MarsError> {
    Ok(ContentHash::from(hash::compute_hash(
        &parsed.hook_dir,
        ItemKind::Hook,
    )?))
}

pub(crate) fn hook_target_items(
    parsed: &crate::compiler::hooks::ParsedHookItem,
    staged_dir: &Path,
    source_name: &SourceName,
    managed_targets: &[String],
    ignore_meta: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> Result<Vec<(String, DestPath, TargetItem)>, MarsError> {
    let target_roots = parsed
        .def
        .select(managed_targets)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let source_hash = ContentHash::from(hash::compute_hash(staged_dir, ItemKind::Hook)?);
    Ok(target_roots
        .into_iter()
        .map(|target_root| {
            let dir = PackageDir::new(ItemKind::Hook, &target_root, &parsed.def.name)
                .expect("a hook installs one directory per target");
            let dest_path = dir.canonical();
            let target_item = package_dir_target_item(
                &dir,
                staged_dir,
                source_name,
                &source_hash,
                ignore_meta.cloned(),
            );
            (target_root, dest_path, target_item)
        })
        .collect())
}

pub(crate) fn build_item_ignore_meta(
    kind: ItemKind,
    staged_dir: &Path,
    authored_dir: &Path,
    ignore_base: &Path,
    is_flat_skill: bool,
) -> Result<Option<crate::fs::ignore::InstalledItemIgnore>, MarsError> {
    if kind == ItemKind::Agent || !staged_dir.is_dir() {
        return Ok(None);
    }
    let excluded = if is_flat_skill {
        crate::fs::FLAT_SKILL_EXCLUDED_TOP_LEVEL
    } else {
        &[]
    };
    let shipped = crate::fs::ignore::collect_shipped_files(staged_dir, excluded)?;
    let (item_rel, ancestor_ignores) =
        crate::fs::ignore::collect_ancestor_ignores_from_base(authored_dir, ignore_base);
    Ok(Some(crate::fs::ignore::InstalledItemIgnore::new(
        item_rel,
        ancestor_ignores,
        shipped,
    )))
}

pub(crate) fn package_dir_target_item(
    dir: &PackageDir,
    source_dir: &Path,
    source_name: &SourceName,
    source_hash: &ContentHash,
    ignore_meta: Option<crate::fs::ignore::InstalledItemIgnore>,
) -> TargetItem {
    TargetItem {
        id: ItemId {
            kind: dir.kind(),
            name: dir.lock_name().into(),
        },
        source_name: source_name.clone(),
        source_path: source_dir.to_path_buf(),
        dest_path: dir.canonical(),
        source_hash: source_hash.clone(),
        is_flat_skill: false,
        rewritten_content: None,
        ignore_meta,
        renamed: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmanagedCollision {
    pub source_name: SourceName,
    pub path: DestPath,
}

pub(crate) fn check_unmanaged_collisions(
    install_target: &Path,
    owns: &LockIndex,
    target: &TargetState,
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    force: bool,
) -> Vec<UnmanagedCollision> {
    target
        .items
        .values()
        .filter(|target_item| {
            unmanaged_collision(install_target, owns, target_item, ignore_rules, force)
        })
        .map(|target_item| UnmanagedCollision {
            source_name: target_item.source_name.clone(),
            path: target_item.dest_path.clone(),
        })
        .collect()
}

fn unmanaged_collision(
    install_target: &Path,
    owns: &LockIndex,
    target_item: &TargetItem,
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    force: bool,
) -> bool {
    if owns.contains_installed_output(CANONICAL_TARGET_ROOT, &target_item.dest_path) {
        return false;
    }

    let disk_path = target_item.dest_path.resolve(install_target);
    if !disk_path.exists() || force {
        return false;
    }
    // Disk content matching what we'd install is a partial prior install (crash
    // recovery), not an unmanaged user file. Safe to overwrite.
    let incoming = target_item
        .ignore_meta
        .as_ref()
        .map(|meta| (meta, target_item.source_path.as_path()));
    let matches_install = hash::compute_installed_hash(
        target_item.dest_path.as_str(),
        &disk_path,
        target_item.id.kind,
        ignore_rules,
        incoming,
        None,
    )
    .is_ok_and(|hash| {
        target_item
            .expected_installed_hash()
            .is_ok_and(|expected| hash == expected)
    });
    !matches_install
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenamableKind {
    Agent,
    Skill,
    BootstrapDoc,
}

impl RenamableKind {
    pub(crate) fn of(kind: ItemKind) -> Option<Self> {
        match kind {
            ItemKind::Agent => Some(Self::Agent),
            ItemKind::Skill => Some(Self::Skill),
            ItemKind::BootstrapDoc => Some(Self::BootstrapDoc),
            ItemKind::Hook | ItemKind::McpServer => None,
        }
    }

    fn item_kind(self) -> ItemKind {
        match self {
            Self::Agent => ItemKind::Agent,
            Self::Skill => ItemKind::Skill,
            Self::BootstrapDoc => ItemKind::BootstrapDoc,
        }
    }
}

pub(crate) fn apply_item_rename(
    kind: RenamableKind,
    item_name: &str,
    renames: &RenameMap,
    source_name: &SourceName,
) -> Result<(ItemName, DestPath), MarsError> {
    let dest_path = match renames.rule(kind.item_kind(), item_name) {
        Some(value) => parse_rename_dest(kind, value.as_str(), source_name)?,
        None => default_dest_path(kind, item_name),
    };

    Ok((
        ItemName::from(dest_path.item_name(kind.item_kind())),
        dest_path,
    ))
}

/// The name an item of `source` installs under and where: by `entry`, the `rename` of the source's
/// own entry in the config, else by the nearest package that renames it, else its slug.
pub(crate) fn name_item(
    kind: RenamableKind,
    slug: &str,
    entry: Option<&RenameMap>,
    source: &SourceName,
    renames: &[Rename],
) -> Result<(ItemName, DestPath, Option<Renamed>), MarsError> {
    if let Some(entry) = entry.filter(|entry| entry.rule(kind.item_kind(), slug).is_some()) {
        let (name, dest) = apply_item_rename(kind, slug, entry, source)?;
        let renamed = (name != slug).then_some(Renamed::ByEntry);
        return Ok((name, dest, renamed));
    }
    let by_package = renames_of(renames, source, kind.item_kind(), slug)
        .filter(|(_, rename)| rename.by.is_some())
        .find_map(|(place, rename)| Some((place, rename.name.as_deref()?)));
    let (name, renamed) = match by_package {
        Some((place, name)) => (name, (name != slug).then_some(Renamed::ByPackage(place))),
        None => (slug, None),
    };
    Ok((ItemName::from(name), default_dest_path(kind, name), renamed))
}

/// Report each package's `rename` that names no place for the item, up to the one that names it.
fn report_unusable_renames(
    graph: &ResolvedGraph,
    source: &SourceName,
    item: &ItemId,
    diag: &mut DiagnosticCollector,
) {
    for rename in renames_of(&graph.selection.renames, source, item.kind, &item.name)
        .map(|(_, rename)| rename)
        .filter(|rename| rename.by.is_some())
        .take_while(|rename| rename.name.is_none())
    {
        let by = rename.by.as_deref().unwrap_or_default();
        diag.hold_warning(
            crate::lock::RecordRef::Dependency(by.to_string()),
            "package-rename-unusable",
            format!(
                "`{}` renames {} `{}` of `{}` to `{}`, which is not a name for one, so that `rename` is ignored",
                crate::layer::source_label(by),
                item.kind,
                item.name,
                crate::layer::source_label(source),
                rename.value,
            ),
        );
    }
}

/// Uses string formatting to guarantee forward slashes on all platforms.
pub(crate) fn default_dest_path(kind: RenamableKind, name: &str) -> DestPath {
    mars_schema::names::install_path(kind.item_kind(), name)
        .and_then(|path| DestPath::new(path).ok())
        .expect("internal default path is always valid")
}

pub(crate) fn parse_rename_dest(
    kind: RenamableKind,
    rename_value: &str,
    source_name: &SourceName,
) -> Result<DestPath, MarsError> {
    let normalized = rename_value.replace('\\', "/");
    let has_prefix = normalized.starts_with("agents/")
        || normalized.starts_with("skills/")
        || normalized.starts_with("hooks/")
        || normalized.starts_with("mcp/")
        || normalized.starts_with("bootstrap/");
    let has_parent = normalized.contains('/');

    if has_prefix || has_parent {
        let dest = if kind == RenamableKind::BootstrapDoc && !normalized.ends_with("/BOOTSTRAP.md")
        {
            format!("{normalized}/BOOTSTRAP.md")
        } else {
            normalized.clone()
        };
        return DestPath::new(&dest).map_err(|e| MarsError::Source {
            source_name: source_name.to_string(),
            message: format!("invalid rename destination `{rename_value}`: {e}"),
        });
    }

    let path_str = match kind {
        RenamableKind::Agent => {
            if normalized.ends_with(".md") {
                format!("agents/{normalized}")
            } else {
                format!("agents/{normalized}.md")
            }
        }
        RenamableKind::Skill => format!("skills/{normalized}"),
        RenamableKind::BootstrapDoc => format!("bootstrap/{normalized}/BOOTSTRAP.md"),
    };
    DestPath::new(path_str).map_err(|e| MarsError::Source {
        source_name: source_name.to_string(),
        message: format!("invalid rename destination `{rename_value}`: {e}"),
    })
}

#[cfg(test)]
mod tests;
