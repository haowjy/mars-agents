//! A skill in a linked target is the files its package ships, and only those: a file the user adds
//! inside the skill's directory is theirs, so a sync writes and removes shipped files around it,
//! and the lock's checksum for the copy covers the shipped files alone. An older Mars that hashes
//! the whole directory sees such a copy as edited and keeps it, which loses nothing.

use std::collections::BTreeSet;
use std::path::Path;

use crate::compiler::variants::SkillProjection;
use crate::error::MarsError;
use crate::sync::apply::{ActionOutcome, ActionTaken};
use crate::types::ContentHash;

/// What sits at a target skill's destination, measured against the copy Mars would write now and
/// the claim the lock holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkillDest {
    Absent,
    /// No installed claim. `matches` when no shipped file there differs from what Mars would
    /// write, as a sync killed before its lock write leaves it.
    Unclaimed {
        matches: bool,
    },
    /// Every shipped file is what Mars writes now, and no file it stopped shipping is left.
    Current,
    /// The shipped files are what Mars last wrote: an older version, or an older rendering.
    Stale,
    /// A shipped file differs from what Mars last wrote: the user edited it (or deleted it).
    Edited,
}

/// What a sync does with a target skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkillAction {
    /// Already current: record it, write nothing.
    Record,
    /// Write the shipped files; nothing of the user's is replaced.
    Write,
    /// No claim: `surface_ownership::resolve_copy` decides whether to adopt it.
    Adopt { matches: bool },
    /// Replace a shipped file the user edited, because the package changed the skill
    /// (`conflict-overwrite`). This is the one place that knows a user's edit is about to be
    /// lost: a step that saves the edit first belongs here.
    ReplaceEdit,
    /// An edited copy whose package did not change it stays as it is (`target-divergent`).
    KeepEdit,
}

impl SkillDest {
    pub(crate) fn action(self, outcome: &ActionOutcome, force: bool) -> SkillAction {
        match self {
            Self::Current => SkillAction::Record,
            Self::Absent | Self::Stale => SkillAction::Write,
            Self::Unclaimed { matches } => SkillAction::Adopt { matches },
            Self::Edited if force => SkillAction::Write,
            Self::Edited if !matches!(outcome.action, ActionTaken::Skipped) => {
                SkillAction::ReplaceEdit
            }
            Self::Edited => SkillAction::KeepEdit,
        }
    }
}

/// The files a target copy may hold that Mars shipped: what the previous version shipped
/// (`shipped_before`, the `.mars` copy's files, mapped as `copy` maps the tree) and what `copy`
/// ships now.
pub(crate) fn shipped_paths(
    shipped_before: &[String],
    copy: &SkillProjection,
    projects: bool,
) -> BTreeSet<String> {
    let mut paths: BTreeSet<String> = copy.files().into_iter().map(|(path, _)| path).collect();
    paths.extend(
        shipped_before
            .iter()
            .filter(|path| !(projects && path.split('/').next() == Some("variants")))
            .cloned(),
    );
    if projects {
        paths.extend(
            crate::compiler::skills::lower::GENERATED_SIBLINGS
                .iter()
                .map(|path| (*path).to_owned()),
        );
    }
    paths
}

/// The files a removal of the skill recorded at `dest_rel` in `target_name` may delete: what the
/// `.mars` copy at the same path ships there, or, once that copy is gone, what it held before
/// (`shipped_before`). `None` for another kind, or when neither is known: the removal then
/// hashes the whole directory.
pub(crate) fn shipped_for_removal(
    store: &Path,
    kind: mars_schema::item::ItemKind,
    target_name: &str,
    dest_rel: &str,
    shipped_before: &[String],
) -> Option<BTreeSet<String>> {
    if kind != mars_schema::item::ItemKind::Skill {
        return None;
    }
    let projects = skill_variant_key(target_name).is_some();
    let store_copy = store.join(dest_rel);
    if is_real_dir(&store_copy) {
        let copy = prepare(
            &store_copy,
            target_name,
            &mut crate::diagnostic::DiagnosticCollector::new(),
            "",
        )
        .ok()?;
        return Some(shipped_paths(shipped_before, &copy, projects));
    }
    (!shipped_before.is_empty())
        .then(|| shipped_paths(shipped_before, &SkillProjection::empty(), projects))
}

/// Remove the `shipped` files of the skill at `dest`, and `dest` itself once nothing else is in
/// it.
pub(crate) fn remove_shipped(dest: &Path, shipped: &BTreeSet<String>) -> Result<(), MarsError> {
    if !is_real_dir(dest) {
        return crate::platform::fs::safe_remove(dest);
    }
    for path in shipped {
        let target = dest.join(path);
        if target
            .symlink_metadata()
            .is_ok_and(|metadata| !metadata.is_dir())
        {
            crate::platform::fs::safe_remove(&target)?;
            remove_empty_parents(&target, dest);
        }
    }
    let _ = std::fs::remove_dir(dest);
    Ok(())
}

/// The checksum of the skill at `dest` in `target_name` as a sync records it: the files the
/// `.mars` copy at `store_copy` ships there. `None` when either is not a readable directory.
pub(crate) fn installed_hash(
    store_copy: &Path,
    dest: &Path,
    target_name: &str,
) -> Option<ContentHash> {
    let copy = prepare(
        store_copy,
        target_name,
        &mut crate::diagnostic::DiagnosticCollector::new(),
        "",
    )
    .ok()?;
    let projects = skill_variant_key(target_name).is_some();
    shipped_hash(dest, &shipped_paths(&[], &copy, projects))
}

