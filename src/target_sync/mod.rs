//! Target sync — copy content from .mars/ canonical store to managed targets.
//!
//! After `apply_plan()` writes resolved content to `.mars/agents/` and `.mars/skills/`,
//! this module copies that content to all configured native target directories (`.claude/`, etc.).
//!
//! All targets are managed outputs — they get copies (not symlinks) of .mars/ content.

use mars_schema::item::ItemKind;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::compiler::skills::kept_loadable::KeptLoadable;
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::layout::Layout;
use crate::lock::{InstalledRecords, RecordRef};
use crate::platform::fs as fs_ops;
use crate::surface_ownership;
use crate::sync::apply::{ActionOutcome, ActionTaken, AppliedStore};
use crate::types::ContentHash;

pub(crate) mod classify;
pub(crate) mod pending_targets;
pub(crate) mod removal;
pub(crate) mod skill;
pub(crate) mod user_files;

use classify::TargetAction;
use pending_targets::{PendingTargetOp, PendingTargets};

#[derive(Debug, Clone)]
pub struct TargetSyncedOutput {
    pub dest_path: String,
    pub installed_checksum: ContentHash,
}

#[derive(Debug, Clone)]
pub struct TargetSyncOutcome {
    pub target: String,
    pub items_synced: usize,
    pub items_removed: usize,
    pub errors: Vec<String>,
    pub synced_outputs: Vec<TargetSyncedOutput>,
    pub removed_dest_paths: Vec<String>,
    /// The `SKILL.md` of each skill copy a dry run would write, by the copy's destination: what a
    /// native agent file that holds a loaded skill's text reads, since the target lacks it.
    pub(crate) unwritten_skill_md: HashMap<String, String>,
}

pub struct TargetSyncContext<'a> {
    pub old_lock: &'a InstalledRecords,
    pub(crate) store: &'a AppliedStore,
    pub(crate) ignore_rules: &'a crate::fs::ignore::InstalledIgnoreRules,
    pub force: bool,
    /// Where an edited copy is saved before it is replaced.
    pub(crate) saves: &'a crate::conflict_saves::ConflictSaves,
    pub(crate) kept_loadable: &'a KeptLoadable,
    /// Managed native agent paths to exempt from orphan cleanup (selective mode).
    pub orphan_preserve_paths: Option<&'a HashMap<String, HashSet<String>>>,
    /// Decide and report everything, and write nothing.
    pub dry_run: bool,
}

/// Sync all managed targets from .mars/ canonical store.
///
/// For each configured target, copies content from `.mars/agents/` and `.mars/skills/`
/// into the target directory.
/// Cleans up orphaned items that are no longer in the apply outcomes.
///
/// A failure in one target does not stop the others. Each is an `Error`, so the sync fails once
/// it is done.
pub(crate) fn sync_managed_targets(
    layout: &Layout,
    targets: &[String],
    outcomes: &[ActionOutcome],
    ctx: &TargetSyncContext<'_>,
    pending: &mut PendingTargets,
    diag: &mut DiagnosticCollector,
) -> Vec<TargetSyncOutcome> {
    let mut results = Vec::new();

    for target_name in targets {
        match sync_one_target(layout, target_name, outcomes, ctx, pending, diag) {
            Ok(outcome) => {
                results.push(outcome);
            }
            Err(e) => {
                diag.error(
                    "target-sync-failed",
                    describe_failed(target_name, 1, &e.to_string()),
                );
                results.push(TargetSyncOutcome {
                    target: target_name.clone(),
                    items_synced: 0,
                    items_removed: 0,
                    errors: vec![e.to_string()],
                    synced_outputs: Vec::new(),
                    removed_dest_paths: Vec::new(),
                    unwritten_skill_md: HashMap::new(),
                });
            }
        }
    }

    results
}

fn report_copy_failed(target_name: &str, error: &MarsError, diag: &mut DiagnosticCollector) {
    diag.error_each(
        crate::diagnostic::ItemGroup {
            code: "target-sync-error",
            subject: target_name,
            describe: describe_failed,
        },
        error.to_string(),
    );
}

/// The line for failed writes in `target`; each of `names` is an error that names its path.
pub(crate) fn describe_failed(target: &str, count: usize, names: &str) -> String {
    if count == 1 {
        format!("target `{target}`: {names}")
    } else {
        format!("target `{target}`: {count} items failed: {names}")
    }
}

/// Where `outcome`'s copy lands inside `target_name`; `None` when it belongs to another target
/// or this target takes no copy of it (a bootstrap doc, or an agent a target only gets as a
/// native agent).
pub(crate) fn target_dest_rel(outcome: &ActionOutcome, target_name: &str) -> Option<String> {
    use mars_schema::item::ItemKind;
    let takes_copy = match outcome.item_id.kind {
        ItemKind::BootstrapDoc => false,
        ItemKind::Agent => crate::target::spec(target_name).is_none_or(|spec| {
            spec.default_dest_path(ItemKind::Agent, "__mars_probe__")
                .is_some()
        }),
        _ => true,
    };
    if !takes_copy
        || !crate::layer::offered_to(
            outcome.source_name.as_ref(),
            outcome.item_id.kind,
            target_name,
        )
    {
        return None;
    }
    match crate::sync::package_dir::PackageDir::parse_canonical(
        outcome.item_id.kind,
        &outcome.dest_path,
    ) {
        Some(dir) => dir.belongs_to(target_name).then(|| dir.native()),
        None => Some(outcome.dest_path.to_string()),
    }
}

fn keeps_loadable(
    kept_loadable: &KeptLoadable,
    outcome: &ActionOutcome,
    target_name: &str,
) -> bool {
    crate::harness::registry::harness_for_target(target_name)
        .is_some_and(|harness| kept_loadable.keeps(outcome.item_id.name.as_str(), harness))
}

