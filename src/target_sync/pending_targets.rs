//! `.mars/pending-targets.json`: what a target skill held before Mars changed it, kept until the
//! lock that records the change is published. A skill is written and removed file by file, and
//! the lock holds one checksum over its shipped files, so without this record a sync killed half
//! way through (or a target write that failed) looks like a user's edit, and the files the
//! previous version shipped are no longer known once `.mars` holds the new one.
//!
//! An entry is trusted only while the lock still holds the claim it was made under (`active`), so
//! an older Mars or `mars repair` that rewrites the lock retires it without knowing about it. Every
//! lock writer prunes it in `recovery::publish`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{LockError, MarsError};
use crate::layout::Layout;
use crate::lock::{InstalledRecords, OutputRecord};
use crate::types::ContentHash;

/// In the store, beside `pending-canonical.json`.
pub(crate) const FILE: &str = "pending-targets.json";

pub(crate) fn path(layout: &Layout) -> PathBuf {
    layout.store().join(FILE)
}

/// Version 1. No `deny_unknown_fields`: a later build may add a field a version-1 reader can
/// ignore; a change it cannot ignore takes a new version, which this build refuses.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PendingTargets {
    version: u32,
    /// Target root -> skill destination in it -> what Mars was doing there.
    #[serde(default)]
    targets: BTreeMap<String, BTreeMap<String, PendingTargetOp>>,
    #[serde(skip)]
    changed: bool,
    /// A dry run's record: it changes as a real run's does and is never written.
    #[serde(skip)]
    preview: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub(crate) enum PendingTargetOp {
    /// Recorded before a sync replaces or removes the skill's `.mars` copy: the files the target
    /// copy was installed with, which `.mars` stops knowing. None when `.mars` had already lost
    /// the skill. Authorizes nothing by itself.
    BeforeApply {
        lock_before: ContentHash,
        shipped: BTreeSet<String>,
    },
    /// Recorded right before Mars writes or removes the target copy's files: each shipped file's
    /// hash before (`None`: absent) and after (`None`: removed). A file at either is Mars's own
    /// half-finished work, not an edit.
    InFlight {
        /// The claim the lock held before; `None` when retrying a pending deletion.
        lock_before: Option<ContentHash>,
        files: BTreeMap<String, PendingFile>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PendingFile {
    pub before: Option<ContentHash>,
    pub after: Option<ContentHash>,
}

impl PendingTargetOp {
    /// The files the entry names as shipped.
    pub(crate) fn paths(&self) -> Box<dyn Iterator<Item = &String> + '_> {
        match self {
            Self::BeforeApply { shipped, .. } => Box::new(shipped.iter()),
            Self::InFlight { files, .. } => Box::new(files.keys()),
        }
    }

    /// Whether nothing recorded which files the target copy was installed with.
    pub(crate) fn shipped_unknown(&self) -> bool {
        matches!(self, Self::BeforeApply { shipped, .. } if shipped.is_empty())
    }

    pub(crate) fn in_flight(&self) -> Option<&BTreeMap<String, PendingFile>> {
        match self {
            Self::InFlight { files, .. } => Some(files),
            Self::BeforeApply { .. } => None,
        }
    }

    /// Whether the lock's `record` for the destination is still the claim this entry was made
    /// under. A published change (or a rebuilt lock) retires it.
    fn active_for(&self, record: Option<&OutputRecord>) -> bool {
        let recorded = record.and_then(OutputRecord::installed_checksum);
        let pending_deletion = record.is_some_and(|record| record.installed_checksum().is_none());
        match self {
            Self::BeforeApply { lock_before, .. } => recorded == Some(lock_before),
            Self::InFlight { lock_before, .. } => {
                pending_deletion || lock_before.as_ref().is_some_and(|cs| recorded == Some(cs))
            }
        }
    }
}

/// The lock's record for `dest` in `target`.
pub(crate) fn record<'a>(
    lock: &'a InstalledRecords,
    target: &str,
    dest: &str,
) -> Option<&'a OutputRecord> {
    lock.items.values().find_map(|item| {
        item.outputs.iter().find(|output| {
            output.target_root == target
                && crate::target::dest_paths_equivalent(output.dest_path.as_str(), dest)
        })
    })
}

impl Default for PendingTargets {
    fn default() -> Self {
        Self {
            version: 1,
            targets: BTreeMap::new(),
            changed: false,
            preview: false,
        }
    }
}

