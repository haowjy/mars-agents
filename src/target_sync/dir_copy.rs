//! A skill, hook or MCP server directory in a linked target is the files its package ships, and only
//! those: a file the user adds inside the directory is theirs, so a sync writes and removes shipped
//! files around it, and the lock's checksum for the copy covers the shipped files alone. An older
//! Mars hashes the whole directory, so it reads a copy with an added file as diverged and replaces
//! the directory on its next update or repair, deleting the added file (`.context/CONTEXT.md`).
//!
//! The copy is written file by file. Which files Mars shipped, and which half-finished state is
//! its own, comes from `.mars/pending-targets.json` ([`super::pending_targets`]) while a change is
//! unpublished, and from the `.mars` copy otherwise. A copy a pull replaced has files neither
//! names: then the files on disk that reproduce the lock's checksum are the ones it covers.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mars_schema::item::ItemKind;

use crate::compiler::variants::SkillProjection;
use crate::error::MarsError;
use crate::types::ContentHash;

use super::classify::TargetDest;
use super::pending_targets::{PendingFile, PendingTargetOp};

pub(crate) fn skill_variant_key(target_name: &str) -> Option<&'static str> {
    crate::target::spec(target_name).and_then(|spec| spec.skill_variant_key())
}

/// Whether the lock's record of `kind` at `dest_rel` in a target names a directory this module
/// writes, and not a single file.
pub(crate) fn is_dir_copy(kind: ItemKind, dest_rel: &str) -> bool {
    match kind {
        ItemKind::Skill | ItemKind::McpServer => true,
        ItemKind::Hook => !crate::lock::is_generated_hook_file(kind, dest_rel),
        ItemKind::Agent | ItemKind::BootstrapDoc => false,
    }
}

