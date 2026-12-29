use std::path::Path;

use crate::error::MarsError;
use crate::fs::ignore::{
    CompiledItemIgnore, InstalledIgnoreRules, InstalledItemIgnore, UnignoredAddition,
    find_changed_shipped_files, find_unignored_additions,
};
use crate::hash;
use crate::lock::{CANONICAL_TARGET_ROOT, InstalledRecords, LockIndex, LockedItem};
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
        changed_shipped: Vec<String>,
    },
}

pub(crate) fn compute(
    root: &Path,
    lock: &InstalledRecords,
    target: &TargetState,
    ignore_rules: &InstalledIgnoreRules,
) -> Result<SyncDiff, MarsError> {
    let mut items = Vec::new();
    let lock_index = LockIndex::new(lock);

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
            let incoming = target_item
                .ignore_meta
                .as_ref()
                .map(|meta| (meta, target_item.source_path.as_path()));
            let local_changed = edited(
                target_item.dest_path.as_str(),
                &disk_path,
                target_item.id.kind,
                &locked_item,
                Some(&effective_installed),
                ignore_rules,
                incoming,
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
                    let (additions, changed_shipped) =
                        local_changes_for(target_item, &disk_path, ignore_rules)?;
                    items.push(DiffEntry::LocalModified {
                        target: target_item.clone(),
                        additions,
                        changed_shipped,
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
                    None,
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
                    ignore_rules,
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
    incoming: Option<(&InstalledItemIgnore, &Path)>,
) -> Result<bool, MarsError> {
    if !disk_path.exists() {
        return Ok(false);
    }
    let disk_hash = hash::compute_installed_hash(
        dest_path,
        disk_path,
        kind,
        ignore_rules,
        incoming,
        Some(&locked.installed_checksum),
    )?;
    Ok(disk_hash != locked.installed_checksum && Some(&disk_hash) != planned)
}

fn local_changes_for(
    target_item: &TargetItem,
    disk_path: &Path,
    ignore_rules: &InstalledIgnoreRules,
) -> Result<(Vec<UnignoredAddition>, Vec<String>), MarsError> {
    let kind = target_item.id.kind;
    if kind == ItemKind::Agent || !disk_path.exists() {
        return Ok((Vec::new(), Vec::new()));
    }
    let dir = hash::normalize_item_dir(disk_path, kind);
    let recorded = ignore_rules.get(target_item.dest_path.as_str());
    let Some(compiled) = CompiledItemIgnore::for_live_check(
        recorded,
        target_item.ignore_meta.as_ref(),
        Some(target_item.source_path.as_path()),
        dir,
    ) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let additions = find_unignored_additions(dir, &compiled)?;
    let changed_shipped = if !additions.is_empty() && target_item.source_path.is_dir() {
        find_changed_shipped_files(
            dir,
            &target_item.source_path,
            (kind == ItemKind::Skill)
                .then_some(target_item.rewritten_content.as_deref())
                .flatten(),
            compiled.shipped(),
        )
    } else {
        Vec::new()
    };
    Ok((additions, changed_shipped))
}