impl PendingTargets {
    /// The record at `layout`; none is an empty one. One Mars cannot trust (not a regular file,
    /// unreadable, another version, a path that leaves the skill) fails the command rather than
    /// letting a sync take a half-written skill for an edit, or an edit for its own.
    pub(crate) fn load(layout: &Layout) -> Result<Self, MarsError> {
        let path = path(layout);
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(MarsError::io("read metadata for", &path, error)),
            Ok(meta) if !meta.is_file() => return Err(invalid("it is not a regular file")),
            Ok(_) => {}
        }
        let bytes = std::fs::read(&path).map_err(|error| MarsError::io("read", &path, error))?;
        let pending: Self = serde_json::from_slice(&bytes)
            .map_err(|error| invalid(format!("it cannot be read: {error}")))?;
        if pending.version != 1 {
            return Err(invalid(format!(
                "version {} is not one this Mars reads; upgrade Mars",
                pending.version
            )));
        }
        // Target keys are configured target names (absolute and `./` spellings included) and
        // only ever compared with the lock's; destinations and files are joined onto paths.
        for dests in pending.targets.values() {
            for (dest, op) in dests {
                validate_rel(dest)?;
                for file in op.paths() {
                    validate_rel(file)?;
                }
            }
        }
        Ok(pending)
    }

    /// This record for a run that writes nothing when `dry_run`: [`Self::save`] then does nothing.
    pub(crate) fn for_run(mut self, dry_run: bool) -> Self {
        self.preview = dry_run;
        self
    }

    /// The entry for `dest` in `target` while `lock` still holds the claim it was made under.
    pub(crate) fn active(
        &self,
        lock: &InstalledRecords,
        target: &str,
        dest: &str,
    ) -> Option<&PendingTargetOp> {
        self.active_for(target, dest, record(lock, target, dest))
    }

    /// [`Self::active`] given the lock's record for the destination.
    pub(crate) fn active_for(
        &self,
        target: &str,
        dest: &str,
        record: Option<&OutputRecord>,
    ) -> Option<&PendingTargetOp> {
        self.targets
            .get(target)?
            .get(dest)
            .filter(|op| op.active_for(record))
    }

    pub(crate) fn set(&mut self, target: &str, dest: &str, op: PendingTargetOp) {
        let slot = self
            .targets
            .entry(target.to_string())
            .or_default()
            .entry(dest.to_string());
        match slot {
            std::collections::btree_map::Entry::Occupied(mut existing) => {
                if existing.get() != &op {
                    existing.insert(op);
                    self.changed = true;
                }
            }
            std::collections::btree_map::Entry::Vacant(vacant) => {
                vacant.insert(op);
                self.changed = true;
            }
        }
    }

    /// Write the record if anything was set since it was read, atomically; with no entries left,
    /// delete it.
    pub(crate) fn save(&mut self, layout: &Layout) -> Result<(), MarsError> {
        if !self.changed || self.preview {
            return Ok(());
        }
        self.targets.retain(|_, dests| !dests.is_empty());
        let path = path(layout);
        if self.targets.is_empty() {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(MarsError::io("remove", &path, error)),
            }
        } else {
            let bytes = serde_json::to_vec_pretty(self).map_err(invalid)?;
            crate::fs::atomic_write(&path, &bytes)?;
        }
        self.changed = false;
        Ok(())
    }
}

/// After `lock` is published: drop every entry it no longer backs, and those of the destinations
/// in `completed` (`(target, dest)`, the writes this run finished), whose published claim can
/// equal the one the entry was made under.
pub(crate) fn prune(
    layout: &Layout,
    lock: &InstalledRecords,
    completed: &[(String, String)],
) -> Result<(), MarsError> {
    let mut pending = PendingTargets::load(layout)?;
    let completed: BTreeSet<(&str, &str)> = completed
        .iter()
        .map(|(target, dest)| (target.as_str(), dest.as_str()))
        .collect();
    for (target, dests) in &mut pending.targets {
        let before = dests.len();
        dests.retain(|dest, op| {
            !completed.contains(&(target.as_str(), dest.as_str()))
                && op.active_for(record(lock, target, dest))
        });
        pending.changed |= dests.len() != before;
    }
    pending.save(layout)
}

fn invalid(message: impl std::fmt::Display) -> MarsError {
    LockError::PendingWrite {
        message: format!(
            "{}/{FILE}: {message}. It records a target write Mars did not finish; run the Mars that wrote it, or delete the file to drop the record (a half-written skill then reads as edited)",
            crate::lock::CANONICAL_TARGET_ROOT
        ),
    }
    .into()
}

/// A path inside a target or a skill: relative, no `.`/`..`, no drive or stream separator, no
/// Windows device name, split on either slash.
fn validate_rel(path: &str) -> Result<(), MarsError> {
    let bad = path.is_empty()
        || path.contains(':')
        || Path::new(path).has_root()
        || path
            .split(['/', '\\'])
            .any(|part| part.is_empty() || part == "." || part == ".." || is_device_name(part));
    if bad {
        return Err(invalid(format!("`{path}` is not a path inside a target")));
    }
    Ok(())
}

fn is_device_name(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or(part)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit() && n != "0")
        })
}
