use mars_schema::item::ItemKind;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::config::EffectiveConfig;
use crate::diagnostic::{DiagnosticCategory, DiagnosticCollector, DiagnosticLevel};
use crate::discover;
use crate::error::MarsError;
use crate::hash;
use crate::lock::{CANONICAL_TARGET_ROOT, ItemId, LockIndex};
use crate::resolve::ResolvedGraph;
use crate::sync::kept_hooks::{InvalidDependencyHook, KeptHook};
use crate::sync::package_dir::PackageDir;
use crate::types::{ContentHash, DestPath, SourceName};
use mars_schema::names::{ItemName, RenameMap};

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
    // `(target, source name, hook name)` of a hook that gave way to a better-ranked layer on
    // that target. The hook stays accepted for the targets it yields on nowhere else.
    yielded_hooks: HashSet<(String, String, String)>,
    // What the yield pass and `machine_local` left out, for `.mars/machine.lock`.
    yielded_items: Vec<crate::lock::YieldedRecord>,
    // Project-package items (agents, skills, hooks, dir-backed MCP servers) that yielded to a
    // machine-local layer, kept so `mars.lock` retains their canonical `.mars` records while
    // `machine.lock` holds the machine-local winner's.
    displaced_items: Vec<TargetItem>,
    pub(super) kept_hooks: Vec<KeptHook>,
    // A dependency's MCP scan failed, so its servers are unknown: MCP records of the last
    // sync stay installed instead of being read as "wants no servers".
    pub(super) mcp_scan_failed: bool,
}

/// A hook a source offers one target, before the yield pass decides it.
pub(super) struct HookClaim {
    pub(super) target_name: String,
    pub(super) item: TargetItem,
    pub(super) parsed: crate::compiler::hooks::ParsedHookItem,
}

#[derive(Debug, Clone)]
struct SelectedHook {
    dir: PackageDir,
    item: crate::compiler::hooks::ParsedHookItem,
}

#[derive(Debug, Clone)]
pub(super) struct SelectedMcp {
    pub(super) dir: PackageDir,
    pub(super) item: crate::compiler::mcp::ParsedMcpItem,
    pub(super) staged_dir: PathBuf,
    pub(super) authored_dir: PathBuf,
    pub(super) ignore_base: PathBuf,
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

