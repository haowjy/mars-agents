use crate::lock::{ItemId, LockedItem};
use crate::sync::diff::{DiffEntry, SyncDiff};
use crate::sync::target::TargetItem;
use crate::sync::types::SyncOptions;
use crate::types::{ContentHash, DestPath, SourceName};

#[derive(Debug, Clone)]
pub struct SyncPlan {
    pub actions: Vec<PlannedAction>,
}

/// A single planned action derived from a diff entry.
///
/// The plan accounts for `--force` (all conflicts become `Overwrite`)
/// and `--diff` (plan is computed but not executed).
#[derive(Debug, Clone)]
pub enum PlannedAction {
    /// Copy source content to destination.
    Install { target: TargetItem },
    /// Overwrite existing file with new source content. `edited` when it replaces the user's
    /// edit, which `apply_plan` saves first.
    Overwrite { target: TargetItem, edited: bool },
    /// Skip — no changes needed.
    Skip {
        item_id: ItemId,
        dest_path: DestPath,
        source_name: SourceName,
        installed_checksum: Option<ContentHash>,
        skip_targets: Vec<String>,
    },
    /// Remove an orphaned item. `edited` as for `Overwrite`.
    Remove { locked: LockedItem, edited: bool },
    /// Keep the local modification.
    KeepLocal {
        item_id: ItemId,
        dest_path: DestPath,
        source_name: SourceName,
        skip_targets: Vec<String>,
    },
}

impl PlannedAction {
    pub fn source_name(&self) -> &SourceName {
        match self {
            Self::Install { target } | Self::Overwrite { target, .. } => &target.source_name,
            Self::Skip { source_name, .. } | Self::KeepLocal { source_name, .. } => source_name,
            Self::Remove { locked, .. } => &locked.source,
        }
    }
}

pub fn create(diff: &SyncDiff, options: &SyncOptions) -> SyncPlan {
    let mut actions = Vec::new();

    for entry in &diff.items {
        match entry {
            DiffEntry::Add { target } => {
                actions.push(PlannedAction::Install {
                    target: target.clone(),
                });
            }

            DiffEntry::Update { target } => {
                actions.push(PlannedAction::Overwrite {
                    target: target.clone(),
                    edited: false,
                });
            }

            DiffEntry::Unchanged { target, locked } => {
                actions.push(PlannedAction::Skip {
                    item_id: target.id.clone(),
                    dest_path: target.dest_path.clone(),
                    source_name: target.source_name.clone(),
                    installed_checksum: Some(locked.installed_checksum.clone()),
                    skip_targets: target.skip_targets.clone(),
                });
            }

            DiffEntry::Conflict { target } => {
                actions.push(PlannedAction::Overwrite {
                    target: target.clone(),
                    edited: true,
                });
            }

            DiffEntry::Orphan { locked, edited } => {
                actions.push(PlannedAction::Remove {
                    locked: locked.clone(),
                    edited: *edited,
                });
            }

            DiffEntry::LocalModified { target } => {
                if options.force {
                    actions.push(PlannedAction::Overwrite {
                        target: target.clone(),
                        edited: true,
                    });
                } else {
                    actions.push(PlannedAction::KeepLocal {
                        item_id: target.id.clone(),
                        dest_path: target.dest_path.clone(),
                        source_name: target.source_name.clone(),
                        skip_targets: target.skip_targets.clone(),
                    });
                }
            }
        }
    }

    SyncPlan { actions }
}
