use std::path::Path;

use crate::error::MarsError;
use crate::fs::ignore::{
    InstalledIgnoreRules, InstalledItemIgnore, UnignoredAddition, find_unignored_additions,
};
use crate::hash;
use crate::lock::{CANONICAL_TARGET_ROOT, LockFile, LockIndex, LockedItem};
use crate::sync::target::{TargetItem, TargetState};
use crate::types::ContentHash;
use mars_schema::item::ItemKind;

#[derive(Debug, Clone)]
pub struct SyncDiff {
    pub items: Vec<DiffEntry>,
}

#[derive(Debug, Clone)]
pub enum DiffEntry {
    /// New item not in lock or on disk.
    Add { target: TargetItem },
    /// Source changed, local unchanged → clean update.
    Update { target: TargetItem },
    /// Source unchanged, local unchanged → skip.
    Unchanged {
        target: TargetItem,
        locked: LockedItem,
    },
    /// Source changed AND local changed → needs merge.
    Conflict { target: TargetItem },
    /// In lock but not in target → should be removed. `edited` when the copy on disk differs
    /// from what Mars installed.
    Orphan { locked: LockedItem, edited: bool },
    /// Local modification, source unchanged → keep local.
    LocalModified {
        target: TargetItem,
        additions: Vec<UnignoredAddition>,
    },
}

pub fn compute(root: &Path, lock: &LockFile, target: &TargetState) -> Result<SyncDiff, MarsError> {
    let mut items = Vec::new();
    let lock_index = LockIndex::new(lock);
    let ignore_rules = InstalledIgnoreRules::load(root);

    for (_dest_key, target_item) in &target.items {
        if let Some(locked_item) =
            lock_index.find_output(CANONICAL_TARGET_ROOT, &target_item.dest_path)
        {
            let effective_installed = target_item.expected_installed_hash()?;
            let source_changed = target_item.source_hash != locked_item.source_checksum
                || effective_installed != locked_item.installed_checksum;

            let disk_path = target_item.dest_path.resolve(root);
            // Already the planned bytes is not a local edit: a sync killed after it wrote `.mars`,
            // before its lock write, leaves exactly that.
            let local_changed = edited(
                target_item.dest_path.as_str(),
                &disk_path,
                target_item.id.kind,
                &locked_item,
                Some(&effective_installed),
                &ignore_rules,
                target_item.ignore_meta.as_ref(),
            )?;

            match (source_changed, local_changed) {
                (false, false) => {
                    if disk_path.exists() && target_item.source_name != locked_item.source {
                        // Identical bytes can still transfer ownership. A write outcome
                        // records the selected source and carries native claims forward.
                        // Locally modified outputs still take LocalModified below.
                        items.push(DiffEntry::Update {
                            target: target_item.clone(),
                        });
                    } else if disk_path.exists() {
                        items.push(DiffEntry::Unchanged {
                            target: target_item.clone(),
                            locked: locked_item.clone(),
                        });
                    } else {
                        items.push(DiffEntry::Add {
                            target: target_item.clone(),
                        });
                    }
                }
                (true, false) => {
                    items.push(DiffEntry::Update {
                        target: target_item.clone(),
                    });
                }
                (false, true) => {
                    let additions = unignored_additions_for(
                        target_item.dest_path.as_str(),
                        &disk_path,
                        target_item.id.kind,
                        &ignore_rules,
                        target_item.ignore_meta.as_ref(),
                    )?;
                    items.push(DiffEntry::LocalModified {
                        target: target_item.clone(),
                        additions,
                    });
                }
                (true, true) => {
                    items.push(DiffEntry::Conflict {
                        target: target_item.clone(),
                    });
                }
            }
        } else {
            items.push(DiffEntry::Add {
                target: target_item.clone(),
            });
        }
    }

    // A kept hook's directories stay as the lock has them, whatever the disk or the
    // (invalid) source holds.
    let mut kept = std::collections::HashSet::new();
    for dir in target.kept_dirs() {
        let dest = dir.canonical();
        if let Some(locked) = lock_index.find_output(CANONICAL_TARGET_ROOT, &dest) {
            items.push(DiffEntry::Unchanged {
                target: crate::sync::target::package_dir_target_item(
                    dir,
                    Path::new(""),
                    &locked.source,
                    &locked.source_checksum,
                ),
                locked,
            });
            kept.insert(dest);
        }
    }

    for (dest_path, locked_item) in lock.canonical_flat_items() {
        if !target.items.contains_key(&dest_path) && !kept.contains(&dest_path) {
            let disk_path = dest_path.resolve(root);
            items.push(DiffEntry::Orphan {
                edited: edited(
                    dest_path.as_str(),
                    &disk_path,
                    locked_item.kind,
                    &locked_item,
                    None,
                    &ignore_rules,
                    None,
                )?,
                locked: locked_item,
            });
        }
    }

    Ok(SyncDiff { items })
}

/// Whether the copy at `disk_path` differs from what the lock records Mars installing, and from
/// `planned` when given: the user's edit. A missing copy is not one.
fn edited(
    dest_path: &str,
    disk_path: &Path,
    kind: ItemKind,
    locked: &LockedItem,
    planned: Option<&ContentHash>,
    ignore_rules: &InstalledIgnoreRules,
    fallback_item: Option<&InstalledItemIgnore>,
) -> Result<bool, MarsError> {
    if !disk_path.exists() {
        return Ok(false);
    }
    let disk_hash = hash::compute_installed_hash(
        dest_path,
        disk_path,
        kind,
        ignore_rules,
        fallback_item,
        Some(&locked.installed_checksum),
    )?;
    Ok(disk_hash != locked.installed_checksum && Some(&disk_hash) != planned)
}

fn unignored_additions_for(
    dest_path: &str,
    disk_path: &Path,
    kind: ItemKind,
    ignore_rules: &InstalledIgnoreRules,
    fallback_item: Option<&InstalledItemIgnore>,
) -> Result<Vec<UnignoredAddition>, MarsError> {
    if kind == ItemKind::Agent || !disk_path.exists() {
        return Ok(Vec::new());
    }
    let dir = if kind == ItemKind::BootstrapDoc
        && disk_path
            .file_name()
            .is_some_and(|name| name == "BOOTSTRAP.md")
    {
        disk_path.parent().unwrap_or(disk_path)
    } else {
        disk_path
    };
    let Some(item_ignore) = ignore_rules.get(dest_path).or(fallback_item) else {
        return Ok(Vec::new());
    };
    let rules = item_ignore.compile_rules(dir);
    find_unignored_additions(dir, item_ignore, &rules)
}
