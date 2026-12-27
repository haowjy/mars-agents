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
use crate::lock::{LockFile, RecordRef};
use crate::platform::fs as fs_ops;
use crate::surface_ownership;
use crate::sync::apply::{ActionOutcome, ActionTaken};
use crate::types::ContentHash;

pub(crate) mod classify;
pub(crate) mod pending_targets;
pub(crate) mod removal;
pub(crate) mod skill;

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
}

pub struct TargetSyncContext<'a> {
    pub old_lock: &'a LockFile,
    pub(crate) ignore_rules: &'a crate::fs::ignore::InstalledIgnoreRules,
    pub force: bool,
    /// Where an edited copy is saved before it is replaced.
    pub(crate) saves: &'a crate::conflict_saves::ConflictSaves,
    pub(crate) kept_loadable: &'a KeptLoadable,
    /// Managed native agent paths to exempt from orphan cleanup (selective mode).
    pub orphan_preserve_paths: Option<&'a HashMap<String, HashSet<String>>>,
}

/// Sync all managed targets from .mars/ canonical store.
///
/// For each configured target, copies content from `.mars/agents/` and `.mars/skills/`
/// into the target directory.
/// Cleans up orphaned items that are no longer in the apply outcomes.
///
/// A failure in one target does not stop the others. Each is an `Error`, so the sync fails once
/// it is done.
pub fn sync_managed_targets(
    layout: &Layout,
    targets: &[String],
    outcomes: &[ActionOutcome],
    ctx: &TargetSyncContext<'_>,
    diag: &mut DiagnosticCollector,
) -> Vec<TargetSyncOutcome> {
    let mut results = Vec::new();

    for target_name in targets {
        match sync_one_target(layout, target_name, outcomes, ctx, diag) {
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
    locks: &[&LockFile],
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

/// What a dry run shows of what `sync_one_target` does to target copies: the same
/// classification and the same warnings, against the files the plan would install (a skill is
/// staged to a temporary directory to read them) and the `BeforeApply` entries it would record.
#[allow(clippy::too_many_arguments)]
pub(crate) fn preview_target_overwrites(
    layout: &Layout,
    locks: &[&LockFile],
    plan: &crate::sync::plan::SyncPlan,
    targets: &[String],
    outcomes: &[ActionOutcome],
    pre_apply_ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    post_apply_ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    force: bool,
    saves: &crate::conflict_saves::ConflictSaves,
    kept_loadable: &KeptLoadable,
    diag: &mut DiagnosticCollector,
) {
    use crate::sync::plan::PlannedAction;
    let Some(old_lock) = locks.first().copied() else {
        return;
    };
    let Ok(mut pending) = PendingTargets::load(layout) else {
        return;
    };
    before_apply(layout, plan, locks, pre_apply_ignore_rules, &mut pending);
    let planned: HashMap<&str, &crate::sync::target::TargetItem> = plan
        .actions
        .iter()
        .filter_map(|action| match action {
            PlannedAction::Install { target } | PlannedAction::Overwrite { target, .. } => {
                Some((target.dest_path.as_str(), target))
            }
            _ => None,
        })
        .collect();
    let staged: HashMap<&str, tempfile::TempDir> = outcomes
        .iter()
        .filter(|outcome| {
            outcome.item_id.kind == ItemKind::Skill
                && !matches!(outcome.action, ActionTaken::Removed)
        })
        .filter_map(|outcome| {
            let item = planned.get(outcome.dest_path.as_str())?;
            let stage = crate::sync::apply::stage(item).ok()?;
            Some((outcome.dest_path.as_str(), stage))
        })
        .collect();
    // Reads and hashes every installed copy, which is most of a dry run that changes nothing.
    // It only looks: the warnings are given below, in order.
    let compare = |target_name: &str| {
        let mut copies = Vec::new();
        for outcome in outcomes {
            let Some(dest_rel) = target_dest_rel(outcome, target_name) else {
                continue;
            };
            if matches!(outcome.action, ActionTaken::Removed) {
                continue;
            }
            let dest = layout.in_target(target_name, &dest_rel);
            let store_copy = layout.store().join(outcome.dest_path.as_str());
            let incoming = planned.get(outcome.dest_path.as_str()).copied();
            let recorded = old_lock.installed_checksum_for_output(target_name, &dest_rel);
            let item_ignore = incoming
                .and_then(|item| item.ignore_meta.as_ref())
                .or_else(|| post_apply_ignore_rules.get(outcome.dest_path.as_str()));
            let state = if outcome.item_id.kind == ItemKind::Skill {
                let source = match incoming {
                    Some(_) => match staged.get(outcome.dest_path.as_str()) {
                        Some(stage) => stage.path().join("skill"),
                        None => continue,
                    },
                    None => store_copy.clone(),
                };
                let kept = keeps_loadable(kept_loadable, outcome, target_name);
                let Some(copy) = skill::prepare_quiet(&source, target_name, kept, item_ignore)
                else {
                    continue;
                };
                let entry = pending.active(old_lock, target_name, &dest_rel);
                let store_copy = skill::is_real_dir(&store_copy).then_some(store_copy.as_path());
                let mut shipped = skill::shipped(
                    &dest,
                    target_name,
                    &copy,
                    store_copy,
                    item_ignore,
                    recorded,
                    entry,
                );
                match skill::classify_write(&dest, &copy, &mut shipped, recorded, entry, force) {
                    Ok(state) => state,
                    Err(path) => {
                        copies.push((dest_rel, dest, Err(path)));
                        continue;
                    }
                }
            } else {
                let desired = if outcome.item_id.kind == ItemKind::Agent {
                    let bytes = match incoming {
                        Some(item) => match &item.rewritten_content {
                            Some(content) => Some(content.as_bytes().to_vec()),
                            None => std::fs::read(&item.source_path).ok(),
                        },
                        None => std::fs::read(&store_copy).ok(),
                    };
                    bytes.map(|bytes| {
                        let stamped = crate::compiler::agents::stamp::apply_markdown(&bytes);
                        ContentHash::from(crate::hash::hash_bytes(&stamped))
                    })
                } else {
                    match incoming {
                        Some(item) => item.expected_installed_hash().ok(),
                        None => desired_projected_dir_hash(
                            &store_copy,
                            outcome.item_id.kind,
                            item_ignore,
                            recorded,
                        )
                        .ok(),
                    }
                };
                let Some(desired) = desired else {
                    continue;
                };
                classify::classify_copy(
                    &dest,
                    outcome.item_id.kind,
                    &desired,
                    recorded,
                    item_ignore,
                )
            };
            let existing_stamped = outcome.item_id.kind == ItemKind::Agent
                && recorded.is_none()
                && dest
                    .symlink_metadata()
                    .ok()
                    .is_some_and(|m| m.is_file() && !m.file_type().is_symlink())
                && std::fs::read(&dest)
                    .ok()
                    .is_some_and(|bytes| crate::compiler::agents::stamp::has_stamp(&bytes, false));
            let action = if existing_stamped {
                match state {
                    classify::TargetDest::Unclaimed { matches: true } => TargetAction::Record,
                    _ => TargetAction::Write,
                }
            } else {
                state.action(classify::package_changed(&outcome.action), force)
            };
            copies.push((dest_rel, dest, Ok(action)));
        }
        copies
    };
    let compared: Vec<_> = std::thread::scope(|scope| {
        let running: Vec<_> = targets
            .iter()
            .map(|target_name| scope.spawn(|| compare(target_name)))
            .collect();
        running
            .into_iter()
            .map(|target| target.join().expect("comparing a target does not panic"))
            .collect()
    });
    for (target_name, copies) in targets.iter().zip(compared) {
        for (dest_rel, dest, action) in copies {
            match action {
                Ok(action) => {
                    approve(
                        action,
                        old_lock,
                        target_name,
                        &dest_rel,
                        &dest,
                        force,
                        saves,
                        diag,
                    );
                }
                Err(path) => warn_collision(target_name, &dest_rel, &path, diag),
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
    old_lock: &LockFile,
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

/// One copy a target sync has decided to make (or confirm), before it writes anything.
struct PlannedCopy<'a> {
    outcome: &'a ActionOutcome,
    dest_rel: String,
    source: std::path::PathBuf,
    dest: std::path::PathBuf,
    record_only: bool,
    skill: Option<PlannedSkill>,
    agent_bytes: Option<Vec<u8>>,
    item_ignore: Option<&'a crate::fs::ignore::InstalledItemIgnore>,
}

struct PlannedSkill {
    copy: crate::compiler::variants::SkillProjection,
    shipped: std::collections::BTreeSet<String>,
    /// The in-flight entry to journal before writing a copy the lock claims.
    journal: Option<PendingTargetOp>,
}

fn sync_one_target(
    layout: &Layout,
    target_name: &str,
    outcomes: &[ActionOutcome],
    ctx: &TargetSyncContext<'_>,
    diag: &mut DiagnosticCollector,
) -> Result<TargetSyncOutcome, MarsError> {
    let mars_dir = layout.store();
    let target_root = layout.target(target_name);
    let mut items_synced = 0;
    let mut errors = Vec::new();
    let mut synced_outputs = Vec::new();
    let mut removed_dest_paths = Vec::new();

    std::fs::create_dir_all(&target_root)
        .map_err(|error| MarsError::io("create directory", &target_root, error))?;
    let mut pending = PendingTargets::load(layout)?;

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
        &mut pending,
        &mut removed_dest_paths,
        &mut errors,
        diag,
    )?;

    let mut planned = Vec::new();
    for (outcome, dest_rel) in copies {
        let source = mars_dir.join(outcome.dest_path.as_str());
        if !surface_ownership::target_dest_exists(&source) {
            continue;
        }
        let dest = target_root.join(&dest_rel);
        match plan_copy(
            outcome,
            source,
            dest,
            dest_rel,
            target_name,
            &pending,
            ctx,
            diag,
        ) {
            Ok(Some(copy)) => planned.push(copy),
            Ok(None) => {}
            Err(error) => {
                report_copy_failed(target_name, &error, diag);
                errors.push(error.to_string());
            }
        }
    }

    // Every skill copy the lock claims is journaled, in one write, before any of its files change.
    for copy in &planned {
        if let Some(op) = copy.skill.as_ref().and_then(|skill| skill.journal.clone()) {
            pending.set(target_name, &copy.dest_rel, op);
        }
    }
    pending.save(layout)?;

    for copy in planned {
        let dest_rel = copy.dest_rel.clone();
        match write_copy(copy, target_name, diag) {
            Ok((wrote, installed_checksum)) => {
                items_synced += usize::from(wrote);
                synced_outputs.push(TargetSyncedOutput {
                    dest_path: dest_rel,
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
    })
}

/// Classify one outcome's copy in `target_name` and decide, with the warnings that go with it,
/// whether the sync writes it. `None` when the destination is left alone.
#[allow(clippy::too_many_arguments)]
fn plan_copy<'a>(
    outcome: &'a ActionOutcome,
    source: std::path::PathBuf,
    dest: std::path::PathBuf,
    dest_rel: String,
    target_name: &str,
    pending: &PendingTargets,
    ctx: &TargetSyncContext<'a>,
    diag: &mut DiagnosticCollector,
) -> Result<Option<PlannedCopy<'a>>, MarsError> {
    let kind = outcome.item_id.kind;
    let recorded = ctx
        .old_lock
        .installed_checksum_for_output(target_name, &dest_rel);
    let item_ignore = ctx.ignore_rules.get(outcome.dest_path.as_str());
    let (state, skill, agent_bytes) = if kind == ItemKind::Skill {
        let name = outcome.item_id.name.as_str();
        if skill::skill_variant_key(target_name).is_some() {
            crate::compiler::variants::validate_skill_variants(&source, name, diag);
        }
        let kept = keeps_loadable(ctx.kept_loadable, outcome, target_name);
        let copy = skill::prepare(&source, target_name, kept, item_ignore)?;
        let entry = pending.active(ctx.old_lock, target_name, &dest_rel);
        let mut shipped = skill::shipped(
            &dest,
            target_name,
            &copy,
            Some(&source),
            item_ignore,
            recorded,
            entry,
        );
        let state =
            match skill::classify_write(&dest, &copy, &mut shipped, recorded, entry, ctx.force) {
                Ok(state) => state,
                Err(path) => {
                    warn_collision(target_name, &dest_rel, &path, diag);
                    return Ok(None);
                }
            };
        (
            state,
            Some(PlannedSkill {
                copy,
                shipped,
                journal: None,
            }),
            None,
        )
    } else if kind == ItemKind::Agent {
        let raw = std::fs::read(&source).map_err(|error| MarsError::io("read", &source, error))?;
        let stamped = crate::compiler::agents::stamp::apply_markdown(&raw);
        let desired = ContentHash::from(crate::hash::hash_bytes(&stamped));
        (
            classify::classify_copy(&dest, kind, &desired, recorded, None),
            None,
            Some(stamped),
        )
    } else {
        let desired = desired_projected_dir_hash(&source, kind, item_ignore, recorded)?;
        (
            classify::classify_copy(&dest, kind, &desired, recorded, item_ignore),
            None,
            None,
        )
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
    let action = if existing_stamped {
        match state {
            classify::TargetDest::Unclaimed { matches: true } => TargetAction::Record,
            _ => TargetAction::Write,
        }
    } else {
        state.action(classify::package_changed(&outcome.action), ctx.force)
    };
    if !approve(
        action,
        ctx.old_lock,
        target_name,
        &dest_rel,
        &dest,
        ctx.force,
        ctx.saves,
        diag,
    ) {
        return Ok(None);
    }
    let record_only = action == TargetAction::Record;
    let skill = skill.map(|mut planned| {
        if !record_only && let Some(recorded) = recorded {
            planned.journal = Some(skill::in_flight_write(
                &dest,
                &planned.copy,
                &planned.shipped,
                recorded,
            ));
        }
        planned
    });
    Ok(Some(PlannedCopy {
        outcome,
        dest_rel,
        source,
        dest,
        record_only,
        skill,
        agent_bytes,
        item_ignore,
    }))
}

/// Make the copy `plan_copy` decided on. Whether anything was written, and the checksum to record.
fn write_copy(
    copy: PlannedCopy<'_>,
    target_name: &str,
    diag: &mut DiagnosticCollector,
) -> Result<(bool, ContentHash), MarsError> {
    match (copy.skill, copy.agent_bytes) {
        (Some(skill), _) => {
            let wrote = if copy.record_only {
                fs_ops::match_executable_bits(&copy.source, &copy.dest)?
            } else {
                skill::write(&copy.source, &copy.dest, &skill.copy, &skill.shipped)?
            };
            skill.copy.record_lossiness(
                copy.outcome.item_id.name.as_str(),
                &[RecordRef::output(target_name, &copy.dest_rel)],
                diag,
            );
            Ok((wrote, skill.copy.installed_checksum.clone()))
        }
        (None, Some(bytes)) => {
            let checksum = ContentHash::from(crate::hash::hash_bytes(&bytes));
            let wrote = if copy.record_only
                || std::fs::read(&copy.dest).ok().as_deref() == Some(bytes.as_slice())
            {
                false
            } else {
                if let Some(parent) = copy.dest.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| MarsError::io("create directory", parent, error))?;
                }
                crate::fs::atomic_write(&copy.dest, &bytes)?;
                true
            };
            Ok((wrote, checksum))
        }
        (None, None) => {
            let wrote = if copy.record_only {
                let kind = copy.outcome.item_id.kind;
                fs_ops::match_executable_bits(
                    crate::hash::normalize_item_dir(&copy.source, kind),
                    crate::hash::normalize_item_dir(&copy.dest, kind),
                )?
            } else {
                copy_item_to_target(&copy.source, &copy.dest, copy.item_ignore)?
            };
            let checksum =
                hash_target_dest(&copy.dest, copy.outcome.item_id.kind, copy.item_ignore)?;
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
) -> Result<bool, MarsError> {
    if let Some(parent) = dest.parent() {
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
        crate::fs::atomic_install_dir_projected(source, dest, compiled.as_ref())?;
    } else if metadata.is_file() {
        if fs_ops::file_content_equal(source, dest)? {
            return Ok(false);
        }
        fs_ops::atomic_copy_file(source, dest)?;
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
        match judged.remove() {
            Removal::Absent => removed_dest_paths.push(dest_rel),
            Removal::Removed => {
                removal::remove_emptied_parents(&path, &dest_rel);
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
    use crate::lock::{LockFile, LockedItemV2, OutputRecord};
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

    fn lock_with_target_outputs(target: &str, outputs: &[(&str, &str)]) -> LockFile {
        let mut lock = LockFile::empty();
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
        old_lock: &'a LockFile,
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
        }
    }

    fn no_ignore_rules() -> &'static crate::fs::ignore::InstalledIgnoreRules {
        Box::leak(Box::default())
    }

    fn none_kept() -> &'static KeptLoadable {
        Box::leak(Box::default())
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
            &target_sync_ctx(&LockFile::empty(), false, dir.path()),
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
            },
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

        let mut lock = LockFile::empty();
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

        let mut lock = LockFile::empty();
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

        let mut lock = LockFile::empty();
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
