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
    diagnostic::{Diagnostic, DiagnosticLevel},
    error::{LockError, MarsError},
    hash,
    lock::{
        self, CANONICAL_TARGET_ROOT, InstalledRecords, LockFile, LockIndex, LockedItemV2,
        OutputRecord, OutputState, SharedLock,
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
            append_instructions: None,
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
    let path = layout.lock();
    match fs::read(&path) {
        Ok(bytes) => Ok(Some(hash::hash_bytes(&bytes).into())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(MarsError::io("read", &path, error)),
    }
}

fn read(layout: &Layout) -> Result<Option<WriteIntent>, MarsError> {
    let path = intent_path(layout);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(MarsError::io("inspect", &path, error)),
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
            return Err(invalid("write intent is not a regular file"));
        }
        Ok(_) => {}
    }
    let store = layout.store();
    let store_metadata = store
        .symlink_metadata()
        .map_err(|error| MarsError::io("inspect", store, error))?;
    if store_metadata.file_type().is_symlink() {
        return Err(invalid("canonical root is a symlink"));
    }
    let bytes = fs::read(&path).map_err(|error| MarsError::io("read", &path, error))?;
    let intent: WriteIntent = serde_json::from_slice(&bytes)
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
    // Reserve case and trailing-dot/space aliases on every platform. A checkout
    // must not gain a metadata collision when moved to a case-insensitive or
    // Win32 filesystem, even if that spelling is distinct on the current host.
    for reserved in [INTENT_FILE, crate::target_sync::pending_targets::FILE] {
        let journal = Path::new(reserved);
        let aliases_journal = output.components().next().is_some_and(|component| {
            component
                .as_os_str()
                .to_string_lossy()
                .trim_end_matches(['.', ' '])
                .eq_ignore_ascii_case(reserved)
        });
        if aliases_journal || journal.starts_with(output) {
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "canonical destination {dest} overlaps reserved recovery state {CANONICAL_TARGET_ROOT}/{reserved}; choose a different destination"
                ),
            });
        }
    }
    Ok(())
}

/// Check every action before config or output mutations, including dry runs. No name puts an item at
/// one of these paths, but a removal goes by the path an old or edited lock records.
pub(crate) fn validate_plan(plan: &SyncPlan) -> Result<(), MarsError> {
    for action in &plan.actions {
        let (dest, kind) = action.dest();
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
            Err(error) => return Err(MarsError::io("inspect", &current, error)),
        }
    }
    Ok(true)
}

/// The open step for commands that write the lock without a sync: the lock with any interrupted
/// write's ownership folded in, and what to do with `mars.lock`. They change what is installed here
/// and no version, so a `mars.lock` that holds only versions, or is about to, is left alone.
/// Publish the result with [`publish`].
pub(crate) fn load_lock(
    layout: &Layout,
    config: &crate::config::Config,
) -> Result<(LockFile, SharedLock), MarsError> {
    let mut read = lock::load_shared(layout, lock::OnCorrupt::Fail)?;
    let portable = super::shared::check(layout, config, &read, false)?;
    recover(layout, &mut read.lock.installed)?;
    let shared = if portable {
        SharedLock::Keep
    } else {
        SharedLock::Records(Box::new(read.shared))
    };
    Ok((read.lock, shared))
}

/// What [`publish`] did: the files it changed, and a diagnostic for each step that failed or left
/// something out. The journal and the target-write record are not listed: only an interrupted sync
/// leaves something in them, and what of that still counts shows as a write of its own.
pub(crate) struct Published {
    pub changed: Vec<PathBuf>,
    pub diagnostics: Vec<Diagnostic>,
}