/// The copy of the `.mars` directory at `source` that `target_name` gets; `kept_loadable` is
/// [`KeptLoadable`](crate::compiler::skills::kept_loadable::KeptLoadable)'s answer for a skill
/// there.
pub(crate) fn prepare(
    source: &Path,
    kind: ItemKind,
    target_name: &str,
    kept_loadable: bool,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> Result<SkillProjection, MarsError> {
    match skill_variant_key(target_name).filter(|_| kind == ItemKind::Skill) {
        Some(key) => crate::compiler::variants::prepare_native_skill_projection(
            source,
            key,
            kept_loadable,
            item_ignore,
        ),
        None => SkillProjection::plain_with_ignores(source, item_ignore),
    }
}

/// The copy `target_name` gets of the directory at `source`, with no file Mars generates beside
/// `SKILL.md`: what a caller with no sync plan starts from to find the files an installed copy
/// was shipped with. Whether the copy was hidden from the model depends on the Agents installed
/// at the time, so nothing here guesses it: [`shipped`] adds a generated file only when the
/// lock's checksum proves it, and one the user put at that path stays theirs. `SKILL.md` may be
/// rendered as the other answer would, so a copy that differs only there reads as `Stale`. `None` when
/// `source` is not a directory or cannot be read.
pub(crate) fn installed_basis(
    source: &Path,
    kind: ItemKind,
    target_name: &str,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> Option<SkillProjection> {
    is_real_dir(source)
        .then(|| prepare(source, kind, target_name, true, item_ignore).ok())
        .flatten()
}

/// The previous copy's files, not the incoming copy's (which may add new files).
/// A generated file absent from the package counts only if the lock proves it, and so do files
/// `copy` knows nothing of: a pull brings the target copy and its record without `.mars`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shipped(
    dest: &Path,
    kind: ItemKind,
    target_name: &str,
    copy: &SkillProjection,
    store_copy: Option<&Path>,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
    recorded: Option<&ContentHash>,
    entry: Option<&PendingTargetOp>,
) -> BTreeSet<String> {
    if let Some(entry) = entry {
        return entry.paths().cloned().collect();
    }
    let mut paths: BTreeSet<String> = copy.files().into_iter().map(|(path, _)| path).collect();
    let Some(recorded) = recorded else {
        return paths;
    };
    let siblings = crate::harness::registry::harness_for_target(target_name)
        .filter(|_| kind == ItemKind::Skill)
        .map(crate::compiler::skills::lower::generated_siblings)
        .unwrap_or_default();
    for path in &siblings {
        if !store_copy.is_some_and(|source| matches!(found(source, path), Found::File(_))) {
            paths.remove(*path);
        }
    }
    if shipped_hash(dest, &paths).as_ref() == Some(recorded) {
        return paths;
    }
    let canonical: Vec<String> = store_copy
        .and_then(|store_copy| SkillProjection::plain_with_ignores(store_copy, item_ignore).ok())
        .map(|plain| plain.files().into_iter().map(|(path, _)| path).collect())
        .unwrap_or_default();
    let candidates = siblings
        .into_iter()
        .map(|path| vec![path.to_owned()])
        .chain([canonical]);
    for extra in candidates {
        let mut candidate = paths.clone();
        candidate.extend(extra);
        if candidate != paths && shipped_hash(dest, &candidate).as_ref() == Some(recorded) {
            return candidate;
        }
    }
    files_covered(dest, recorded).unwrap_or(paths)
}

/// The files at `dest` that `recorded` covers, when it can be shown from them alone: all of them,
/// or all but what the directory's own `.gitignore` files ignore. `None` when neither reproduces
/// it. A checksum says nothing about a file outside this set, so nothing may delete one by it.
pub(crate) fn files_covered(dest: &Path, recorded: &ContentHash) -> Option<BTreeSet<String>> {
    if !is_real_dir(dest) {
        return None;
    }
    let ignore = crate::fs::ignore::CompiledItemIgnore::for_disk_fallback(dest);
    [Some(&ignore).filter(|ignore| !ignore.is_empty()), None]
        .into_iter()
        .find_map(|ignore| {
            let files = crate::hash::dir_file_hashes(dest, ignore).ok()?;
            let paths = files.iter().map(|(path, _)| path.clone()).collect();
            (crate::hash::hash_file_manifest(files) == recorded.as_ref()).then_some(paths)
        })
}

/// Check incoming paths against the previous claim before including them in the write. The error
/// is the first path a file Mars never claimed is in the way of.
pub(crate) fn classify_write(
    dest: &Path,
    copy: &SkillProjection,
    shipped: &mut BTreeSet<String>,
    recorded: Option<&ContentHash>,
    entry: Option<&PendingTargetOp>,
    force: bool,
) -> Result<TargetDest, String> {
    let desired: BTreeMap<String, ContentHash> = copy
        .files()
        .into_iter()
        .map(|(path, hash)| (path, ContentHash::from(hash)))
        .collect();
    // A file that already holds what Mars would write is no loss to claim.
    let collision = is_real_dir(dest)
        .then(|| {
            desired.iter().find_map(|(path, hash)| {
                let free = shipped.contains(path)
                    || match found(dest, path) {
                        Found::Absent => true,
                        Found::File(actual) => actual == *hash,
                        Found::Other => false,
                    };
                (!free).then_some(path)
            })
        })
        .flatten();
    if let Some(path) = collision
        && !force
    {
        return Err(path.clone());
    }
    let state = if collision.is_some() {
        // Like an edit, an unclaimed file replaced under --force must be saved first.
        TargetDest::Edited
    } else {
        // Against the previous files alone: the lock's checksum covers no incoming one.
        classify(dest, copy, shipped, recorded, entry)
    };
    shipped.extend(desired.into_keys());
    Ok(state)
}

/// What is at `dest`, against `copy` (what Mars writes now), the `shipped` files, the lock's
/// claim and the active pending entry.
pub(crate) fn classify(
    dest: &Path,
    copy: &SkillProjection,
    shipped: &BTreeSet<String>,
    recorded: Option<&ContentHash>,
    entry: Option<&PendingTargetOp>,
) -> TargetDest {
    if !crate::surface_ownership::target_dest_exists(dest) {
        return TargetDest::Absent;
    }
    let desired: BTreeMap<String, ContentHash> = copy
        .files()
        .into_iter()
        .map(|(path, hash)| (path, ContentHash::from(hash)))
        .collect();
    let real_dir = is_real_dir(dest);
    let Some(recorded) = recorded else {
        // A write killed before its lock write leaves some shipped files in place and others
        // missing; anything else at a shipped path (an edit, a symlink, a directory) is not
        // what Mars would write.
        return TargetDest::Unclaimed {
            matches: real_dir
                && desired.iter().all(|(path, hash)| match found(dest, path) {
                    Found::Absent => true,
                    Found::File(actual) => &actual == hash,
                    Found::Other => false,
                }),
        };
    };
    let current = real_dir
        && desired.iter().all(
            |(path, hash)| matches!(found(dest, path), Found::File(actual) if &actual == hash),
        )
        && shipped
            .iter()
            .filter(|path| !desired.contains_key(*path))
            .all(|path| matches!(found(dest, path), Found::Absent));
    if current {
        return TargetDest::Current;
    }
    if let Some(files) = entry.and_then(PendingTargetOp::in_flight) {
        // Mars was writing or removing these files: each is where it started, where it was
        // going, or where this sync takes it. Anything else was changed since.
        let own = real_dir
            && shipped.iter().all(|path| {
                let pending = files.get(path);
                let before = pending.and_then(|file| file.before.as_ref());
                let after = pending.and_then(|file| file.after.as_ref());
                let wanted = desired.get(path);
                match found(dest, path) {
                    Found::Absent => before.is_none() || after.is_none() || wanted.is_none(),
                    Found::File(actual) => [before, after, wanted].contains(&Some(&actual)),
                    Found::Other => false,
                }
            });
        return if own {
            TargetDest::Stale
        } else {
            TargetDest::Edited
        };
    }
    if shipped_hash(dest, shipped).as_ref() == Some(recorded) {
        TargetDest::Stale
    } else {
        TargetDest::Edited
    }
}

/// The in-flight entry to journal before `write` takes `dest` to `copy`: each shipped file as it
/// is now and as the write leaves it.
pub(crate) fn in_flight_write(
    dest: &Path,
    copy: &SkillProjection,
    shipped: &BTreeSet<String>,
    recorded: &ContentHash,
) -> PendingTargetOp {
    let desired: BTreeMap<String, String> = copy.files().into_iter().collect();
    PendingTargetOp::InFlight {
        lock_before: Some(recorded.clone()),
        files: shipped
            .iter()
            .map(|path| {
                let file = PendingFile {
                    before: found(dest, path).hash(),
                    after: desired.get(path).cloned().map(ContentHash::from),
                };
                (path.clone(), file)
            })
            .collect(),
    }
}

/// The in-flight entry to journal before removing the `shipped` files at `dest`.
pub(crate) fn in_flight_removal(
    dest: &Path,
    shipped: &BTreeSet<String>,
    recorded: Option<&ContentHash>,
) -> PendingTargetOp {
    PendingTargetOp::InFlight {
        lock_before: recorded.cloned(),
        files: shipped
            .iter()
            .map(|path| {
                let file = PendingFile {
                    before: found(dest, path).hash(),
                    after: None,
                };
                (path.clone(), file)
            })
            .collect(),
    }
}

/// Whether every `shipped` file at `dest` is absent or at a hash `files` records for it: a
/// removal Mars began (or a write it began, then the package dropped the skill) and may finish.
pub(crate) fn in_flight_own(
    dest: &Path,
    shipped: &BTreeSet<String>,
    files: &BTreeMap<String, PendingFile>,
) -> bool {
    is_real_dir(dest)
        && shipped.iter().all(|path| match found(dest, path) {
            Found::Absent => true,
            Found::File(actual) => files.get(path).is_some_and(|file| {
                file.before.as_ref() == Some(&actual) || file.after.as_ref() == Some(&actual)
            }),
            Found::Other => false,
        })
}

/// The `.mars` copy of the directory a target holds at `dest_rel`, and its ignore rules.
fn stored<'a>(
    store: &Path,
    kind: ItemKind,
    target_name: &str,
    dest_rel: &str,
    ignore_rules: &'a crate::fs::ignore::InstalledIgnoreRules,
) -> (PathBuf, Option<&'a crate::fs::ignore::InstalledItemIgnore>) {
    let dest = crate::sync::package_dir::PackageDir::from_native(kind, target_name, dest_rel)
        .map_or_else(|| dest_rel.to_string(), |dir| dir.canonical().to_string());
    (store.join(&dest), ignore_rules.get(&dest))
}