/// Before `apply` replaces or removes skills in `.mars`: for each target copy of each skill the
/// plan overwrites or removes, record the files it was installed with (`BeforeApply`), which only
/// the `.mars` copy about to change still says. A destination with an active entry keeps it: an
/// earlier run already replaced `.mars`, and the target still holds what that entry names.
/// `locks` are every half of the loaded lock: the managed targets', and the carried and dropped
/// ones.
pub(crate) fn before_apply(
    layout: &Layout,
    plan: &crate::sync::plan::SyncPlan,
    locks: &[&InstalledRecords],
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    pending: &mut PendingTargets,
) {
    use crate::sync::plan::PlannedAction;
    let Some(canonical) = locks.first() else {
        return;
    };
    for action in &plan.actions {
        let dest = match action {
            PlannedAction::Overwrite { target, .. } if target.id.kind == ItemKind::Skill => {
                &target.dest_path
            }
            PlannedAction::Remove { locked, .. } if locked.kind == ItemKind::Skill => {
                &locked.dest_path
            }
            _ => continue,
        };
        let Some(key) = canonical.items.iter().find_map(|(key, item)| {
            item.outputs
                .iter()
                .any(|output| {
                    output.target_root == crate::lock::CANONICAL_TARGET_ROOT
                        && output.dest_path == *dest
                })
                .then_some(key)
        }) else {
            continue;
        };
        let store_copy = dest.resolve(layout.store());
        for item in locks.iter().filter_map(|lock| lock.items.get(key)) {
            for output in &item.outputs {
                let target = output.target_root.as_str();
                let dest_rel = output.dest_path.as_str();
                let Some(recorded) = output.installed_checksum() else {
                    continue;
                };
                if target == crate::lock::CANONICAL_TARGET_ROOT
                    || pending.active_for(target, dest_rel, Some(output)).is_some()
                {
                    continue;
                }
                let item_ignore = ignore_rules.get(dest.as_str());
                let Some(copy) = skill::installed_basis(&store_copy, target, item_ignore) else {
                    continue;
                };
                let shipped = skill::shipped(
                    &layout.in_target(target, dest_rel),
                    target,
                    &copy,
                    Some(&store_copy),
                    item_ignore,
                    Some(recorded),
                    None,
                );
                pending.set(
                    target,
                    dest_rel,
                    PendingTargetOp::BeforeApply {
                        lock_before: recorded.clone(),
                        shipped,
                    },
                );
            }
        }
    }
}

fn warn_collision(target_name: &str, dest_rel: &str, path: &str, diag: &mut DiagnosticCollector) {
    let rel = format!("{dest_rel}/{path}");
    surface_ownership::warn_no_installed_claim_collision(target_name, &rel, diag);
}

/// Whether a sync goes on to write after `action`, saying what it does to the user's copy: the
/// warnings a real sync and a dry run both give. An edit about to be replaced is saved first, and
/// a failed save keeps it.
#[allow(clippy::too_many_arguments)]
fn approve(
    action: TargetAction,
    old_lock: &InstalledRecords,
    target_name: &str,
    dest_rel: &str,
    dest: &Path,
    force: bool,
    saves: &crate::conflict_saves::ConflictSaves,
    diag: &mut DiagnosticCollector,
) -> bool {
    match action {
        TargetAction::Record | TargetAction::Write => true,
        TargetAction::Adopt { matches } => surface_ownership::resolve_copy(
            old_lock,
            target_name,
            dest_rel,
            surface_ownership::DestState::new(true, matches),
            force,
            diag,
        ),
        TargetAction::ReplaceEdit => saves.save_or_keep(target_name, dest_rel, dest, diag),
        TargetAction::KeepEdit => {
            surface_ownership::warn_diverged(target_name, dest_rel, diag);
            false
        }
    }
}

/// One copy set against its destination, before anything is reported or written.
struct Compared<'a> {
    outcome: &'a ActionOutcome,
    dest_rel: String,
    source: std::path::PathBuf,
    dest: std::path::PathBuf,
    recorded: Option<&'a ContentHash>,
    item_ignore: Option<&'a crate::fs::ignore::InstalledItemIgnore>,
    content: CopyContent,
    verdict: Verdict,
}

enum CopyContent {
    Skill {
        copy: crate::compiler::variants::SkillProjection,
        shipped: std::collections::BTreeSet<String>,
    },
    Agent(Vec<u8>),
    /// A hook or MCP server directory: the checksum of what it installs, and the user's files in
    /// the copy there now that go into the new one.
    Dir {
        installs: ContentHash,
        carried: Vec<std::path::PathBuf>,
    },
}

enum Verdict {
    Act(TargetAction),
    /// A file Mars never claimed is at this path inside a skill, so the copy is not made.
    Blocked(String),
}

