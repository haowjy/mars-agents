//! Remove everything Mars installed for a set of targets: `mars unlink` and a sync that finds a
//! target no config file names both end here, so what leaves is the same.

use crate::layout::Layout;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mars_schema::item::ItemKind;

use crate::diagnostic::{Diagnostic, DiagnosticCollector, ItemGroup};
use crate::error::MarsError;
use crate::lock::{LockFile, OutputRecord};

use super::pending_targets::{PendingFile, PendingTargetOp, PendingTargets};
use super::skill;

/// What a recorded output is now, set against what Mars wrote.
pub(crate) enum Check {
    /// Nothing is at the path.
    Absent,
    /// It is what Mars wrote, or a pending deletion that must finish.
    Own,
    /// It is not what Mars wrote, so it stays.
    Changed,
}

/// What became of one recorded output.
pub(crate) enum Removal {
    Absent,
    Removed,
    Kept,
    Failed(MarsError),
}

/// "What Mars wrote" is the record's `installed_checksum` compared with the hash of the output
/// as the lock computes it: a file for an agent, the tree for a hook or MCP server, and for a
/// skill whose `shipped` files are known, those files alone (`skill::shipped_hash`), so a file
/// the user added beside them does not count. Without that list a skill is hashed whole, and an
/// added file makes it `Changed`, as does a tree that cannot be hashed (a dangling symlink, a
/// FIFO): Mars cannot show it is its own copy. A skill Mars was already writing or removing
/// (`in_flight`) is its own while each shipped file is gone or at a hash that operation recorded,
/// whatever the lock says, so a removal killed half way finishes and an edit made since stays. A
/// pending-deletion record otherwise has no checksum and is `Own`: it exists to retry a removal
/// Mars had already decided on.
fn check(
    path: &Path,
    kind: ItemKind,
    record: &OutputRecord,
    shipped: Option<&BTreeSet<String>>,
    in_flight: Option<&BTreeMap<String, PendingFile>>,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> Result<Check, MarsError> {
    match path.symlink_metadata() {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Check::Absent),
        Err(error) => return Err(MarsError::io("read metadata for", path, error)),
    }
    if let (Some(shipped), Some(files)) = (shipped, in_flight) {
        return Ok(if skill::in_flight_own(path, shipped, files) {
            Check::Own
        } else {
            Check::Changed
        });
    }
    let Some(recorded) = record.installed_checksum() else {
        return Ok(Check::Own);
    };
    let current = match shipped {
        Some(shipped) => skill::shipped_hash(path, shipped),
        None if kind != ItemKind::Agent
            && !crate::lock::is_generated_hook_file(kind, record.dest_path.as_str()) =>
        {
            let dir = crate::hash::normalize_item_dir(path, kind);
            crate::hash::compute_installed_dir_hash(dir, item_ignore, Some(recorded)).ok()
        }
        None => crate::hash::compute_output_hash(path, kind, record.dest_path.as_str())
            .ok()
            .map(crate::types::ContentHash::from),
    };
    Ok(if current.as_ref() == Some(recorded) {
        Check::Own
    } else {
        Check::Changed
    })
}

/// Remove the output `record` names at `path` (not a skill), unless it is no longer what Mars
/// wrote.
pub(crate) fn remove_recorded(path: &Path, kind: ItemKind, record: &OutputRecord) -> Removal {
    Judged {
        check: check(path, kind, record, None, None, None),
        target: String::new(),
        dest_rel: String::new(),
        path: path.to_path_buf(),
        shipped: None,
        journal: None,
    }
    .remove()
}

/// A recorded output a removal has looked at, before it deletes anything.
pub(crate) struct Judged {
    target: String,
    dest_rel: String,
    path: PathBuf,
    shipped: Option<BTreeSet<String>>,
    check: Result<Check, MarsError>,
    /// For a skill Mars is about to remove file by file: the in-flight entry to journal first.
    journal: Option<PendingTargetOp>,
}

/// Look at the output `record` names in `target` (rooted at `target_root`), with the files a skill
/// shipped from `pending` and the `.mars` copy in `store`.
pub(crate) fn judge(
    store: &Path,
    target_root: &Path,
    target: &str,
    kind: ItemKind,
    record: &OutputRecord,
    pending: &PendingTargets,
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
) -> Judged {
    let dest_rel = record.dest_path.as_str();
    let path = target_root.join(dest_rel);
    let entry = pending.active_for(target, dest_rel, Some(record));
    let recorded = record.installed_checksum();
    let shipped = skill::shipped_for_removal(
        store,
        target_root,
        kind,
        target,
        dest_rel,
        recorded,
        entry,
        ignore_rules,
    );
    let item_ignore = if target == crate::lock::CANONICAL_TARGET_ROOT {
        ignore_rules.get(dest_rel)
    } else {
        ignore_rules.get_for_target(kind, target, dest_rel)
    };
    let in_flight = entry.and_then(PendingTargetOp::in_flight);
    let check = check(
        &path,
        kind,
        record,
        shipped.as_ref(),
        in_flight,
        item_ignore,
    );
    let journal = match (&check, &shipped) {
        (Ok(Check::Own), Some(shipped)) if in_flight.is_none() => {
            Some(skill::in_flight_removal(&path, shipped, recorded))
        }
        _ => None,
    };
    Judged {
        target: target.to_string(),
        dest_rel: dest_rel.to_string(),
        path,
        shipped,
        check,
        journal,
    }
}