/// The files a removal of the directory recorded at `dest_rel` in `target_name` may delete: what
/// an active pending `entry` names, else what [`shipped`] finds from the `.mars` copy or the lock's
/// checksum. `None` when nothing is known: the removal then deletes nothing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shipped_for_removal(
    store: &Path,
    dest: &Path,
    kind: ItemKind,
    target_name: &str,
    dest_rel: &str,
    recorded: Option<&ContentHash>,
    entry: Option<&PendingTargetOp>,
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
) -> Option<BTreeSet<String>> {
    let (store_copy, item_ignore) = stored(store, kind, target_name, dest_rel, ignore_rules);
    let copy = installed_basis(&store_copy, kind, target_name, item_ignore);
    if copy.is_none() && entry.is_none() {
        return files_covered(dest, recorded?);
    }
    let copy = copy.unwrap_or_else(SkillProjection::empty);
    let store_copy = is_real_dir(&store_copy).then_some(store_copy.as_path());
    Some(shipped(
        dest,
        kind,
        target_name,
        &copy,
        store_copy,
        item_ignore,
        recorded,
        entry,
    ))
}

/// Remove the `shipped` files of the directory at `dest`, and `dest` itself once nothing else is in
/// it. A file reached through a symlinked directory is not touched.
pub(crate) fn remove_shipped(dest: &Path, shipped: &BTreeSet<String>) -> Result<(), MarsError> {
    if !is_real_dir(dest) {
        return crate::platform::fs::safe_remove(dest);
    }
    remove_killed_writes(dest, shipped.iter())?;
    for path in shipped {
        if matches!(found(dest, path), Found::File(_)) {
            let target = dest.join(path);
            crate::platform::fs::safe_remove(&target)?;
            remove_empty_parents(&target, dest);
        }
    }
    let _ = std::fs::remove_dir(dest);
    Ok(())
}