fn sync_one_target(
    layout: &Layout,
    target_name: &str,
    outcomes: &[ActionOutcome],
    ctx: &TargetSyncContext<'_>,
    pending: &mut PendingTargets,
    diag: &mut DiagnosticCollector,
) -> Result<TargetSyncOutcome, MarsError> {
    let target_root = layout.target(target_name);
    let mut items_synced = 0;
    let mut errors = Vec::new();
    let mut synced_outputs = Vec::new();
    let mut removed_dest_paths = Vec::new();
    let mut unwritten_skill_md = HashMap::new();

    if !ctx.dry_run {
        std::fs::create_dir_all(&target_root)
            .map_err(|error| MarsError::io("create directory", &target_root, error))?;
    }

    let mut expected_paths: HashSet<String> = HashSet::new();
    let mut copies = Vec::new();
    for outcome in outcomes {
        let Some(dest_rel) = target_dest_rel(outcome, target_name) else {
            continue;
        };
        if matches!(outcome.action, ActionTaken::Removed) {
            // The orphan pass below removes what a dropped item recorded.
            continue;
        }
        expected_paths.insert(dest_rel.clone());
        copies.push((outcome, dest_rel));
    }
    if let Some(preserve) = ctx.orphan_preserve_paths
        && let Some(paths) = preserve.get(target_name)
    {
        expected_paths.extend(paths.iter().cloned());
    }

    // Before any copy: a path an older lock records can be inside one of them.
    let items_removed = cleanup_orphans(
        layout,
        target_name,
        &expected_paths,
        ctx,
        pending,
        &mut removed_dest_paths,
        &mut errors,
        diag,
    )?;

    let compare = Compare {
        target_name,
        target_root: &target_root,
        old_lock: ctx.old_lock,
        store: ctx.store,
        ignore_rules: ctx.ignore_rules,
        kept_loadable: ctx.kept_loadable,
        pending,
        force: ctx.force,
    };
    let compared = compare.all(copies);

    let mut planned = Vec::new();
    for compared in compared {
        let mut copy = match compared {
            Ok(Some(copy)) => copy,
            Ok(None) => continue,
            Err(error) => {
                report_copy_failed(target_name, &error, diag);
                errors.push(error.to_string());
                continue;
            }
        };
        if matches!(copy.content, CopyContent::Skill { .. })
            && skill::skill_variant_key(target_name).is_some()
        {
            crate::compiler::variants::validate_skill_variants(
                &copy.source,
                copy.outcome.item_id.name.as_str(),
                diag,
            );
        }
        let action = match &copy.verdict {
            Verdict::Act(action) => *action,
            Verdict::Blocked(path) => {
                warn_collision(target_name, &copy.dest_rel, path, diag);
                continue;
            }
        };
        if !approve(
            action,
            ctx.old_lock,
            target_name,
            &copy.dest_rel,
            &copy.dest,
            ctx.force,
            ctx.saves,
            diag,
        ) {
            continue;
        }
        if let CopyContent::Dir { installs, carried } = &mut copy.content
            && action != TargetAction::Record
        {
            match user_files::to_carry(
                &copy.source,
                &copy.dest,
                copy.recorded.unwrap_or(installs),
                copy.item_ignore,
                target_name,
                &copy.dest_rel,
                ctx.saves,
                diag,
            ) {
                Ok(Some(files)) => *carried = files,
                Ok(None) => continue,
                Err(error) => {
                    report_copy_failed(target_name, &error, diag);
                    errors.push(error.to_string());
                    continue;
                }
            }
        }
        planned.push((copy, action == TargetAction::Record));
    }

    // Every skill copy the lock claims is journaled, in one write, before any of its files change.
    for (copy, record_only) in &planned {
        if let CopyContent::Skill {
            copy: projection,
            shipped,
        } = &copy.content
            && !record_only
            && let Some(recorded) = copy.recorded
        {
            let op = skill::in_flight_write(&copy.dest, projection, shipped, recorded);
            pending.set(target_name, &copy.dest_rel, op);
        }
    }
    pending.save(layout)?;

    for (copy, record_only) in planned {
        match write_copy(&copy, record_only, target_name, ctx.dry_run, diag) {
            Ok((wrote, installed_checksum)) => {
                items_synced += usize::from(wrote);
                if wrote
                    && ctx.dry_run
                    && let CopyContent::Skill {
                        copy: projection, ..
                    } = &copy.content
                    && let Some(content) = projection.text("SKILL.md", &copy.source)
                {
                    unwritten_skill_md.insert(copy.dest_rel.clone(), content);
                }
                synced_outputs.push(TargetSyncedOutput {
                    dest_path: copy.dest_rel,
                    installed_checksum,
                });
            }
            Err(error) => {
                report_copy_failed(target_name, &error, diag);
                errors.push(error.to_string());
            }
        }
    }

    Ok(TargetSyncOutcome {
        target: target_name.to_string(),
        items_synced,
        items_removed,
        errors,
        synced_outputs,
        removed_dest_paths,
        unwritten_skill_md,
    })
}

/// Sets each copy one target gets against what is there. It only looks.
struct Compare<'a, 'p> {
    target_name: &'a str,
    target_root: &'a Path,
    old_lock: &'a InstalledRecords,
    store: &'a AppliedStore,
    ignore_rules: &'a crate::fs::ignore::InstalledIgnoreRules,
    kept_loadable: &'a KeptLoadable,
    pending: &'p PendingTargets,
    force: bool,
}