    pub(crate) fn with_displaced_mut(&mut self) -> impl Iterator<Item = &mut TargetItem> {
        self.items.values_mut().chain(&mut self.displaced_items)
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

    /// Whether `hook` gave way to a package's of the same name on `target`, so nothing of it is
    /// installed or lost there.
    pub(crate) fn hook_yielded(
        &self,
        hook: &crate::compiler::hooks::ParsedHookItem,
        target: &str,
    ) -> bool {
        self.yielded_hooks.contains(&(
            target.to_string(),
            hook.source_name.to_string(),
            hook.def.name.to_string(),
        ))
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
            .find(|(_, placed)| {
                placed.source_name == hook.source_name && placed.def.name == hook.def.name
            })
            .map(|(dir, _)| dir)
    }

    /// The one pass where a layer's content yields to a better layer's (`layer::yielded`): after
    /// within-layer collision renames, an agent, skill, hook or MCP server that a better-ranked
    /// layer also has on the same target is dropped, with one diagnostic.
    ///
    /// Rank order (`crate::layer::Layer::rank`), the same for every kind: project own (`Own`),
    /// then user-level own (`UserOwn`), then host (`Host`), then project dependencies (`Project`),
    /// then user-level packages (`User`). A project-package item that yields to `UserOwn` or
    /// `Host` is kept in `displaced_items` so `mars.lock` records its canonical `.mars` output.
    fn select_and_yield(
        &mut self,
        collected: &mut Vec<TargetItem>,
        renamed_claims: &[(crate::sync::machine_local::ClaimKey, crate::layer::Layer)],
        collision_renames: &[CollisionRename],
        claims: Vec<HookClaim>,
        project: &crate::sync::machine_local::ProjectClaims,
        diag: &mut DiagnosticCollector,
    ) -> Result<(), MarsError> {
        use crate::layer::{Layer, yielded};
        use crate::sync::machine_local::ClaimKey;
        use DiagnosticLevel::{Info, Warning};

        // An item contends under the name it had before a within-layer collision renamed it, so
        // a better layer's claim on that name still drops every renamed copy. The one exception
        // is a project package's renamed copy, which yields only under its own name: other items
        // may reference it.
        let original_names: HashMap<(&SourceName, ItemKind, &ItemName), &ItemName> =
            collision_renames
                .iter()
                .filter(|rename| Layer::of(&rename.source_name) != Layer::Project)
                .map(|rename| {
                    (
                        (&rename.source_name, rename.kind, &rename.new_name),
                        &rename.original_name,
                    )
                })
                .collect();
        let item_key = |item: &TargetItem| -> ClaimKey {
            let name = match original_names.get(&(&item.source_name, item.id.kind, &item.id.name)) {
                Some(original) => original.to_string(),
                None => item.dest_path.item_name(item.id.kind),
            };
            (
                item.id.kind,
                crate::lock::CANONICAL_TARGET_ROOT.to_string(),
                name,
            )
        };

        let own_keys: HashSet<ClaimKey> = project.names().cloned().collect();
        let mut keyed: Vec<(ClaimKey, Layer)> = renamed_claims
            .iter()
            .cloned()
            .chain(own_keys.iter().cloned().map(|key| (key, Layer::Own)))
            .collect();
        let mut host_claims: HashMap<ClaimKey, String> = HashMap::new();
        let mut user_own_keys: HashSet<ClaimKey> = HashSet::new();
        let mut record_claim = |key: ClaimKey, source: &str| {
            let layer = Layer::of(source);
            if layer == Layer::Host {
                host_claims
                    .entry(key.clone())
                    .or_insert_with(|| source.to_string());
            } else if layer == Layer::UserOwn {
                user_own_keys.insert(key.clone());
            }
            keyed.push((key, layer));
        };
        for item in collected.iter() {
            record_claim(item_key(item), &item.source_name);
        }
        let hook_key = |claim: &HookClaim| -> ClaimKey {
            (
                ItemKind::Hook,
                claim.target_name.clone(),
                claim.parsed.def.name.clone(),
            )
        };
        let mcp_key = |selected: &SelectedMcp| -> ClaimKey {
            (
                ItemKind::McpServer,
                selected.dir.target().to_string(),
                selected.item.name.clone(),
            )
        };
        for hook in &claims {
            record_claim(hook_key(hook), &hook.parsed.source_name);
        }
        for selected in &self.selected_mcp {
            record_claim(mcp_key(selected), &selected.item.source_name);
        }

        // What the project's packages install, by content: a user-level copy that yields to the
        // same content loses nothing.
        let mcp_hash = |selected: &SelectedMcp| {
            hash::compute_hash(&selected.staged_dir, ItemKind::McpServer).map(ContentHash::from)
        };
        let mut project_copies: HashSet<(ClaimKey, ContentHash)> = HashSet::new();
        for item in collected.iter() {
            if Layer::of(&item.source_name) == Layer::Project {
                project_copies.insert((item_key(item), item.source_hash.clone()));
            }
        }
        for hook in &claims {
            if Layer::of(&hook.parsed.source_name) == Layer::Project {
                project_copies.insert((hook_key(hook), hook.item.source_hash.clone()));
            }
        }
        for selected in &self.selected_mcp {
            if Layer::of(&selected.item.source_name) == Layer::Project {
                project_copies.insert((mcp_key(selected), mcp_hash(selected)?));
            }
        }

        let dropped = yielded(keyed);
        let gives_way =
            |key: &ClaimKey, source: &str| dropped.contains(&(key.clone(), Layer::of(source)));
        let mut yielded_items = Vec::new();
        let mut report = |diag: &mut DiagnosticCollector,
                          key: &ClaimKey,
                          source: &str,
                          content: &ContentHash,
                          what: String| {
            let layer = Layer::of(source);
            let (level, why) = match layer {
                Layer::Host if own_keys.contains(key) => {
                    (Info, "the project also provides it".into())
                }
                Layer::Host => (Info, "user level also provides it".into()),
                _ if !own_keys.contains(key) && user_own_keys.contains(key) => {
                    (Info, "user level provides it".into())
                }
                _ if !own_keys.contains(key)
                    && let Some(host_source) = host_claims.get(key) =>
                {
                    (
                        Info,
                        format!("{} provides it", crate::layer::source_label(host_source)),
                    )
                }
                _ if !own_keys.contains(key)
                    && project_copies.contains(&(key.clone(), content.clone())) =>
                {
                    (Info, "the project provides the same copy".into())
                }
                _ => (Warning, "the project also provides it".into()),
            };
            yielded_items.push(crate::sync::machine_local::leave_out(
                diag,
                level,
                "provided-shadowed",
                key.clone(),
                source,
                what,
                why,
            ));
        };

        let mut kept_items = Vec::with_capacity(collected.len());
        for item in std::mem::take(collected) {
            let key = item_key(&item);
            if !gives_way(&key, &item.source_name) {
                kept_items.push(item);
                continue;
            }
            report(
                diag,
                &key,
                &item.source_name,
                &item.source_hash,
                format!("{} `{}`", item.id.kind, key.2),
            );
            if Layer::of(&item.source_name) == Layer::Project && !own_keys.contains(&key) {
                self.displaced_items.push(item);
            }
        }
        *collected = kept_items;

        for claim in claims {
            let name = &claim.parsed.def.name;
            let target = claim.target_name.trim_start_matches('.');
            let source = &claim.parsed.source_name;
            let key = hook_key(&claim);
            if gives_way(&key, source) {
                self.yielded_hooks.insert((
                    claim.target_name.clone(),
                    source.to_string(),
                    name.to_string(),
                ));
                report(
                    diag,
                    &key,
                    source,
                    &claim.item.source_hash,
                    format!("hook `{name}` on `.{target}`"),
                );
                if Layer::of(source) == Layer::Project && !own_keys.contains(&key) {
                    self.displaced_items.push(claim.item);
                }
                continue;
            }
            self.select_hook(&claim.target_name, &claim.item, claim.parsed);
            collected.push(claim.item);
        }

        let (yielded_mcp, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.selected_mcp)
            .into_iter()
            .partition(|selected| gives_way(&mcp_key(selected), &selected.item.source_name));
        self.selected_mcp = kept;
        for selected in yielded_mcp {
            let target = selected.dir.target();
            let key = mcp_key(&selected);
            let source_hash = mcp_hash(&selected)?;
            report(
                diag,
                &key,
                &selected.item.source_name,
                &source_hash,
                format!("MCP server `{}` on `{target}`", selected.item.name),
            );
            if Layer::of(&selected.item.source_name) == Layer::Project
                && !own_keys.contains(&key)
                && selected.item.uses_dir_token()
            {
                let source_name = SourceName::from(selected.item.source_name.clone());
                let ignore_meta = build_item_ignore_meta(
                    ItemKind::McpServer,
                    &selected.staged_dir,
                    &selected.authored_dir,
                    &selected.ignore_base,
                    false,
                )?;
                self.displaced_items.push(package_dir_target_item(
                    &selected.dir,
                    &selected.staged_dir,
                    &source_name,
                    &source_hash,
                    ignore_meta,
                ));
            }
        }
        self.yielded_items = yielded_items;
        Ok(())
    }

    /// What the claim rule and `machine_local` left out, with why, for the lock.
    pub(crate) fn yielded_items(&self) -> &[crate::lock::YieldedRecord] {
        &self.yielded_items
    }

    pub(crate) fn record_yielded(&mut self, records: Vec<crate::lock::YieldedRecord>) {
        self.yielded_items.extend(records);
    }

    pub(crate) fn accept_hook(&mut self, hook: &crate::compiler::hooks::ParsedHookItem) {
        self.accepted_hooks.push(hook.clone());
    }

    pub(crate) fn selected_hooks(
        &self,
    ) -> impl Iterator<Item = (&PackageDir, &crate::compiler::hooks::ParsedHookItem)> {
        self.selected_hooks
            .values()
            .map(|hook| (&hook.dir, &hook.item))
    }

    pub(crate) fn selected_hooks_for_target(
        &self,
        target_root: &str,
    ) -> impl Iterator<Item = (&PackageDir, &crate::compiler::hooks::ParsedHookItem)> {
        self.selected_hooks
            .values()
            .filter(move |hook| hook.dir.belongs_to(target_root))
            .map(|hook| (&hook.dir, &hook.item))
    }

    pub(crate) fn select_hook(
        &mut self,
        target_root: &str,
        target_item: &TargetItem,
        parsed: crate::compiler::hooks::ParsedHookItem,
    ) {
        debug_assert_eq!(target_item.id.kind, ItemKind::Hook);
        debug_assert_eq!(target_item.source_name.as_str(), parsed.source_name);
        let dir = PackageDir::new(ItemKind::Hook, target_root, &parsed.def.name)
            .expect("a hook installs one directory per target");
        self.selected_hooks.insert(
            target_item.dest_path.clone(),
            SelectedHook { dir, item: parsed },
        );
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

    pub(crate) fn resolve_mcp_collisions(
        &mut self,
        managed_targets: &[String],
        local_source: &str,
        diag: &mut DiagnosticCollector,
    ) -> Result<(), MarsError> {
        use crate::compiler::config_entries::resolve::resolve_mcp_collisions_for_target;

        let candidates = std::mem::take(&mut self.selected_mcp);
        let mut resolved = Vec::with_capacity(candidates.len());
        let mut source_hashes: HashMap<PathBuf, ContentHash> = HashMap::new();
        let mut ignore_metas: HashMap<PathBuf, Option<crate::fs::ignore::InstalledItemIgnore>> =
            HashMap::new();
        for target_root in managed_targets {
            let winners = resolve_mcp_collisions_for_target(
                candidates
                    .iter()
                    .filter(|selected| selected.dir.belongs_to(target_root))
                    .map(|selected| &selected.item),
                target_root,
                local_source,
                diag,
            );
            for winner in winners {
                let dir = PackageDir::new(ItemKind::McpServer, target_root, &winner.name)
                    .expect("an MCP server installs one directory per target");
                let selected_origin = candidates.iter().find(|selected| {
                    selected.dir.belongs_to(target_root)
                        && selected.item.source_name == winner.source_name
                        && selected.item.name == winner.name
                });
                let staged_dir = selected_origin
                    .map(|s| s.staged_dir.clone())
                    .unwrap_or_else(|| winner.server_dir().to_path_buf());
                let authored_dir = selected_origin
                    .map(|s| s.authored_dir.clone())
                    .unwrap_or_else(|| winner.server_dir().to_path_buf());
                let ignore_base = selected_origin
                    .map(|s| s.ignore_base.clone())
                    .unwrap_or_else(|| authored_dir.clone());
                if winner.uses_dir_token() {
                    let source_hash = match source_hashes.get(&staged_dir) {
                        Some(hash) => hash.clone(),
                        None => {
                            let hash = ContentHash::from(hash::compute_hash(
                                &staged_dir,
                                ItemKind::McpServer,
                            )?);
                            source_hashes.insert(staged_dir.clone(), hash.clone());
                            hash
                        }
                    };
                    let ignore_meta = match ignore_metas.get(&staged_dir) {
                        Some(meta) => meta.clone(),
                        None => {
                            let meta = build_item_ignore_meta(
                                ItemKind::McpServer,
                                &staged_dir,
                                &authored_dir,
                                &ignore_base,
                                false,
                            )?;
                            ignore_metas.insert(staged_dir.clone(), meta.clone());
                            meta
                        }
                    };
                    let source_name = SourceName::from(winner.source_name.clone());
                    let item = package_dir_target_item(
                        &dir,
                        &staged_dir,
                        &source_name,
                        &source_hash,
                        ignore_meta,
                    );
                    self.items.insert(dir.canonical(), item);
                }
                resolved.push(SelectedMcp {
                    dir,
                    item: winner.clone(),
                    staged_dir,
                    authored_dir,
                    ignore_base,
                });
            }
        }
        self.selected_mcp = resolved;
        Ok(())
    }

    pub(crate) fn select_mcp(
        &mut self,
        item: crate::compiler::mcp::ParsedMcpItem,
        targets: &[String],
        staged_dir: PathBuf,
        authored_dir: PathBuf,
        ignore_base: PathBuf,
    ) {
        for target_root in targets {
            if !item.def.targets.is_empty() && !item.def.targets.contains(target_root) {
                continue;
            }
            let dir = PackageDir::new(ItemKind::McpServer, target_root, &item.name)
                .expect("an MCP server installs one directory per target");
            self.selected_mcp.push(SelectedMcp {
                dir,
                item: item.clone(),
                staged_dir: staged_dir.clone(),
                authored_dir: authored_dir.clone(),
                ignore_base: ignore_base.clone(),
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn from_items(items: IndexMap<DestPath, TargetItem>) -> Self {
        Self {
            items,
            selected_hooks: IndexMap::new(),
            selected_mcp: Vec::new(),
            accepted_hooks: Vec::new(),
            yielded_hooks: HashSet::new(),
            yielded_items: Vec::new(),
            displaced_items: Vec::new(),
            kept_hooks: Vec::new(),
            mcp_scan_failed: false,
        }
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
}

impl TargetItem {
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

#[derive(Debug, Clone)]
pub struct ExplicitRename {
    pub original_name: ItemName,
    pub new_name: ItemName,
    pub source_name: SourceName,
    pub kind: ItemKind,
}

#[derive(Debug, Clone)]
pub struct CollisionRename {
    pub original_name: ItemName,
    pub new_name: ItemName,
    pub source_name: SourceName,
    pub kind: ItemKind,
}

pub(crate) type CollectedTarget = (
    TargetState,
    Vec<ExplicitRename>,
    Vec<CollisionRename>,
    Vec<InvalidDependencyHook>,
);

/// Refuse a project item ending in `__<host>` for a host present at sync (`Error`), and leave
/// out a dependency's or user-level item with that suffix, warned once through the record pushed
/// to `skipped` (`machine_local::leave_out`). `target` is the item's claim target (`.mars` for
/// the kinds installed once for every target). Returns `true` when the item is refused or left
/// out.
pub(crate) fn check_reserved_host_suffix(
    (kind, target, name): crate::sync::machine_local::ClaimKey,
    source_name: &str,
    present_hosts: &[&str],
    skipped: &mut Vec<crate::lock::YieldedRecord>,
    diag: &mut DiagnosticCollector,
) -> bool {
    if crate::layer::is_host(source_name) {
        return false;
    }
    let Some(host) = crate::layer::reserved_host_suffix(&name, present_hosts) else {
        return false;
    };
    if crate::layer::Layer::of(source_name) == crate::layer::Layer::Own {
        diag.error_with_category(
            "reserved-host-suffix",
            format!(
                "{kind} `{name}` from the project uses the reserved suffix `__{host}` \
                 (reserved for host `{host}`); rename it"
            ),
            DiagnosticCategory::Validation,
        );
    } else {
        let noun = if kind == ItemKind::McpServer {
            "MCP server".to_string()
        } else {
            kind.to_string()
        };
        let what = if target == crate::lock::CANONICAL_TARGET_ROOT {
            format!("{noun} `{name}`")
        } else {
            format!("{noun} `{name}` on `{target}`")
        };
        skipped.push(crate::sync::machine_local::leave_out(
            diag,
            crate::diagnostic::DiagnosticLevel::Warning,
            "reserved-host-suffix",
            (kind, target, name),
            source_name,
            what,
            format!("the suffix `__{host}` is reserved for host `{host}`; rename it"),
        ));
    }
    true
}

/// `local_source` names the consumer's own package. It keeps its installed name
/// when a dependency lands on the same destination; sync's local package is
/// `_self`, a plugin build's is its root package.
pub(crate) fn build_with_collisions_and_diag(
    graph: &ResolvedGraph,
    config: &EffectiveConfig,
    local_source: &SourceName,
    project: &crate::sync::machine_local::ProjectClaims,
    diag: &mut DiagnosticCollector,
) -> Result<CollectedTarget, MarsError> {
    let mut collected_items = Vec::new();
    let mut hook_claims = Vec::new();
    let mut invalid_hooks = Vec::new();
    let mut target = TargetState {
        items: IndexMap::new(),
        selected_hooks: IndexMap::new(),
        selected_mcp: Vec::new(),
        accepted_hooks: Vec::new(),
        yielded_hooks: HashSet::new(),
        yielded_items: Vec::new(),
        displaced_items: Vec::new(),
        kept_hooks: Vec::new(),
        mcp_scan_failed: false,
    };
    let mut explicit_renames = Vec::new();
    let managed_target_roots = crate::config::targets::managed_targets(&config.project.settings);
    let dependency_depths = graph.dependency_depths(&config.dependencies);
    let decl_orders = graph.dependency_decl_orders(&config.dependencies);

    let selected: HashSet<(&str, ItemKind, &str)> = graph
        .selection
        .items
        .iter()
        .filter_map(|item| Some((item.package.as_deref()?, item.kind, item.slug.as_str())))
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
        let package_depth = dependency_depths.get(source_name).copied().unwrap_or(1);
        let decl_order = decl_orders
            .get(source_name)
            .copied()
            .unwrap_or_else(|| config.dependencies.len() + graph.order.len() + 1);
        let hook_results = crate::compiler::hooks::discover_resolved_hook_items(
            node,
            source_name,
            package_depth,
            decl_order,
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
                        rank: crate::compiler::hooks::HookRank {
                            package_depth,
                            decl_order,
                            order: invalid.order,
                        },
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

        // Filters select agents, skills and bootstrap docs; a dependency's MCP
        // servers stay visible to a consumer that includes nothing else.
        match crate::compiler::mcp::discover_mcp_items(
            &node.rooted_ref.package_root,
            source_name.as_str(),
            dependency_depths.get(source_name).copied().unwrap_or(1),
            decl_order,
            diag,
        ) {
            Ok(items) => {
                // Depth 1 is a dependency this consumer declares itself; `local`
                // servers reach only those, `exported` ones reach every depth.
                let is_direct = dependency_depths.get(source_name) == Some(&1);
                for item in items {
                    if is_direct || item.visibility == mars_schema::visibility::Visibility::Exported
                    {
                        let staged_dir = item.server_dir().to_path_buf();
                        let authored_dir = staged_dir
                            .strip_prefix(&node.rooted_ref.package_root)
                            .map(|rel| node.rooted_ref.authored_root.join(rel))
                            .unwrap_or_else(|_| staged_dir.clone());
                        target.select_mcp(
                            item,
                            &offered_mcp_targets,
                            staged_dir,
                            authored_dir,
                            ignore_base.clone(),
                        );
                    }
                }
            }
            Err(error) => {
                target.mcp_scan_failed = true;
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

        let renames = source_config
            .map(|s| &s.rename)
            .cloned()
            .unwrap_or_default();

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
                target.accepted_hooks.push(parsed.clone());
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
                    hook_claims.push(HookClaim {
                        target_name,
                        item: target_item,
                        parsed: parsed.clone(),
                    });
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
            let (dest_name, dest_path) =
                apply_item_rename(rename_kind, &item.id.name, &renames, source_name)?;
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
            if matches!(item.id.kind, ItemKind::Agent | ItemKind::Skill)
                && dest_name != item.id.name
            {
                explicit_renames.push(ExplicitRename {
                    original_name: item.id.name.clone(),
                    new_name: dest_name.clone(),
                    source_name: source_name.clone(),
                    kind: item.id.kind,
                });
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
            };

            collected_items.push(target_item);
        }
    }

    let present_hosts: Vec<&str> = graph
        .order
        .iter()
        .filter_map(|source| crate::layer::host_name(source.as_str()))
        .collect();
    let mut reserved_skipped = Vec::new();
    if !present_hosts.is_empty() {
        collected_items.retain(|item| {
            !check_reserved_host_suffix(
                (
                    item.id.kind,
                    CANONICAL_TARGET_ROOT.to_string(),
                    item.id.name.to_string(),
                ),
                item.source_name.as_str(),
                &present_hosts,
                &mut reserved_skipped,
                diag,
            )
        });
        let mut checked: HashMap<(ItemKind, String, String, String), bool> = HashMap::new();
        let mut rejected = |kind: ItemKind, target: &str, source: &str, name: &str| -> bool {
            *checked
                .entry((
                    kind,
                    target.to_string(),
                    source.to_string(),
                    name.to_string(),
                ))
                .or_insert_with(|| {
                    check_reserved_host_suffix(
                        (kind, target.to_string(), name.to_string()),
                        source,
                        &present_hosts,
                        &mut reserved_skipped,
                        diag,
                    )
                })
        };
        hook_claims.retain(|claim| {
            !rejected(
                ItemKind::Hook,
                &claim.target_name,
                &claim.parsed.source_name,
                &claim.parsed.def.name,
            )
        });
        // A hook accepted for a target it claims nothing on is left out with its claims.
        target.accepted_hooks.retain(|hook| {
            crate::layer::is_host(&hook.source_name)
                || crate::layer::reserved_host_suffix(&hook.def.name, &present_hosts).is_none()
        });
        let mut checked_mcp: HashMap<(String, String, String), bool> = HashMap::new();
        target.selected_mcp.retain(|selected| {
            !*checked_mcp
                .entry((
                    selected.dir.target().to_string(),
                    selected.item.source_name.clone(),
                    selected.item.name.clone(),
                ))
                .or_insert_with(|| {
                    check_reserved_host_suffix(
                        (
                            ItemKind::McpServer,
                            selected.dir.target().to_string(),
                            selected.item.name.clone(),
                        ),
                        &selected.item.source_name,
                        &present_hosts,
                        &mut reserved_skipped,
                        diag,
                    )
                })
        });
    }

    let (collision_renames, renamed_claims) =
        rename_destination_collisions(&mut collected_items, local_source, diag)?;

    let literal_header_records =
        crate::sync::machine_local::filter_literal_headers(&mut target.selected_mcp, diag);

    target.select_and_yield(
        &mut collected_items,
        &renamed_claims,
        &collision_renames,
        hook_claims,
        project,
        diag,
    )?;
    target.record_yielded(literal_header_records);
    target.record_yielded(reserved_skipped);

    let mut items: IndexMap<DestPath, TargetItem> = IndexMap::new();
    for target_item in collected_items {
        if let Some(existing) = items.get(&target_item.dest_path) {
            return Err(MarsError::Collision {
                item: format!(
                    "{} `{}` at `{}` after auto-rename, which writes a `/` in a dependency name as `-` (name one of the two dependencies differently in mars.toml)",
                    target_item.id.kind, target_item.id.name, target_item.dest_path
                ),
                source_a: existing.source_name.to_string(),
                source_b: target_item.source_name.to_string(),
            });
        }

        items.insert(target_item.dest_path.clone(), target_item);
    }

    target.items = items;

    Ok((target, explicit_renames, collision_renames, invalid_hooks))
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
    }
}

type LayerClaim = (crate::sync::machine_local::ClaimKey, crate::layer::Layer);

fn rename_destination_collisions(
    items: &mut [TargetItem],
    local_source: &SourceName,
    diag: &mut DiagnosticCollector,
) -> Result<(Vec<CollisionRename>, Vec<LayerClaim>), MarsError> {
    let mut groups: IndexMap<(crate::layer::Layer, DestPath), Vec<usize>> = IndexMap::new();
    for (index, item) in items.iter().enumerate() {
        groups
            .entry((
                crate::layer::Layer::of(&item.source_name),
                item.dest_path.clone(),
            ))
            .or_default()
            .push(index);
    }

    let mut renames = Vec::new();
    let mut renamed_claims = Vec::new();
    for ((layer, dest_path), indices) in groups.into_iter().filter(|(_, indices)| indices.len() > 1)
    {
        let first = &items[indices[0]];
        let distinct_sources: HashSet<&SourceName> = indices
            .iter()
            .map(|&index| &items[index].source_name)
            .collect();
        let auto_renamable = matches!(first.id.kind, ItemKind::Agent | ItemKind::Skill)
            && indices
                .iter()
                .all(|&index| items[index].id.kind == first.id.kind)
            && distinct_sources.len() == indices.len();
        if !auto_renamable {
            let second = &items[indices[1]];
            return Err(MarsError::Collision {
                item: format!("{} `{}`", second.id.kind, second.id.name),
                source_a: first.source_name.to_string(),
                source_b: second.source_name.to_string(),
            });
        }
        let kind = RenamableKind::of(first.id.kind)
            .expect("an auto-renamable collision is an agent or a skill");
        renamed_claims.push((
            (
                first.id.kind,
                crate::lock::CANONICAL_TARGET_ROOT.to_string(),
                dest_path.item_name(first.id.kind),
            ),
            layer,
        ));

        for index in indices {
            let item = &mut items[index];
            // The consumer's own package keeps the destination it declares; every
            // dependency that landed on it takes the suffix instead.
            if item.source_name == *local_source {
                continue;
            }
            let original_name = item.id.name.clone();
            let new_dest_path =
                suffixed_collision_dest_path(&item.dest_path, kind, &item.source_name)?;
            let new_name = ItemName::from(new_dest_path.item_name(kind.item_kind()));

            item.id.name = new_name.clone();
            diag.hold_warning(
                crate::lock::RecordRef::Item(crate::lock::item_key(&item.id)),
                "auto-rename-collision",
                format!(
                    "auto-renamed {} `{}` from source `{}` → `{}`",
                    item.id.kind, original_name, item.source_name, new_name
                ),
            );
            item.dest_path = new_dest_path;
            renames.push(CollisionRename {
                original_name,
                new_name,
                source_name: item.source_name.clone(),
                kind: item.id.kind,
            });
        }
    }

    Ok((renames, renamed_claims))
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

fn apply_item_rename(
    kind: RenamableKind,
    item_name: &str,
    renames: &RenameMap,
    source_name: &SourceName,
) -> Result<(ItemName, DestPath), MarsError> {
    let default_dest = default_dest_path(kind, item_name);
    let rename_value = renames
        .get(default_dest.as_str())
        .or_else(|| renames.get(item_name));

    let dest_path = match rename_value {
        Some(value) => parse_rename_dest(kind, value.as_str(), source_name)?,
        None => default_dest,
    };

    Ok((
        ItemName::from(dest_path.item_name(kind.item_kind())),
        dest_path,
    ))
}

/// Uses string formatting to guarantee forward slashes on all platforms.
pub(crate) fn default_dest_path(kind: RenamableKind, name: &str) -> DestPath {
    let path_str = match kind {
        RenamableKind::Agent => format!("agents/{name}.md"),
        RenamableKind::Skill => format!("skills/{name}"),
        RenamableKind::BootstrapDoc => format!("bootstrap/{name}/BOOTSTRAP.md"),
    };
    DestPath::new(path_str).expect("internal default path is always valid")
}

fn parse_rename_dest(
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

/// The `__<source>` suffix sync gives a dependency's item renamed on a collision. Readers that
/// recognise a rename from the lock (`content.rs`) use it too, so the two cannot drift.
pub(crate) fn collision_suffix(source_name: &SourceName) -> String {
    // A `--plugin` dependency is named `<repo>/<plugin>`; a `/` in the suffix would nest the
    // skill one directory too deep for any harness to load it.
    format!("__{}", source_name.as_str().replace(['/', '\\'], "-"))
}

fn suffixed_collision_dest_path(
    dest_path: &DestPath,
    kind: RenamableKind,
    source_name: &SourceName,
) -> Result<DestPath, MarsError> {
    let suffix = collision_suffix(source_name);
    let path = dest_path.as_str();
    let renamed = match kind {
        RenamableKind::Agent => {
            let (parent, leaf) = split_parent_leaf(path);
            let stem = leaf.strip_suffix(".md").unwrap_or(leaf);
            mars_schema::discover::join(parent, &format!("{stem}{suffix}.md"))
        }
        RenamableKind::Skill => {
            let (parent, leaf) = split_parent_leaf(path);
            mars_schema::discover::join(parent, &format!("{leaf}{suffix}"))
        }
        RenamableKind::BootstrapDoc => {
            unreachable!("only agent and skill collisions are auto-renamed")
        }
    };

    DestPath::new(&renamed).map_err(|e| MarsError::Source {
        source_name: source_name.to_string(),
        message: format!("invalid auto-renamed destination `{renamed}`: {e}"),
    })
}

fn split_parent_leaf(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

#[cfg(test)]
mod tests;