/// How the copy the lock records at `dest_rel` in `target_name` stands, as a sync would classify
/// it (`doctor`, which has no sync plan), and whether an unfinished write Mars began is recorded
/// for it.
pub(crate) fn classify_installed(
    layout: &crate::layout::Layout,
    pending: &super::pending_targets::PendingTargets,
    lock: &crate::lock::InstalledRecords,
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    kind: ItemKind,
    target_name: &str,
    dest_rel: &str,
) -> (TargetDest, bool) {
    let dest = layout.in_target(target_name, dest_rel);
    let (store_copy, item_ignore) =
        stored(layout.store(), kind, target_name, dest_rel, ignore_rules);
    let copy = installed_basis(&store_copy, kind, target_name, item_ignore)
        .unwrap_or_else(SkillProjection::empty);
    let recorded = lock.installed_checksum_for_output(target_name, dest_rel);
    let entry = pending.active(lock, target_name, dest_rel);
    let shipped = shipped(
        &dest,
        kind,
        target_name,
        &copy,
        Some(&store_copy),
        item_ignore,
        recorded,
        entry,
    );
    let state = classify(&dest, &copy, &shipped, recorded, entry);
    (state, entry.and_then(PendingTargetOp::in_flight).is_some())
}

/// The checksum of the shipped files at `dest`, as the lock records a target directory: files beside
/// them don't count, and a shipped file that is gone (or is not a regular file) has no entry.
/// `None` when `dest` is not a directory.
pub(crate) fn shipped_hash(dest: &Path, shipped: &BTreeSet<String>) -> Option<ContentHash> {
    if !is_real_dir(dest) {
        return None;
    }
    let entries = shipped
        .iter()
        .filter_map(|path| Some((path.clone(), found(dest, path).hash()?.to_string())))
        .collect();
    Some(ContentHash::from(crate::hash::hash_file_manifest(entries)))
}