impl<'a> Compare<'a, '_> {
    /// Every copy, in the order given. Reading and hashing the installed copies is most of a sync
    /// that changes nothing, and `--diff` runs at every Meridian launch, so threads share it. The
    /// system can refuse a thread: this one then does that share.
    fn all(
        &self,
        copies: Vec<(&'a ActionOutcome, String)>,
    ) -> Vec<Result<Option<Compared<'a>>, MarsError>> {
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let share = copies.len().div_ceil(workers).max(1);
        let compare = |copies: &[(&'a ActionOutcome, String)]| {
            copies
                .iter()
                .map(|(outcome, dest_rel)| self.one(outcome, dest_rel))
                .collect::<Vec<_>>()
        };
        let mut shares = copies.chunks(share);
        let own = shares.next().unwrap_or_default();
        std::thread::scope(|scope| {
            let running: Vec<_> = shares
                .map(|share| {
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || compare(share))
                        .map_err(|_| share)
                })
                .collect();
            let mut compared = compare(own);
            for share in running {
                compared.extend(match share {
                    Ok(thread) => thread.join().expect("comparing copies does not panic"),
                    Err(share) => compare(share),
                });
            }
            compared
        })
    }

    /// `None` when `.mars` has nothing to copy.
    fn one(
        &self,
        outcome: &'a ActionOutcome,
        dest_rel: &str,
    ) -> Result<Option<Compared<'a>>, MarsError> {
        let source = self.store.path(&outcome.dest_path);
        if !surface_ownership::target_dest_exists(&source) {
            return Ok(None);
        }
        let dest = self.target_root.join(dest_rel);
        let kind = outcome.item_id.kind;
        let recorded = self
            .old_lock
            .installed_checksum_for_output(self.target_name, dest_rel);
        let item_ignore = self.ignore_rules.get(outcome.dest_path.as_str());
        let (state, content) = match kind {
            ItemKind::Skill => {
                let kept = keeps_loadable(self.kept_loadable, outcome, self.target_name);
                let copy = skill::prepare(&source, self.target_name, kept, item_ignore)?;
                let entry = self
                    .pending
                    .active(self.old_lock, self.target_name, dest_rel);
                let mut shipped = skill::shipped(
                    &dest,
                    self.target_name,
                    &copy,
                    Some(&source),
                    item_ignore,
                    recorded,
                    entry,
                );
                let state =
                    skill::classify_write(&dest, &copy, &mut shipped, recorded, entry, self.force);
                (state, CopyContent::Skill { copy, shipped })
            }
            ItemKind::Agent => {
                let raw = std::fs::read(&source)
                    .map_err(|error| MarsError::io("read", &source, error))?;
                let stamped = crate::compiler::agents::stamp::apply_markdown(&raw);
                let desired = ContentHash::from(crate::hash::hash_bytes(&stamped));
                let state = classify::classify_copy(&dest, kind, &desired, recorded, None);
                (Ok(state), CopyContent::Agent(stamped))
            }
            _ => {
                let desired = desired_projected_dir_hash(&source, kind, item_ignore, recorded)?;
                let state = classify::classify_copy(&dest, kind, &desired, recorded, item_ignore);
                let content = CopyContent::Dir {
                    installs: desired,
                    carried: Vec::new(),
                };
                (Ok(state), content)
            }
        };
        let existing_stamped = kind == ItemKind::Agent
            && recorded.is_none()
            && dest
                .symlink_metadata()
                .ok()
                .is_some_and(|m| m.is_file() && !m.file_type().is_symlink())
            && std::fs::read(&dest)
                .ok()
                .is_some_and(|bytes| crate::compiler::agents::stamp::has_stamp(&bytes, false));
        let verdict = match state {
            Err(path) => Verdict::Blocked(path),
            Ok(classify::TargetDest::Unclaimed { matches: true }) if existing_stamped => {
                Verdict::Act(TargetAction::Record)
            }
            Ok(_) if existing_stamped => Verdict::Act(TargetAction::Write),
            Ok(state) => {
                Verdict::Act(state.action(classify::package_changed(&outcome.action), self.force))
            }
        };
        Ok(Some(Compared {
            outcome,
            dest_rel: dest_rel.to_string(),
            source,
            dest,
            recorded,
            item_ignore,
            content,
            verdict,
        }))
    }
}

/// Make the copy decided on. Whether anything was written (in a `dry_run`, would be), and the
/// checksum to record.
fn write_copy(
    copy: &Compared<'_>,
    record_only: bool,
    target_name: &str,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) -> Result<(bool, ContentHash), MarsError> {
    match &copy.content {
        CopyContent::Skill {
            copy: projection,
            shipped,
        } => {
            let wrote = if record_only {
                fs_ops::match_executable_bits(&copy.source, &copy.dest, dry_run)?
            } else {
                skill::write(&copy.source, &copy.dest, projection, shipped, dry_run)?
            };
            projection.record_lossiness(
                copy.outcome.item_id.name.as_str(),
                &[RecordRef::output(target_name, &copy.dest_rel)],
                diag,
            );
            Ok((wrote, projection.installed_checksum.clone()))
        }
        CopyContent::Agent(bytes) => {
            let checksum = ContentHash::from(crate::hash::hash_bytes(bytes));
            let wrote =
                !record_only && std::fs::read(&copy.dest).ok().as_deref() != Some(bytes.as_slice());
            if wrote && !dry_run {
                if let Some(parent) = copy.dest.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| MarsError::io("create directory", parent, error))?;
                }
                crate::fs::atomic_write(&copy.dest, bytes)?;
            }
            Ok((wrote, checksum))
        }
        CopyContent::Dir { installs, carried } => {
            let kind = copy.outcome.item_id.kind;
            let mut installed = None;
            let wrote = if record_only {
                fs_ops::match_executable_bits(
                    crate::hash::normalize_item_dir(&copy.source, kind),
                    crate::hash::normalize_item_dir(&copy.dest, kind),
                    dry_run,
                )?
            } else {
                if !dry_run
                    && !carried.is_empty()
                    && !surface_ownership::target_dest_exists(&copy.dest)
                {
                    // They are in the copy a killed update set aside.
                    let set_aside = crate::fs::set_aside_path(&copy.dest);
                    std::fs::rename(&set_aside, &copy.dest)
                        .map_err(|error| MarsError::io("replace", &copy.dest, error))?;
                }
                copy_item_to_target(
                    &copy.source,
                    &copy.dest,
                    copy.item_ignore,
                    dry_run,
                    |staged| {
                        installed = Some(hash_target_dest(staged, kind, copy.item_ignore)?);
                        user_files::carry(carried, &copy.dest, staged)
                    },
                )?
            };
            let checksum = match installed {
                Some(checksum) => checksum,
                None if wrote && dry_run => installs.clone(),
                None => hash_target_dest(&copy.dest, kind, copy.item_ignore)?,
            };
            Ok((wrote, checksum))
        }
    }
}

