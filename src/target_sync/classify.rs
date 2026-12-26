//! The one rule for what a sync does with a copy it installs in a linked target: a skill, a
//! plain-copied agent, a hook or MCP server directory, and a native agent file all go through
//! [`TargetDest::action`], as do `--diff` and `doctor`. An edit is kept until the package changes
//! the item, saved and replaced (with `conflict-overwrite`) when it does, and a copy that is still what Mars
//! last wrote is rewritten without a word.

use std::collections::HashSet;
use std::path::Path;

use mars_schema::item::ItemKind;

use crate::error::MarsError;
use crate::lock::{CANONICAL_TARGET_ROOT, LockFile, LockIndex};
use crate::sync::plan::{PlannedAction, SyncPlan};
use crate::types::{ContentHash, DestPath};

/// What sits at a target destination, measured against the copy Mars would write now and the
/// claim the lock holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetDest {
    Absent,
    /// No installed claim (none at all, or a pending deletion). `matches` when nothing there
    /// differs from what Mars would write, as a write killed before its lock write leaves it.
    Unclaimed {
        matches: bool,
    },
    /// Already what Mars writes now.
    Current,
    /// What Mars last wrote: an older version, an older rendering, or a write it was in the
    /// middle of.
    Stale,
    /// Differs from what Mars last wrote: the user edited it (or deleted part of it).
    Edited,
}

/// What a sync does with a target destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetAction {
    /// Already current: record it, write nothing.
    Record,
    /// Write it; nothing of the user's is replaced.
    Write,
    /// No claim: `surface_ownership::resolve_copy` decides whether to adopt it.
    Adopt { matches: bool },
    /// Replace an edit: the package changed the item, or `--force` asked. The one place that
    /// knows a user's edit is about to be lost: the sync saves it first (`conflict_saves`,
    /// `conflict-overwrite`).
    ReplaceEdit,
    /// An edited copy whose package did not change it stays as it is (`target-divergent`).
    KeepEdit,
}

/// The `.mars` paths of the items their package changed: `plan` installs other bytes there than
/// `old_lock` records. Writing the recorded bytes again is not a change, whatever the reason: a
/// clone has no `.mars`, and an item can pass to another source with the same content.
pub(crate) fn package_changes(
    plan: &SyncPlan,
    old_lock: &LockFile,
) -> Result<HashSet<DestPath>, MarsError> {
    let recorded = LockIndex::new(old_lock);
    let mut changed = HashSet::new();
    for action in &plan.actions {
        if let PlannedAction::Install { target } | PlannedAction::Overwrite { target, .. } = action
        {
            let incoming = target.expected_installed_hash()?;
            if recorded
                .find_output(CANONICAL_TARGET_ROOT, &target.dest_path)
                .is_none_or(|locked| locked.installed_checksum != incoming)
            {
                changed.insert(target.dest_path.clone());
            }
        }
    }
    Ok(changed)
}

impl TargetDest {
    pub(crate) fn action(self, package_changed: bool, force: bool) -> TargetAction {
        match self {
            Self::Current => TargetAction::Record,
            Self::Absent | Self::Stale => TargetAction::Write,
            Self::Unclaimed { matches } => TargetAction::Adopt { matches },
            Self::Edited if force || package_changed => TargetAction::ReplaceEdit,
            Self::Edited => TargetAction::KeepEdit,
        }
    }

    /// The state of a destination Mars writes whole (one file, or a directory it replaces as a
    /// unit), from the hash of what is there (`None` when something is there that is not the
    /// kind Mars writes, or cannot be read).
    pub(crate) fn of_whole(
        exists: bool,
        actual: Option<&ContentHash>,
        desired: &ContentHash,
        recorded: Option<&ContentHash>,
    ) -> Self {
        if !exists {
            return Self::Absent;
        }
        let matches = actual == Some(desired);
        match recorded {
            None => Self::Unclaimed { matches },
            Some(_) if matches => Self::Current,
            Some(recorded) if actual == Some(recorded) => Self::Stale,
            Some(_) => Self::Edited,
        }
    }
}

/// [`TargetDest::of_whole`] for a plain-copied agent file or a hook or MCP server directory at
/// `dest`: a symlink, or an entry of the other kind, is never Mars's copy.
pub(crate) fn classify_copy(
    dest: &Path,
    kind: ItemKind,
    desired: &ContentHash,
    recorded: Option<&ContentHash>,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> TargetDest {
    let exists = crate::surface_ownership::target_dest_exists(dest);
    let actual = exists
        .then(|| whole_hash(dest, kind, item_ignore, recorded))
        .flatten();
    TargetDest::of_whole(exists, actual.as_ref(), desired, recorded)
}

fn whole_hash(
    dest: &Path,
    kind: ItemKind,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
    recorded: Option<&ContentHash>,
) -> Option<ContentHash> {
    let metadata = dest.symlink_metadata().ok()?;
    let right_kind = match kind {
        ItemKind::Agent => metadata.is_file(),
        _ => metadata.is_dir(),
    };
    if !right_kind {
        return None;
    }
    if kind == ItemKind::Agent {
        return crate::hash::compute_hash(dest, kind)
            .ok()
            .map(ContentHash::from);
    }
    let dir = crate::hash::normalize_item_dir(dest, kind);
    crate::hash::compute_installed_dir_hash(dir, item_ignore, recorded).ok()
}