/// Write `copy` into `dest`: remove the files in `shipped` that `copy` no longer has, then write
/// each shipped file that differs, atomically. Every other file stays. Whether anything changed,
/// or would in a `dry_run`, which writes nothing.
pub(crate) fn write(
    source: &Path,
    dest: &Path,
    copy: &SkillProjection,
    shipped: &BTreeSet<String>,
    dry_run: bool,
) -> Result<bool, MarsError> {
    let mut wrote = false;
    if crate::surface_ownership::target_dest_exists(dest) && !is_real_dir(dest) {
        // A file or symlink where the directory belongs: Mars was allowed to write here,
        // and a directory cannot be written through it.
        if dry_run {
            return Ok(true);
        }
        crate::platform::fs::safe_remove(dest)?;
        wrote = true;
    }
    let files: BTreeMap<String, String> = copy.files().into_iter().collect();
    for path in shipped.iter().chain(files.keys()) {
        if through_symlink(dest, path) {
            return Err(MarsError::io(
                "write",
                &dest.join(path),
                std::io::Error::other(
                    "a directory on the way is a symlink, and Mars does not write through one",
                ),
            ));
        }
    }
    // Dropped files go first: on a case-insensitive filesystem a rename that only changes case
    // would otherwise delete the file just written.
    for path in shipped.iter().filter(|path| !files.contains_key(*path)) {
        if matches!(found(dest, path), Found::File(_)) {
            wrote = true;
            if !dry_run {
                let target = dest.join(path);
                crate::platform::fs::safe_remove(&target)?;
                remove_empty_parents(&target, dest);
            }
        }
    }
    for (path, hash) in &files {
        let target = dest.join(path);
        let canonical = source.join(path);
        let mode = std::fs::metadata(&canonical)
            .map(|metadata| crate::platform::fs::installed_mode(&metadata))
            .unwrap_or(0o644);
        let current = matches!(found(dest, path), Found::File(actual) if actual.as_ref() == hash);
        if dry_run {
            wrote |= !current || crate::platform::fs::mode_differs(&target, mode)?;
            continue;
        }
        if !current {
            let bytes = match copy.rendered(path) {
                Some(bytes) => bytes.to_vec(),
                None => std::fs::read(&canonical)
                    .map_err(|error| MarsError::io("read", &canonical, error))?,
            };
            #[cfg(windows)]
            if target.exists() {
                crate::fs::clear_readonly(&target)?;
            }
            // Named so a write killed before its rename leaves a file the next write recognizes
            // as its own leftover, not as one the user added.
            crate::fs::atomic_write_sweeping(&target, &bytes)?;
            wrote = true;
        }
        wrote |= crate::platform::fs::set_mode(&target, mode)?;
    }
    if !dry_run {
        remove_killed_writes(dest, files.keys())?;
    }
    Ok(wrote)
}

/// Remove the temp files writes into the directories holding `paths` left when they were killed
/// before their rename. Other directories are the user's and are not walked.
fn remove_killed_writes<'a>(
    dest: &Path,
    paths: impl Iterator<Item = &'a String>,
) -> Result<(), MarsError> {
    let dirs: BTreeSet<&str> = paths
        .map(|path| path.rsplit_once('/').map_or("", |(dir, _)| dir))
        .collect();
    for dir in dirs {
        let dir = if dir.is_empty() {
            dest.to_path_buf()
        } else {
            dest.join(dir)
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_file())
                && crate::fs::is_sweeping_temp(&entry.file_name().to_string_lossy())
            {
                crate::platform::fs::safe_remove(&entry.path())?;
            }
        }
    }
    Ok(())
}

/// What is at a shipped path inside a target directory, never following a symlink on the way.
enum Found {
    Absent,
    File(ContentHash),
    /// Something that is not a readable regular file Mars could have written: a symlink, a
    /// directory, a FIFO, an unreadable file, or a path through a symlinked directory.
    Other,
}

impl Found {
    fn hash(self) -> Option<ContentHash> {
        match self {
            Self::File(hash) => Some(hash),
            Self::Absent | Self::Other => None,
        }
    }
}

fn found(dest: &Path, rel: &str) -> Found {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut path = dest.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Found::Absent,
            Err(_) => return Found::Other,
        };
        if index + 1 < parts.len() {
            if metadata.file_type().is_symlink() {
                return Found::Other;
            }
            if !metadata.is_dir() {
                return Found::Other;
            }
            continue;
        }
        if !metadata.is_file() {
            return Found::Other;
        }
        return crate::hash::hash_file(&path)
            .map(|hash| Found::File(ContentHash::from(hash)))
            .unwrap_or(Found::Other);
    }
    Found::Absent
}

/// Whether a directory between `dest` and `rel` is a symlink.
fn through_symlink(dest: &Path, rel: &str) -> bool {
    let mut path = dest.to_path_buf();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return false;
        }
        path.push(part);
        match path.symlink_metadata() {
            Ok(metadata) if metadata.file_type().is_symlink() => return true,
            Ok(metadata) if metadata.is_dir() => {}
            _ => return false,
        }
    }
    false
}

pub(crate) fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
}

/// Remove the directories between `removed` and `skill_dir` that its removal left empty.
fn remove_empty_parents(removed: &Path, skill_dir: &Path) {
    for parent in removed.ancestors().skip(1) {
        if parent == skill_dir
            || !parent.starts_with(skill_dir)
            || std::fs::remove_dir(parent).is_err()
        {
            return;
        }
    }
}
