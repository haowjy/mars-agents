//! Write-ahead intent for new canonical outputs. A failed apply must not leave
//! completed writes indistinguishable from arbitrary unowned user content.
//!
//! Read under the sync flock and recover into memory. Retain evidence for
//! completed writes when extending intent on a retry; publish installed ownership
//! only at finalization, including when repair is preserving a corrupt lock.

use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use crate::layout::Layout;

use serde::{Deserialize, Serialize};

use super::plan::{PlannedAction, SyncPlan};
use mars_schema::item::ItemKind;

use crate::{
    error::{LockError, MarsError},
    hash,
    lock::{
        self, CANONICAL_TARGET_ROOT, LockFile, LockIndex, LockedItemV2, OutputRecord, OutputState,
    },
    resolve::ResolvedGraph,
    types::{ContentHash, DestPath, SourceName},
};

/// In the store.
const INTENT_FILE: &str = "pending-canonical.json";

/// Where a sync keeps its write intent. While this file exists, a sync died between
/// journaling and publishing `mars.lock`, so destinations it may have written are not
/// recorded anywhere else yet.
pub(crate) fn intent_path(layout: &Layout) -> PathBuf {
    layout.store().join(INTENT_FILE)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteIntent {
    version: u32,
    /// The lock this plan was written under. Recovery no longer compares it; it is still
    /// written because older builds require it and refuse when it differs.
    lock_checksum: Option<ContentHash>,
    // A retry may overwrite a recovered output. Keep both the verified current
    // version and the planned version until finalization, covering death on either
    // side of that write without prematurely replacing mars.lock.
    outputs: BTreeMap<DestPath, Vec<PendingWrite>>,
    /// The files each skill's `.mars` copy held before this transaction replaced or removed it:
    /// what its target copies were installed from, so a target sync can remove the files a new
    /// version drops even after a crash left `.mars` already replaced. Omitted when empty, so a
    /// journal without skills stays readable by a Mars that predates the field.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    shipped_before: BTreeMap<DestPath, Vec<String>>,
}

/// One expected canonical write, not an installed ownership claim. Keep the
/// existing journal encoding, but reject multi-output/deletion records at the
/// decoding boundary instead of carrying their invalid states through recovery.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "LockedItemV2", into = "LockedItemV2")]
struct PendingWrite {
    source: SourceName,
    kind: ItemKind,
    version: Option<String>,
    source_checksum: ContentHash,
    dest_path: DestPath,
    expected_checksum: ContentHash,
}

impl TryFrom<LockedItemV2> for PendingWrite {
    type Error = &'static str;

    fn try_from(item: LockedItemV2) -> Result<Self, Self::Error> {
        let [output]: [OutputRecord; 1] = item
            .outputs
            .try_into()
            .map_err(|_| "expected exactly one canonical output per intent item")?;
        let OutputState::Installed { installed_checksum } = output.state else {
            return Err("expected checksum-bearing write intent");
        };
        if output.target_root != CANONICAL_TARGET_ROOT {
            return Err("expected canonical write intent");
        }
        Ok(Self {
            source: item.source,
            kind: item.kind,
            version: item.version,
            source_checksum: item.source_checksum,
            dest_path: output.dest_path,
            expected_checksum: installed_checksum,
        })
    }
}

impl From<PendingWrite> for LockedItemV2 {
    fn from(write: PendingWrite) -> Self {
        Self {
            source: write.source,
            kind: write.kind,
            version: write.version,
            source_checksum: write.source_checksum,
            source_path: None,
            outputs: vec![OutputRecord::installed(
                CANONICAL_TARGET_ROOT.to_string(),
                write.dest_path,
                write.expected_checksum,
            )],
        }
    }
}

fn invalid(message: impl std::fmt::Display) -> MarsError {
    LockError::PendingWrite {
        message: format!("{CANONICAL_TARGET_ROOT}/{INTENT_FILE}: {message}; preserve recovery evidence and relocate any conflicting output before retrying"),
    }.into()
}

fn lock_checksum(layout: &Layout) -> Result<Option<ContentHash>, MarsError> {
    match fs::read(layout.lock()) {
        Ok(bytes) => Ok(Some(hash::hash_bytes(&bytes).into())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn read(layout: &Layout) -> Result<Option<WriteIntent>, MarsError> {
    let path = intent_path(layout);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
            return Err(invalid("write intent is not a regular file"));
        }
        Ok(_) => {}
    }
    if layout.store().symlink_metadata()?.file_type().is_symlink() {
        return Err(invalid("canonical root is a symlink"));
    }
    let intent: WriteIntent = serde_json::from_slice(&fs::read(path)?)
        .map_err(|error| invalid(format!("cannot read write intent: {error}")))?;
    validate(&intent)?;
    Ok(Some(intent))
}

fn logical_key(item: &PendingWrite) -> Result<String, MarsError> {
    let dest = &item.dest_path;
    match crate::sync::package_dir::PackageDir::parse_canonical(item.kind, dest) {
        Some(dir) => Ok(format!("{}/{}", item.kind, dir.lock_name())),
        None if crate::sync::package_dir::installs_per_target(item.kind) => Err(invalid(
            "invalid target-scoped package directory destination",
        )),
        None => Ok(format!("{}/{}", item.kind, dest.item_name(item.kind))),
    }
}

/// The journal is indexed by physical output, not logical item. One unfinished
/// item move can leave several paths, each with current/planned byte versions.
fn validate(intent: &WriteIntent) -> Result<(), MarsError> {
    if intent.version != 1 {
        return Err(invalid(format!(
            "unsupported intent version {}",
            intent.version
        )));
    }
    for (dest, versions) in &intent.outputs {
        if versions.is_empty() || versions.len() > 2 {
            return Err(invalid("expected current and/or planned output version"));
        }
        for item in versions {
            if &item.dest_path != dest
                || (item.kind == ItemKind::BootstrapDoc
                    && !dest.as_str().ends_with("/BOOTSTRAP.md"))
                || item.kind != versions[0].kind
            {
                return Err(invalid("invalid canonical write intent"));
            }
            logical_key(item)?;
            validate_destination(dest, item.kind)?;
        }
    }
    Ok(())
}

fn validate_destination(dest: &DestPath, kind: ItemKind) -> Result<(), MarsError> {
    let path = Path::new(dest.as_str());
    let output = if kind == ItemKind::BootstrapDoc {
        path.parent().unwrap_or(Path::new(""))
    } else {
        path
    };
    let journal = Path::new(INTENT_FILE);
    // Reserve case and trailing-dot/space aliases on every platform. A checkout
    // must not gain a metadata collision when moved to a case-insensitive or
    // Win32 filesystem, even if that spelling is distinct on the current host.
    let aliases_journal = output.components().next().is_some_and(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(&journal.to_string_lossy())
    });
    if aliases_journal || journal.starts_with(output) {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "canonical destination {dest} overlaps reserved recovery state {CANONICAL_TARGET_ROOT}/{INTENT_FILE}; choose a different destination"
            ),
        });
    }
    Ok(())
}