pub(crate) fn skill_variant_key(target_name: &str) -> Option<&'static str> {
    crate::target::spec(target_name).and_then(|spec| spec.skill_variant_key())
}

/// The copy of the `.mars` skill at `source` that `target_name` gets.
pub(crate) fn prepare(
    source: &Path,
    target_name: &str,
    diag: &mut crate::diagnostic::DiagnosticCollector,
    skill_name: &str,
) -> Result<SkillProjection, MarsError> {
    match skill_variant_key(target_name) {
        Some(key) => crate::compiler::variants::prepare_native_skill_projection(
            source, key, diag, skill_name,
        ),
        None => SkillProjection::plain(source),
    }
}

pub(crate) fn classify(
    dest: &Path,
    copy: &SkillProjection,
    shipped: &BTreeSet<String>,
    recorded: Option<&ContentHash>,
) -> SkillDest {
    if !crate::surface_ownership::target_dest_exists(dest) {
        return SkillDest::Absent;
    }
    let files = copy.files();
    let dropped_gone = || {
        let kept: BTreeSet<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        shipped
            .iter()
            .filter(|path| !kept.contains(path.as_str()))
            .all(|path| dest.join(path).symlink_metadata().is_err())
    };
    let current = is_real_dir(dest)
        && files
            .iter()
            .all(|(path, hash)| file_hash(&dest.join(path)).as_deref() == Some(hash.as_str()))
        && dropped_gone();
    match recorded {
        // Nothing Mars would write differs: a write killed before the lock recorded it leaves
        // some shipped files in place and others missing, and the user's own files are not ours
        // to compare.
        None => SkillDest::Unclaimed {
            matches: is_real_dir(dest)
                && files.iter().all(|(path, hash)| {
                    file_hash(&dest.join(path)).is_none_or(|actual| &actual == hash)
                }),
        },
        Some(_) if current => SkillDest::Current,
        Some(recorded) if shipped_hash(dest, shipped).as_ref() == Some(recorded) => {
            SkillDest::Stale
        }
        Some(_) => SkillDest::Edited,
    }
}

/// The checksum of the shipped files at `dest`, as the lock records a target skill: files beside
/// them don't count, and a shipped file that is gone simply has no entry. `None` when `dest` is
/// not a directory.
pub(crate) fn shipped_hash(dest: &Path, shipped: &BTreeSet<String>) -> Option<ContentHash> {
    if !is_real_dir(dest) {
        return None;
    }
    let entries = shipped
        .iter()
        .filter_map(|path| Some((path.clone(), file_hash(&dest.join(path))?)))
        .collect();
    Some(ContentHash::from(crate::hash::hash_file_manifest(entries)))
}

/// Write `copy` into `dest`: each shipped file that differs, atomically, and remove the files in
/// `shipped` that `copy` no longer has. Every other file stays. Whether anything changed.
pub(crate) fn write(
    source: &Path,
    dest: &Path,
    copy: &SkillProjection,
    shipped: &BTreeSet<String>,
) -> Result<bool, MarsError> {
    let mut wrote = false;
    if crate::surface_ownership::target_dest_exists(dest) && !is_real_dir(dest) {
        // A file or symlink where the skill's directory belongs: Mars was allowed to write here,
        // and a directory cannot be written through it.
        crate::platform::fs::safe_remove(dest)?;
        wrote = true;
    }
    if is_real_dir(dest) {
        remove_killed_writes(dest)?;
    }
    let files = copy.files();
    for (path, hash) in &files {
        let target = dest.join(path);
        let canonical = source.join(path);
        let mode = std::fs::metadata(&canonical)
            .map(|metadata| crate::platform::fs::installed_mode(&metadata))
            .unwrap_or(0o644);
        if file_hash(&target).as_deref() != Some(hash.as_str()) {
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
        wrote |= set_mode(&target, mode)?;
    }
    let kept: BTreeSet<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    for path in shipped.iter().filter(|path| !kept.contains(path.as_str())) {
        let target = dest.join(path);
        if target
            .symlink_metadata()
            .is_ok_and(|metadata| !metadata.is_dir())
        {
            crate::platform::fs::safe_remove(&target)?;
            remove_empty_parents(&target, dest);
            wrote = true;
        }
    }
    Ok(wrote)
}

/// Remove the temp files writes into `dir` left when they were killed before their rename.
fn remove_killed_writes(dir: &Path) -> Result<(), MarsError> {
    let entries =
        std::fs::read_dir(dir).map_err(|error| MarsError::io("read directory", dir, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| MarsError::io("read directory", dir, error))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| MarsError::io("inspect", &path, error))?;
        if file_type.is_dir() {
            remove_killed_writes(&path)?;
        } else if file_type.is_file()
            && crate::fs::is_sweeping_temp(&entry.file_name().to_string_lossy())
        {
            crate::platform::fs::safe_remove(&path)?;
        }
    }
    Ok(())
}

fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
}

/// The content hash of the regular file at `path`, following a symlink as the tree hash does.
fn file_hash(path: &Path) -> Option<String> {
    std::fs::metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    crate::hash::hash_file(path).ok()
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<bool, MarsError> {
    use std::os::unix::fs::PermissionsExt;
    let current = std::fs::metadata(path)
        .map_err(|error| MarsError::io("inspect", path, error))?
        .permissions()
        .mode()
        & 0o777;
    if current == mode {
        return Ok(false);
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| MarsError::io("set permissions on", path, error))?;
    Ok(true)
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<bool, MarsError> {
    Ok(false)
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