/// The publish step for every writer of the lock, given what becomes of `mars.lock` and the targets
/// `mars.toml` names (they decide which records are this machine's own). The project's lines in the work tree's exclude block
/// come first (`sync::exclude`): the lock being replaced is what says a dropped path's line was the
/// project's, so a run killed between the two must leave that lock for the next. Then the lock, then
/// the journal goes, then the target-write record drops what the lock no longer backs and the target
/// copies in `completed` (`(target, dest)`, the writes this run finished;
/// `target_sync::pending_targets::prune`). Only a lock that can't be written stops the rest: each
/// other step that failed is an `Error` in what this returns, and the next publish tries it again. A
/// `dry_run` writes nothing and names the same files.
pub(crate) fn publish(
    layout: &Layout,
    lock: &LockFile,
    shared: &SharedLock,
    project_targets: &std::collections::BTreeSet<String>,
    completed: &[(String, String)],
    dry_run: bool,
) -> Result<Published, MarsError> {
    let mut changed = Vec::new();
    let mut diagnostics = Vec::new();
    let failed =
        |message: String| Diagnostic::new(DiagnosticLevel::Error, "recovery-publish", message);
    // A lock that can't be read records nothing: `repair` replaces it.
    let mut recorded = super::machine_local::recorded(layout, &lock.installed);
    if let Ok(previous) = lock::load(layout) {
        recorded.extend(super::machine_local::recorded(layout, &previous.installed));
    }
    match super::exclude::settle(
        layout,
        super::machine_local::settled(layout, &lock.installed, project_targets),
        &recorded,
        dry_run,
    ) {
        Ok(settled) => {
            changed.extend(settled.changed);
            if let [first, ..] = settled.unlisted.as_slice() {
                diagnostics.push(Diagnostic::warning(
                    "exclude-unlisted",
                    format!(
                        "git's info/exclude cannot list {} machine-local item(s), such as {first:?}, so `git status` shows them: a path there cannot have a line break and must be UTF-8. Rename the folder to hide them",
                        settled.unlisted.len()
                    ),
                ));
            }
        }
        Err(error) => diagnostics.push(failed(format!(
            "could not list machine-local items in git's info/exclude, so `git status` may show them: {error}"
        ))),
    }
    changed.extend(lock::changed_files(layout, lock, shared)?);
    if !dry_run {
        lock::write(layout, lock, shared)?;
    }
    match crate::compiler::write_native_agent_manifest_from_lock(layout, &lock.installed, dry_run) {
        Ok(true) => changed.push(layout.store().join(crate::compiler::NATIVE_AGENT_MANIFEST)),
        Ok(false) => {}
        Err(error) => diagnostics.push(failed(error.to_string())),
    }
    if !dry_run {
        complete(layout)?;
        if let Err(error) =
            crate::target_sync::pending_targets::prune(layout, &lock.installed, completed)
        {
            diagnostics.push(failed(format!(
                "could not clear the record of finished target writes: {error}"
            )));
        }
    }
    Ok(Published {
        changed,
        diagnostics,
    })
}

/// Recover only outputs whose bytes match their pre-write intent. The intent's `lock_checksum`
/// is not compared: matching bytes are exactly what Mars recorded writing, so a changed or
/// corrupt `mars.lock` doesn't change who wrote them. The caller keeps all changes in memory
/// until preflight.
pub(super) fn recover(
    layout: &Layout,
    old_lock: &mut InstalledRecords,
) -> Result<usize, MarsError> {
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
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| MarsError::io("inspect", &path, error))?;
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

/// Publish intent before apply, retaining the verified current version of any
/// previously recovered write. The lock stays untouched until finalization.
pub(super) fn prepare(
    layout: &Layout,
    plan: &SyncPlan,
    graph: &ResolvedGraph,
    old_lock: &InstalledRecords,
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
        let (PlannedAction::Install { target } | PlannedAction::Overwrite { target, .. }) = action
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
    if !outputs.is_empty() {
        let intent = WriteIntent {
            version: 1,
            lock_checksum: checksum,
            outputs,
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
    let path = intent_path(layout);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(MarsError::io("remove", &path, error)),
    }
}