fn desired_projected_dir_hash(
    source: &Path,
    kind: ItemKind,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
    recorded: Option<&ContentHash>,
) -> Result<ContentHash, MarsError> {
    let dir = crate::hash::normalize_item_dir(source, kind);
    if let Some(meta) = item_ignore {
        let compiled = crate::fs::ignore::CompiledItemIgnore::for_installed(meta, dir);
        return crate::hash::compute_dir_hash_projected(dir, &compiled).map(ContentHash::from);
    }
    crate::hash::compute_installed_dir_hash(dir, None, recorded)
}

fn hash_target_dest(
    dest: &Path,
    kind: mars_schema::item::ItemKind,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> Result<ContentHash, MarsError> {
    if kind == ItemKind::Agent {
        return crate::hash::compute_hash(dest, kind).map(ContentHash::from);
    }
    let dir = crate::hash::normalize_item_dir(dest, kind);
    crate::hash::compute_installed_dir_hash(dir, item_ignore, None)
}

fn copy_item_to_target(
    source: &Path,
    dest: &Path,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
    dry_run: bool,
    finish: impl FnOnce(&Path) -> Result<(), MarsError>,
) -> Result<bool, MarsError> {
    if !dry_run && let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| MarsError::io("create directory", parent, error))?;
    }

    let metadata = std::fs::metadata(source)
        .map_err(|error| MarsError::io("read metadata for", source, error))?;

    if metadata.is_dir() {
        let compiled = item_ignore
            .map(|meta| crate::fs::ignore::CompiledItemIgnore::for_installed(meta, source));
        if compiled.is_none()
            && dest.exists()
            && fs_ops::directory_trees_content_equal(source, dest)?
        {
            return Ok(false);
        }
        if !dry_run {
            crate::fs::atomic_install_dir_projected(source, dest, compiled.as_ref(), finish)?;
        }
    } else if metadata.is_file() {
        if fs_ops::file_content_equal(source, dest)? {
            return Ok(false);
        }
        if !dry_run {
            fs_ops::atomic_copy_file(source, dest)?;
        }
    }

    Ok(true)
}