impl Judged {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn dest_rel(&self) -> &str {
        &self.dest_rel
    }

    /// Remove the output, unless it is no longer what Mars wrote. A skill whose `shipped` files
    /// are known loses only those, and the directory with them once nothing else is in it.
    pub(crate) fn remove(self) -> Removal {
        let removed = match self.check {
            Ok(Check::Absent) => return Removal::Absent,
            Ok(Check::Changed) => return Removal::Kept,
            Ok(Check::Own) => match &self.shipped {
                Some(shipped) => skill::remove_shipped(&self.path, shipped),
                None => crate::platform::fs::safe_remove(&self.path),
            },
            Err(error) => Err(error),
        };
        match removed {
            Ok(()) => Removal::Removed,
            Err(error) => Removal::Failed(error),
        }
    }
}

/// Journal, in one write, the in-flight entry of each skill in `judged` about to be removed, so a
/// removal killed half way is finished by the next run rather than reported as an edit.
pub(crate) fn journal_removals(
    layout: &Layout,
    pending: &mut PendingTargets,
    judged: &mut [Judged],
) -> Result<(), MarsError> {
    for judged in judged {
        if let Some(op) = judged.journal.take() {
            pending.set(&judged.target, &judged.dest_rel, op);
        }
    }
    pending.save(layout)
}

/// Say, once per target, which outputs Mars left because they changed after it wrote them.
pub(crate) fn report_kept(target_root: &str, dest_path: &str, diag: &mut DiagnosticCollector) {
    diag.warn_each(
        ItemGroup {
            code: "output-kept",
            subject: target_root,
            describe: describe_kept,
        },
        format!("`{dest_path}`"),
    );
}

/// Say, once per target, which outputs could not be removed. Their records stay as pending
/// deletions. `error` names the path, and a removal two passes tried is listed once.
pub(crate) fn report_failed(target_root: &str, error: &MarsError, diag: &mut DiagnosticCollector) {
    diag.error_each(
        ItemGroup {
            code: "output-remove-failed",
            subject: target_root,
            describe: |target, count, names| {
                let (noun, it) = if count == 1 {
                    ("output", "it")
                } else {
                    ("outputs", "them")
                };
                format!(
                    "could not remove {count} {noun} Mars installed in `{target}`, and keeps \
                     {it} on record for the next sync to retry: {names}"
                )
            },
        },
        error.to_string(),
    );
}

fn describe_kept(target: &str, count: usize, names: &str) -> String {
    let (noun, tracks, theirs) = if count == 1 {
        ("output", "it, so it is yours", "it")
    } else {
        ("outputs", "them, so they are yours", "them")
    };
    format!(
        "left {count} {noun} in `{target}` that changed after Mars installed {theirs}: {names}. \
         Mars no longer tracks {tracks} to keep or delete"
    )
}

/// What `remove_served` would do to `served`, by `(target root, dest path)` in root then path
/// order: the outputs it would delete (still there, and what Mars wrote, including the
/// `.mars/<surface>/<target>/` copies of per-target items) and the ones it would keep.
pub(crate) struct RemovalPreview {
    pub removed: Vec<(String, String)>,
    pub kept: Vec<(String, String)>,
}

pub(crate) fn preview_removal(layout: &Layout, served: &LockFile) -> RemovalPreview {
    let mut removed = BTreeSet::new();
    let mut kept = BTreeSet::new();
    // Read-only: an unreadable record previews as if there were none.
    let pending = PendingTargets::load(layout).unwrap_or_default();
    let ignore_rules = crate::fs::ignore::InstalledIgnoreRules::load(layout.store());
    for item in served.items.values() {
        for record in &item.outputs {
            let pair = (record.target_root.clone(), record.dest_path.to_string());
            let judged = judge(
                layout.store(),
                &layout.target(&record.target_root),
                &record.target_root,
                item.kind,
                record,
                &pending,
                &ignore_rules,
            );
            match judged.check {
                Ok(Check::Own) => removed.insert(pair),
                Ok(Check::Changed) => kept.insert(pair),
                _ => false,
            };
        }
    }
    RemovalPreview {
        removed: removed.into_iter().collect(),
        kept: kept.into_iter().collect(),
    }
}