/// Check every action before config or output mutations, including dry runs.
pub(super) fn validate_plan(plan: &SyncPlan) -> Result<(), MarsError> {
    for action in &plan.actions {
        let (dest, kind) = match action {
            PlannedAction::Install { target } | PlannedAction::Overwrite { target } => {
                (&target.dest_path, target.id.kind)
            }
            PlannedAction::Remove { locked } => (&locked.dest_path, locked.kind),
            PlannedAction::Skip {
                item_id, dest_path, ..
            }
            | PlannedAction::KeepLocal {
                item_id, dest_path, ..
            } => (dest_path, item_id.kind),
        };
        validate_destination(dest, kind)?;
    }
    Ok(())
}

fn output_path(layout: &Layout, item: &PendingWrite) -> PathBuf {
    let path = item
        .dest_path
        .resolve(&layout.target(CANONICAL_TARGET_ROOT));
    if item.kind == ItemKind::BootstrapDoc {
        path.parent()
            .expect("bootstrap path has a directory")
            .to_path_buf()
    } else {
        path
    }
}

/// Inspect the entire output path, the store included, without following ancestor symlinks.
/// Missing parents (including a non-directory obstruction) mean no output was installed.
fn output_exists(layout: &Layout, path: &Path) -> Result<bool, MarsError> {
    let store = layout.store();
    let below = path
        .strip_prefix(store)
        .expect("canonical output is under the store");
    let mut current = PathBuf::new();
    for step in std::iter::once(store.as_os_str()).chain(below.iter()) {
        current.push(step);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(invalid(format!(
                    "refusing symlink at {}",
                    current.display()
                )));
            }
            Ok(meta) if current != path && !meta.is_dir() => return Ok(false),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

/// The open step for commands that write `mars.lock` without a sync: the lock with
/// any interrupted write's ownership folded in. Publish the result with [`publish`].
pub(crate) fn load_lock(layout: &Layout) -> Result<LockFile, MarsError> {
    let mut lock = lock::load(layout)?;
    recover(layout, &mut lock)?;
    Ok(lock)
}

/// The publish step for every writer of `mars.lock`, given the targets `mars.toml` names (they
/// decide which lock file a record goes to): ownership first, then the journal goes, then the
/// work tree's exclude block is set to the machine-local paths the lock records
/// (`sync::exclude`). Returns the warnings of the best-effort steps: the native-agent manifest
/// and the exclude block.
pub(crate) fn publish(
    layout: &Layout,
    lock: &LockFile,
    project_targets: &std::collections::BTreeSet<String>,
) -> Result<Vec<String>, MarsError> {
    let mut warnings: Vec<String> =
        crate::compiler::persist_lock_then_native_agent_manifest(layout, lock, project_targets)?
            .into_iter()
            .collect();
    complete(layout)?;
    match super::exclude::settle(
        layout,
        super::machine_local::settled(layout, lock, project_targets),
    ) {
        Ok(hidden) => warnings.extend(hidden),
        Err(error) => warnings.push(format!(
            "could not list machine-local items in git's info/exclude, so `git status` may show them: {error}"
        )),
    }
    Ok(warnings)
}

/// Recover only outputs whose bytes match their pre-write intent. The intent's `lock_checksum`
/// is not compared: matching bytes are exactly what Mars recorded writing, so a changed or
/// corrupt `mars.lock` doesn't change who wrote them. The caller keeps all changes in memory
/// until preflight.
pub(super) fn recover(layout: &Layout, old_lock: &mut LockFile) -> Result<usize, MarsError> {
    let Some(intent) = read(layout)? else {
        return Ok(0);
    };
    let index = LockIndex::new(old_lock);
    let mut recovered = Vec::new();
    for versions in intent.outputs.into_values() {
        let item = &versions[0];
        // Handles interruption after final lock publication but before intent
        // cleanup. Already-published ownership takes precedence over old intent.
        if index.contains_installed_output(CANONICAL_TARGET_ROOT, &item.dest_path) {
            continue;
        }
        let path = output_path(layout, item);
        if !output_exists(layout, &path)? {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)?;
        let expects_file = item.kind == ItemKind::Agent;
        let checksum = lock::regular_output_checksum(&path);
        let matching = versions
            .iter()
            .rev()
            .find(|candidate| Some(candidate.expected_checksum.as_ref()) == checksum.as_deref());
        if (expects_file && !metadata.is_file())
            || (!expects_file && !metadata.is_dir())
            || matching.is_none()
        {
            return Err(invalid(format!(
                "pending output {} does not match its recorded bytes or contains non-regular entries",
                path.display()
            )));
        }
        let item = matching
            .expect("matching regular output checked above")
            .clone();
        recovered.push((logical_key(&item)?, item));
    }
    let count = recovered.len();
    for (key, write) in recovered {
        let dest = write.dest_path.clone();
        let mut item = LockedItemV2::from(write);
        if let Some(previous) = old_lock.items.get(&key) {
            // Merge each recovered path, not just the final record for this item.
            // Old canonical claims survive until removal is positively confirmed.
            item.outputs.extend(
                previous
                    .outputs
                    .iter()
                    .filter(|output| {
                        output.target_root != CANONICAL_TARGET_ROOT || output.dest_path != dest
                    })
                    .cloned(),
            );
        }
        old_lock.items.insert(key, item);
    }
    Ok(count)
}

/// The files each skill `plan` replaces or removes held in `.mars` before this transaction
/// touched it, by canonical destination. A list an unfinished earlier transaction recorded is
/// kept, whatever `mars.lock` now says, as [`recover`] keeps its outputs: `.mars` may already
/// hold the new version, but the targets still hold the files the list names. Read-only, so a
/// dry run asks too.
pub(crate) fn shipped_before(
    layout: &Layout,
    plan: &SyncPlan,
) -> Result<BTreeMap<DestPath, Vec<String>>, MarsError> {
    let mut lists = read(layout)?
        .map(|intent| intent.shipped_before)
        .unwrap_or_default();
    for action in &plan.actions {
        let dest = match action {
            PlannedAction::Overwrite { target } if target.id.kind == ItemKind::Skill => {
                &target.dest_path
            }
            PlannedAction::Remove { locked } if locked.kind == ItemKind::Skill => &locked.dest_path,
            _ => continue,
        };
        if lists.contains_key(dest) {
            continue;
        }
        let files = skill_files(&dest.resolve(layout.store()));
        if !files.is_empty() {
            lists.insert(dest.clone(), files);
        }
    }
    Ok(lists)
}

/// The files of the skill copy at `dir`. A copy Mars cannot read lists nothing, so a target
/// keeps every file it holds beside the new version rather than guess which were shipped.
fn skill_files(dir: &Path) -> Vec<String> {
    match crate::platform::fs::directory_tree_snapshot_filtered(dir, &[]) {
        Ok(crate::platform::fs::DirectoryTreeSnapshotResult::Snapshot(snapshot)) => {
            snapshot.file_hash_states().into_keys().collect()
        }
        _ => Vec::new(),
    }
}

/// Publish intent before apply, retaining the verified current version of any
/// previously recovered write and the skill file lists of [`shipped_before`]. The lock stays
/// untouched until finalization.
pub(super) fn prepare(
    layout: &Layout,
    plan: &SyncPlan,
    graph: &ResolvedGraph,
    old_lock: &LockFile,
    shipped_before: &BTreeMap<DestPath, Vec<String>>,
) -> Result<(), MarsError> {
    let previous = read(layout)?;
    let checksum = lock_checksum(layout)?;
    let index = LockIndex::new(old_lock);
    let mut outputs = BTreeMap::new();
    // Keeps only outputs `old_lock` claims at a recorded checksum. `old_lock` includes what
    // `recover` folded in, so filtering on the journal's `lock_checksum` would drop outputs
    // recovered under a changed lock, and a run that dies after this would leave them unowned.
    if let Some(previous) = previous {
        for (dest, versions) in previous.outputs {
            if output_exists(layout, &output_path(layout, &versions[0]))? {
                // Keep the exact provenance of this verified physical output,
                // not another path's provenance from the merged logical item.
                if let Some(installed) = index.find_output(CANONICAL_TARGET_ROOT, &dest)
                    && let Some(item) = versions
                        .into_iter()
                        .rev()
                        .find(|item| item.expected_checksum == installed.installed_checksum)
                {
                    outputs.insert(dest, vec![item]);
                }
            }
        }
    }
    for action in &plan.actions {
        let (PlannedAction::Install { target } | PlannedAction::Overwrite { target }) = action
        else {
            continue;
        };
        let dest = &target.dest_path;
        if index.contains_installed_output(CANONICAL_TARGET_ROOT, &target.dest_path)
            && !outputs.contains_key(dest)
        {
            continue;
        }
        let expected = target.expected_installed_hash()?;
        let item = PendingWrite {
            source: target.source_name.clone(),
            kind: target.id.kind,
            version: graph
                .nodes
                .get(&target.source_name)
                .and_then(|node| node.resolved_ref.version_tag.clone()),
            source_checksum: target.source_hash.clone(),
            dest_path: target.dest_path.clone(),
            expected_checksum: expected,
        };
        let path = output_path(layout, &item);
        if path.symlink_metadata().is_ok() && !outputs.contains_key(dest) {
            // Do not turn a force-adopted dependency collision into crash-recovery
            // evidence. Its preexisting bytes were not written by this transaction.
            continue;
        }
        output_exists(layout, &path)?; // Reject ancestor symlinks before recording intent.
        let versions = outputs.entry(dest.clone()).or_default();
        if !versions.contains(&item) {
            versions.push(item);
        }
    }
    if !outputs.is_empty() || !shipped_before.is_empty() {
        let intent = WriteIntent {
            version: 1,
            lock_checksum: checksum,
            outputs,
            shipped_before: shipped_before.clone(),
        };
        validate(&intent)?;
        let bytes = serde_json::to_vec_pretty(&intent).map_err(invalid)?;
        crate::fs::atomic_write_if_changed(&intent_path(layout), &bytes)?;
    } else {
        complete(layout)?;
    }
    Ok(())
}

/// Discard after lock publication, or when no uncommitted outputs remain.
/// A crash after publication is harmless: the installed lock claims take precedence.
fn complete(layout: &Layout) -> Result<(), MarsError> {
    match fs::remove_file(intent_path(layout)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