/// Remove each output the old lock records for `target_name` that this sync no longer expects.
/// A skill's files are journaled in-flight before any is removed.
#[allow(clippy::too_many_arguments)]
fn cleanup_orphans(
    layout: &Layout,
    target_name: &str,
    expected: &HashSet<String>,
    ctx: &TargetSyncContext<'_>,
    pending: &mut PendingTargets,
    removed_dest_paths: &mut Vec<String>,
    errors: &mut Vec<String>,
    diag: &mut DiagnosticCollector,
) -> Result<usize, MarsError> {
    use removal::Removal;
    let target_root = layout.target(target_name);
    let mut judged: Vec<removal::Judged> = Vec::new();
    for (kind, record) in ctx
        .old_lock
        .output_records_for_target(target_name)
        .filter(|(_, record)| !expected.contains(record.dest_path.as_str()))
    {
        judged.push(removal::judge(
            layout.store(),
            &target_root,
            target_name,
            kind,
            record,
            pending,
            ctx.ignore_rules,
        ));
    }
    removal::journal_removals(layout, pending, &mut judged)?;
    let mut removed = 0;
    for judged in judged {
        let dest_rel = judged.dest_rel().to_string();
        let path = judged.path().to_path_buf();
        // A gone or kept output loses its record; a failed removal keeps it for the next sync.
        match judged.remove(ctx.dry_run, ctx.saves, diag) {
            Removal::Absent => removed_dest_paths.push(dest_rel),
            Removal::Removed => {
                if !ctx.dry_run {
                    removal::remove_emptied_parents(&path, &dest_rel);
                }
                removed_dest_paths.push(dest_rel);
                removed += 1;
            }
            Removal::Kept => {
                removal::report_kept(target_name, &dest_rel, diag);
                removed_dest_paths.push(dest_rel);
            }
            Removal::Failed(error) => {
                removal::report_failed(target_name, &error, diag);
                errors.push(error.to_string());
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::DiagnosticCollector;
    use crate::hash;
    use crate::lock::{InstalledRecords, LockedItemV2, OutputRecord};
    use crate::sync::apply::{ActionOutcome, ActionTaken};
    use crate::types::DestPath;
    use mars_schema::names::ItemName;
    use tempfile::TempDir;

    fn make_outcome(dest: &str, action: ActionTaken) -> ActionOutcome {
        ActionOutcome {
            item_id: crate::lock::ItemId {
                kind: mars_schema::item::ItemKind::Agent,
                name: ItemName::from("test"),
            },
            action,
            dest_path: DestPath::from(dest),
            source_name: "test-source".into(),
            source_checksum: None,
            installed_checksum: None,
        }
    }

    fn lock_with_target_outputs(target: &str, outputs: &[(&str, &str)]) -> InstalledRecords {
        let mut lock = InstalledRecords::default();
        for (dest, checksum) in outputs {
            let name = dest.rsplit('/').next().unwrap_or("item");
            lock.items.insert(
                format!("agent/{name}"),
                LockedItemV2 {
                    source: "test".into(),
                    kind: ItemKind::Agent,
                    version: None,
                    source_checksum: "sha256:src".into(),
                    source_path: None,
                    append_instructions: None,
                    outputs: vec![OutputRecord::installed(
                        target.to_string(),
                        (*dest).into(),
                        (*checksum).into(),
                    )],
                },
            );
        }
        lock
    }

    fn target_sync_ctx<'a>(
        old_lock: &'a InstalledRecords,
        force: bool,
        root: &Path,
    ) -> TargetSyncContext<'a> {
        TargetSyncContext {
            old_lock,
            ignore_rules: no_ignore_rules(),
            force,
            saves: saves(root),
            kept_loadable: none_kept(),
            orphan_preserve_paths: None,
            dry_run: false,
            store: store(root),
        }
    }

    fn no_ignore_rules() -> &'static crate::fs::ignore::InstalledIgnoreRules {
        Box::leak(Box::default())
    }

    fn none_kept() -> &'static KeptLoadable {
        Box::leak(Box::default())
    }

    fn store(root: &Path) -> &'static AppliedStore {
        let plan = crate::sync::plan::SyncPlan {
            actions: Vec::new(),
        };
        Box::leak(Box::new(
            AppliedStore::new(&root.join(".mars"), &plan, false).unwrap(),
        ))
    }

    fn saves(root: &Path) -> &'static crate::conflict_saves::ConflictSaves {
        Box::leak(Box::new(crate::conflict_saves::ConflictSaves::new(
            &crate::layout::Layout::project(root),
            false,
        )))
    }

    fn make_skipped_with_checksum(dest: &str, checksum: &str) -> ActionOutcome {
        let mut outcome = make_outcome(dest, ActionTaken::Skipped);
        outcome.installed_checksum = Some(checksum.into());
        outcome
    }

    /// Mars 0.50 and older wrote Codex's policy beside `SKILL.md`, where Codex does not read it.
    #[test]
    fn a_codex_policy_an_older_mars_wrote_moves_to_where_codex_reads_it() {
        let dir = TempDir::new().unwrap();
        let source = dir.path().join(".mars/skills/hidden");
        std::fs::create_dir_all(&source).unwrap();
        let skill = "---\nname: hidden\ndescription: d\nmodel-invocable: false\n---\nBody\n";
        std::fs::write(source.join("SKILL.md"), skill).unwrap();
        let dest = dir.path().join(".codex/skills/hidden");
        std::fs::create_dir_all(&dest).unwrap();
        let rendered = "---\nname: hidden\ndescription: d\n---\nBody\n";
        std::fs::write(dest.join("SKILL.md"), rendered).unwrap();
        let policy = "policy:\n  allow_implicit_invocation: false\n";
        std::fs::write(dest.join("openai.yaml"), policy).unwrap();
        std::fs::write(dest.join("notes.txt"), "mine").unwrap();
        let shipped = ["SKILL.md", "openai.yaml"].map(String::from).into();
        let recorded = skill::shipped_hash(&dest, &shipped).unwrap();
        let mut lock = lock_with_target_outputs(".codex", &[("skills/hidden", recorded.as_ref())]);
        for item in lock.items.values_mut() {
            item.kind = ItemKind::Skill;
        }
        let mut outcome = make_outcome("skills/hidden", ActionTaken::Skipped);
        outcome.item_id.kind = ItemKind::Skill;
        outcome.item_id.name = ItemName::from("hidden");
        let mut diag = DiagnosticCollector::new();

        sync_managed_targets(
            &crate::layout::Layout::project(dir.path()),
            &[".codex".to_string()],
            &[outcome],
            &target_sync_ctx(&lock, false, dir.path()),
            &mut PendingTargets::default(),
            &mut diag,
        );

        assert!(!dest.join("openai.yaml").exists());
        let moved = std::fs::read_to_string(dest.join("agents/openai.yaml")).unwrap();
        assert_eq!(moved, policy);
        assert!(dest.join("notes.txt").exists());
        assert!(diag.drain().is_empty(), "not taken for an edit");
    }

    #[test]
    fn sync_preserves_unmanaged_files_in_target() {
        let dir = TempDir::new().unwrap();
        let mars_dir = dir.path().join(".mars");
        let target = dir.path().join(".agents");

        std::fs::create_dir_all(mars_dir.join("agents")).unwrap();
        std::fs::write(mars_dir.join("agents/coder.md"), "# Coder").unwrap();

        std::fs::create_dir_all(target.join("agents")).unwrap();
        std::fs::write(target.join("agents/custom.md"), "# User custom").unwrap();

        let outcomes = vec![make_outcome("agents/coder.md", ActionTaken::Installed)];
        let mut diag = DiagnosticCollector::new();

        let results = sync_managed_targets(
            &crate::layout::Layout::project(dir.path()),
            &[".agents".to_string()],
            &outcomes,
            &target_sync_ctx(&InstalledRecords::default(), false, dir.path()),
            &mut PendingTargets::default(),
            &mut diag,
        );

        assert!(target.join("agents/coder.md").exists());
        assert!(target.join("agents/custom.md").exists());
        assert_eq!(results[0].items_removed, 0);
    }

    #[test]
    fn selective_orphan_preserve_keeps_native_agent_without_agent_outcomes() {
        let dir = TempDir::new().unwrap();
        let mars_dir = dir.path().join(".mars");
        let target = dir.path().join(".claude");

        std::fs::create_dir_all(mars_dir.join("agents")).unwrap();
        std::fs::write(mars_dir.join("agents/coder.md"), "# Canonical").unwrap();
        std::fs::create_dir_all(target.join("agents")).unwrap();
        std::fs::write(target.join("agents/coder.md"), "# Native").unwrap();

        let old_lock = lock_with_target_outputs(".claude", &[("agents/coder.md", "sha256:native")]);
        let mut preserve = HashMap::new();
        preserve.insert(
            ".claude".to_string(),
            HashSet::from(["agents/coder.md".to_string()]),
        );
        let mut diag = DiagnosticCollector::new();

        let results = sync_managed_targets(
            &crate::layout::Layout::project(dir.path()),
            &[".claude".to_string()],
            &[],
            &TargetSyncContext {
                old_lock: &old_lock,
                ignore_rules: no_ignore_rules(),
                force: false,
                saves: saves(dir.path()),
                kept_loadable: none_kept(),
                orphan_preserve_paths: Some(&preserve),
                dry_run: false,
                store: store(dir.path()),
            },
            &mut PendingTargets::default(),
            &mut diag,
        );

        assert!(target.join("agents/coder.md").exists());
        assert_eq!(results[0].items_removed, 0);
        assert!(
            !results[0]
                .removed_dest_paths
                .iter()
                .any(|path| path == "agents/coder.md"),
            "selective steady-state must not remove managed native agent before compile"
        );
    }

    #[test]
    fn cleanup_orphans_removes_what_mars_wrote_and_keeps_what_changed() {
        let dir = TempDir::new().unwrap();
        let target_root = dir.path().join(".agents");
        std::fs::create_dir_all(target_root.join("agents")).unwrap();
        std::fs::write(target_root.join("agents/coder.md"), "# Managed").unwrap();
        std::fs::write(target_root.join("agents/orphan.md"), "# Orphan").unwrap();
        std::fs::write(target_root.join("agents/edited.md"), "# Edited by hand").unwrap();

        let mut expected = HashSet::new();
        expected.insert(
            DestPath::new(r"agents\coder.md")
                .unwrap()
                .as_str()
                .to_string(),
        );

        let previous = lock_with_target_outputs(
            ".agents",
            &[
                ("agents/coder.md", "sha256:coder"),
                ("agents/orphan.md", &hash::hash_bytes(b"# Orphan")),
                ("agents/edited.md", &hash::hash_bytes(b"# As installed")),
            ],
        );
        let mut removed_dest_paths = Vec::new();
        let mut diag = DiagnosticCollector::new();
        let ctx = target_sync_ctx(&previous, false, dir.path());
        let removed = cleanup_orphans(
            &crate::layout::Layout::project(dir.path()),
            ".agents",
            &expected,
            &ctx,
            &mut PendingTargets::default(),
            &mut removed_dest_paths,
            &mut Vec::new(),
            &mut diag,
        )
        .unwrap();

        assert_eq!(removed, 1);
        assert!(target_root.join("agents/coder.md").exists());
        assert!(!target_root.join("agents/orphan.md").exists());
        assert!(target_root.join("agents/edited.md").exists());
        removed_dest_paths.sort();
        assert_eq!(removed_dest_paths, ["agents/edited.md", "agents/orphan.md"]);
        let diagnostics = diag.drain();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "output-kept");
        assert!(diagnostics[0].message.contains("agents/edited.md"));
    }

    #[test]
    fn sync_skipped_warns_on_divergent_target_and_preserves_local_content() {
        let dir = TempDir::new().unwrap();
        let mars_dir = dir.path().join(".mars");
        let target = dir.path().join(".agents");

        std::fs::create_dir_all(mars_dir.join("agents")).unwrap();
        std::fs::write(mars_dir.join("agents/coder.md"), "# Canonical").unwrap();

        std::fs::create_dir_all(target.join("agents")).unwrap();
        std::fs::write(target.join("agents/coder.md"), "# Locally edited").unwrap();

        let checksum = hash::hash_bytes(b"# Canonical");
        let outcomes = vec![make_skipped_with_checksum("agents/coder.md", &checksum)];
        let mut diag = DiagnosticCollector::new();
        let results = sync_managed_targets(
            &crate::layout::Layout::project(dir.path()),
            &[".agents".to_string()],
            &outcomes,
            &target_sync_ctx(
                &lock_with_target_outputs(".agents", &[("agents/coder.md", "sha256:coder")]),
                false,
                dir.path(),
            ),
            &mut PendingTargets::default(),
            &mut diag,
        );

        assert_eq!(results[0].items_synced, 0);
        assert_eq!(
            std::fs::read_to_string(target.join("agents/coder.md")).unwrap(),
            "# Locally edited"
        );

        let diagnostics = diag.drain();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "target-divergent" && d.message.contains("agents/coder.md"))
        );
    }

    #[test]
    fn sync_skipped_pending_deletion_reports_missing_installed_claim() {
        let dir = TempDir::new().unwrap();
        let mars_dir = dir.path().join(".mars");
        let target = dir.path().join(".agents");

        std::fs::create_dir_all(mars_dir.join("agents")).unwrap();
        std::fs::write(mars_dir.join("agents/coder.md"), "# Canonical").unwrap();
        std::fs::create_dir_all(target.join("agents")).unwrap();
        std::fs::write(target.join("agents/coder.md"), "# User replacement").unwrap();

        let checksum = hash::hash_bytes(b"# Canonical");
        let outcomes = vec![make_skipped_with_checksum("agents/coder.md", &checksum)];
        let mut lock = lock_with_target_outputs(".agents", &[("agents/coder.md", "sha256:old")]);
        lock.items.get_mut("agent/coder.md").unwrap().outputs[0].mark_pending_deletion();
        let mut diag = DiagnosticCollector::new();

        let results = sync_managed_targets(
            &crate::layout::Layout::project(dir.path()),
            &[".agents".to_string()],
            &outcomes,
            &target_sync_ctx(&lock, false, dir.path()),
            &mut PendingTargets::default(),
            &mut diag,
        );

        assert_eq!(results[0].items_synced, 0);
        assert_eq!(
            std::fs::read_to_string(target.join("agents/coder.md")).unwrap(),
            "# User replacement"
        );
        let diagnostics = diag.drain();
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "target-unmanaged-collision"
                    && diagnostic.message.contains("no installed-content claim")
            }),
            "a pending-deletion record carries no installed-content authority"
        );
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code != "target-divergent")
        );
    }

    #[test]
    fn sync_preserves_handwritten_collision_when_lock_only_tracks_mars() {
        let dir = TempDir::new().unwrap();
        let mars_dir = dir.path().join(".mars");
        let target = dir.path().join(".opencode");

        std::fs::create_dir_all(mars_dir.join("agents")).unwrap();
        std::fs::write(mars_dir.join("agents/design-lead.md"), "# Canonical").unwrap();
        std::fs::create_dir_all(target.join("agents")).unwrap();
        std::fs::write(target.join("agents/opencode-only-test.md"), "# custom").unwrap();
        std::fs::write(target.join("agents/design-lead.md"), "# hand-written").unwrap();

        let mut lock = InstalledRecords::default();
        lock.items.insert(
            "agent/design-lead".to_string(),
            LockedItemV2 {
                source: "test".into(),
                kind: ItemKind::Agent,
                version: None,
                source_checksum: "sha256:src".into(),
                source_path: None,
                append_instructions: None,
                outputs: vec![OutputRecord::installed(
                    ".mars".to_string(),
                    "agents/design-lead.md".into(),
                    "sha256:mars".into(),
                )],
            },
        );

        let outcomes = vec![make_outcome("agents/design-lead.md", ActionTaken::Removed)];
        let mut diag = DiagnosticCollector::new();

        let results = sync_managed_targets(
            &crate::layout::Layout::project(dir.path()),
            &[".opencode".to_string()],
            &outcomes,
            &target_sync_ctx(&lock, false, dir.path()),
            &mut PendingTargets::default(),
            &mut diag,
        );

        assert_eq!(results[0].items_removed, 0);
        assert!(target.join("agents/opencode-only-test.md").exists());
        assert!(target.join("agents/design-lead.md").exists());
        assert_eq!(
            std::fs::read_to_string(target.join("agents/design-lead.md")).unwrap(),
            "# hand-written"
        );
    }

    #[test]
    fn sync_installed_does_not_overwrite_untracked_collision_in_linked_target() {
        let dir = TempDir::new().unwrap();
        let mars_dir = dir.path().join(".mars");
        let target = dir.path().join(".agents");

        std::fs::create_dir_all(mars_dir.join("agents")).unwrap();
        std::fs::write(mars_dir.join("agents/coder.md"), "# Canonical").unwrap();
        std::fs::create_dir_all(target.join("agents")).unwrap();
        std::fs::write(target.join("agents/coder.md"), "# hand-written").unwrap();

        let mut lock = InstalledRecords::default();
        lock.items.insert(
            "agent/coder".to_string(),
            LockedItemV2 {
                source: "test".into(),
                kind: ItemKind::Agent,
                version: None,
                source_checksum: "sha256:src".into(),
                source_path: None,
                append_instructions: None,
                outputs: vec![OutputRecord::installed(
                    ".mars".to_string(),
                    "agents/coder.md".into(),
                    "sha256:mars".into(),
                )],
            },
        );

        let outcomes = vec![make_outcome("agents/coder.md", ActionTaken::Installed)];
        let mut diag = DiagnosticCollector::new();

        let results = sync_managed_targets(
            &crate::layout::Layout::project(dir.path()),
            &[".agents".to_string()],
            &outcomes,
            &target_sync_ctx(&lock, false, dir.path()),
            &mut PendingTargets::default(),
            &mut diag,
        );

        assert_eq!(results[0].items_synced, 0);
        assert_eq!(
            std::fs::read_to_string(target.join("agents/coder.md")).unwrap(),
            "# hand-written"
        );
        let diagnostics = diag.drain();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "target-unmanaged-collision")
        );
    }

    #[test]
    fn sync_force_adopts_untracked_collision_in_linked_target() {
        let dir = TempDir::new().unwrap();
        let mars_dir = dir.path().join(".mars");
        let target = dir.path().join(".agents");

        std::fs::create_dir_all(mars_dir.join("agents")).unwrap();
        std::fs::write(mars_dir.join("agents/coder.md"), "# Canonical").unwrap();
        std::fs::create_dir_all(target.join("agents")).unwrap();
        std::fs::write(target.join("agents/coder.md"), "# hand-written").unwrap();

        let mut lock = InstalledRecords::default();
        lock.items.insert(
            "agent/coder".to_string(),
            LockedItemV2 {
                source: "test".into(),
                kind: ItemKind::Agent,
                version: None,
                source_checksum: "sha256:src".into(),
                source_path: None,
                append_instructions: None,
                outputs: vec![OutputRecord::installed(
                    ".mars".to_string(),
                    "agents/coder.md".into(),
                    "sha256:mars".into(),
                )],
            },
        );

        let outcomes = vec![make_outcome("agents/coder.md", ActionTaken::Installed)];
        let mut diag = DiagnosticCollector::new();

        let results = sync_managed_targets(
            &crate::layout::Layout::project(dir.path()),
            &[".agents".to_string()],
            &outcomes,
            &target_sync_ctx(&lock, true, dir.path()),
            &mut PendingTargets::default(),
            &mut diag,
        );

        assert_eq!(results[0].items_synced, 1);
        assert_eq!(
            std::fs::read_to_string(target.join("agents/coder.md")).unwrap(),
            "---\n# managed by mars\n---\n# Canonical"
        );
        assert!(!results[0].synced_outputs.is_empty());
        let diagnostics = diag.drain();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "target-unmanaged-adopted")
        );
    }
}