/// What `remove_served` did: the `(target root, dest path)` of each output it deleted, by
/// root then path, and what it has to say.
pub(crate) struct Removed {
    pub outputs: Vec<(String, String)>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Delete what `served` records (files, hook and MCP entries, the empty directories they leave)
/// and put back into `lock` any record whose removal could not be confirmed: an output that
/// failed to delete (as a pending deletion, retried by the next run), or a hook or MCP entry the
/// user edited. An output that changed since Mars wrote it stays and loses its record
/// (`remove_recorded`). `served` is the half of the lock `LockFile::split_targets` set aside; a
/// crash before the caller writes `lock` leaves the records, and the next run removes the rest.
pub(crate) fn remove_served(
    layout: &Layout,
    lock: &mut LockFile,
    mut served: LockFile,
) -> Result<Removed, MarsError> {
    let targets = served.recorded_targets();
    let mut diagnostics = DiagnosticCollector::new();

    // A directory's contents go before it.
    let mut outputs: Vec<(String, ItemKind, OutputRecord)> = served
        .items
        .values()
        .flat_map(|item| item.outputs.iter().map(|output| (item.kind, output)))
        .map(|(kind, output)| (output.target_root.clone(), kind, output.clone()))
        .collect();
    outputs.sort_by_key(|(_, _, output)| {
        std::cmp::Reverse(output.dest_path.as_str().matches('/').count())
    });
    let mut pending = PendingTargets::load(layout)?;
    let ignore_rules = crate::fs::ignore::InstalledIgnoreRules::load(layout.store());
    let mut judged: Vec<Judged> = outputs
        .into_iter()
        .map(|(root, kind, record)| {
            judge(
                layout.store(),
                &layout.target(&root),
                &root,
                kind,
                &record,
                &pending,
                &ignore_rules,
            )
        })
        .collect();
    journal_removals(layout, &mut pending, &mut judged)?;
    let mut failed = BTreeSet::new();
    let mut removed = BTreeSet::new();
    for judged in judged {
        let root = judged.target.clone();
        let dest_path = judged.dest_rel.clone();
        let path = judged.path.clone();
        let root_dir = layout.target(&root);
        match judged.remove() {
            Removal::Absent => {}
            Removal::Removed => {
                removed.insert((root.clone(), dest_path.clone()));
                if let Some(parent) = path.parent() {
                    remove_empty_ancestors(parent, &root_dir);
                }
            }
            Removal::Kept => report_kept(&root, &dest_path, &mut diagnostics),
            Removal::Failed(error) => {
                report_failed(&root, &error, &mut diagnostics);
                failed.insert((root, dest_path));
            }
        }
    }
    let mut unremoved = LockFile::empty();
    unremoved.items = std::mem::take(&mut served.items);
    unremoved.items.retain(|_, item| {
        item.outputs.retain_mut(|output| {
            let failed =
                failed.contains(&(output.target_root.clone(), output.dest_path.to_string()));
            if failed {
                output.mark_pending_deletion();
            }
            failed
        });
        !item.outputs.is_empty()
    });
    lock.join(unremoved);

    let retention = crate::surface_ownership::retention::RemovalPlan::build(
        &served.config_entries,
        &std::collections::BTreeMap::new(),
    )
    .execute(
        |operation, diagnostics| {
            crate::compiler::config_entries::remove_hooks(operation, layout, diagnostics)
        },
        &mut diagnostics,
    );
    let reconciled = crate::compiler::config_entries::reconcile_all_keyed(
        layout,
        &served.config_entries,
        &std::collections::BTreeMap::new(),
        false,
        false,
        &mut diagnostics,
    );
    crate::compiler::config_entries::report_removed(
        retention.removed_keys(),
        &reconciled.removed,
        &mut diagnostics,
    );
    lock.config_entries
        .extend(retention.into_retained_records());
    for (target, records) in reconciled.records {
        lock.config_entries
            .entry(target)
            .or_default()
            .extend(records);
    }
    // A record put back stays in the file it came from.
    let restored: Vec<_> = served
        .provided_entries
        .into_iter()
        .filter(|(target, key)| {
            lock.config_entries
                .get(target)
                .is_some_and(|records| records.contains_key(key))
        })
        .collect();
    lock.provided_entries.extend(restored);

    // Removing config entries can empty a directory the outputs loop already passed.
    for target in targets {
        let dir = layout.target(&target);
        remove_empty_ancestors(&dir, &dir);
    }
    Ok(Removed {
        outputs: removed.into_iter().collect(),
        diagnostics: diagnostics.drain(),
    })
}

/// Remove the directories between a removed output and its kind directory (`skills/`) that
/// the removal emptied, such as `skills/dup__a/` once `skills/dup__a/b` is gone. The kind
/// directory itself stays. Best effort, like [`remove_empty_ancestors`].
pub(crate) fn remove_emptied_parents(removed: &Path, dest_path: &str) {
    let depth = dest_path.split('/').count().saturating_sub(2);
    for parent in removed.ancestors().skip(1).take(depth) {
        if std::fs::remove_dir(parent).is_err() {
            return;
        }
    }
}

/// Remove `start` and each parent up to and including `target_dir` while they are empty.
/// Best effort: no lock record depends on an empty directory, so the first error ends the walk
/// and a directory Mars cannot remove stays. Whether `target_dir` itself went.
pub(crate) fn remove_empty_ancestors(start: &Path, target_dir: &Path) -> bool {
    let mut current = Some(start);
    while let Some(path) = current {
        if !path.starts_with(target_dir) {
            return false;
        }
        match std::fs::remove_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
        if path == target_dir {
            return true;
        }
        current = path.parent();
    }
    false
}
