//! Atomic filesystem operations for durable writes and directory replacement.
//!
//! All durable Mars writes should go through this module.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::MarsError;
use crate::fs::atomic_write;

#[cfg(windows)]
use crate::fs::clear_readonly;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CachePublishResult {
    Published,
    AlreadyPresent,
}

pub fn replace_generated_dir(src: &Path, dest: &Path) -> Result<(), MarsError> {
    let parent = dest.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| MarsError::io("create directory", parent, e))?;

    let old_path = parent.join(format!(
        ".{}.old",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));

    if old_path.symlink_metadata().is_ok() {
        safe_remove(&old_path)?;
    }

    if dest.exists() {
        #[cfg(windows)]
        clear_readonly_recursive(dest)?;

        fs::rename(dest, &old_path).map_err(|e| MarsError::io("move aside", dest, e))?;

        if let Err(e) = fs::rename(src, dest) {
            let _ = fs::rename(&old_path, dest);
            let _ = safe_remove(src);
            return Err(MarsError::io("write", dest, e));
        }

        let _ = safe_remove(&old_path);
    } else {
        fs::rename(src, dest).map_err(|e| MarsError::io("write", dest, e))?;
    }

    Ok(())
}

pub fn publish_cache_dir_if_absent(
    src: &Path,
    dest: &Path,
) -> Result<CachePublishResult, MarsError> {
    if dest.exists() {
        safe_remove(src)?;
        return Ok(CachePublishResult::AlreadyPresent);
    }

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| MarsError::io("create directory", parent, e))?;
    }

    match fs::rename(src, dest) {
        Ok(()) => Ok(CachePublishResult::Published),
        Err(_err) if dest.exists() => {
            let _ = safe_remove(src);
            Ok(CachePublishResult::AlreadyPresent)
        }
        Err(e) => Err(MarsError::io("write", dest, e)),
    }
}

pub fn safe_remove(path: &Path) -> Result<(), MarsError> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(MarsError::io("inspect", path, e)),
    };

    #[cfg(windows)]
    if metadata.is_dir() {
        clear_readonly_recursive(path)?;
    } else {
        clear_readonly(path).map_err(|e| MarsError::io("clear the read-only bit of", path, e))?;
    }

    if metadata.is_dir() {
        fs::remove_dir_all(path).map_err(|e| MarsError::io("remove directory", path, e))?;
    } else {
        fs::remove_file(path).map_err(|e| MarsError::io("remove file", path, e))?;
    }

    Ok(())
}

#[cfg(windows)]
fn clear_readonly_recursive(path: &Path) -> Result<(), MarsError> {
    for entry in walkdir::WalkDir::new(path)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        clear_readonly(entry.path())
            .map_err(|e| MarsError::io("clear the read-only bit of", entry.path(), e))?;
    }
    Ok(())
}

pub fn atomic_copy_file(source: &Path, dest: &Path) -> Result<(), MarsError> {
    let content = fs::read(source).map_err(|e| MarsError::io("read", source, e))?;
    #[cfg(windows)]
    if dest.exists() {
        crate::fs::clear_readonly(dest)?;
    }
    atomic_write(dest, &content)
}

pub fn atomic_write_file(dest: &Path, content: &[u8]) -> Result<(), MarsError> {
    atomic_write(dest, content)
}

const LEGACY_STAGING_DIRS: &[&str] = &["staging", ".staging.pending", ".staging.old"];

/// Remove legacy durable staging directories left by older Mars versions so
/// existing projects reclaim the disk space automatically. Best-effort: a
/// removal failure on an unused legacy directory never blocks a sync.
pub(crate) fn cleanup_legacy_staging(mars_dir: &Path) {
    for name in LEGACY_STAGING_DIRS {
        let path = mars_dir.join(name);
        if path.symlink_metadata().is_ok() {
            let _ = safe_remove(&path);
        }
    }
}

/// [`crate::fs::atomic_install_dir`] stages a whole skill there as a `tempfile` directory
/// (`.tmp` plus six alphanumerics) and renames it into place; a SIGKILL between the two leaves
/// the copy behind, invisible to `mars.lock` and every reader. The caller holds
/// the sync lock, so no live Mars run owns the name, and a dot-prefixed entry at this level is
/// never installed content: skill discovery skips hidden directories. Returns whether anything
/// was reclaimed.
pub(crate) fn recover_interrupted_skill_installs(mars_dir: &Path) -> Result<bool, MarsError> {
    let skills_dir = mars_dir.join("skills");
    match fs::symlink_metadata(&skills_dir) {
        Ok(metadata) if metadata.is_dir() => {}
        // Nothing staged to reclaim. A file or link here is someone else's obstruction, which the
        // apply reports in place of this sweep.
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(MarsError::io("inspect", &skills_dir, error)),
    }
    let entries = fs::read_dir(&skills_dir)
        .map_err(|error| MarsError::io("read directory", &skills_dir, error))?;
    let mut reclaimed = false;
    for entry in entries {
        let entry = entry.map_err(|error| MarsError::io("read directory", &skills_dir, error))?;
        let kind = entry
            .file_type()
            .map_err(|error| MarsError::io("inspect", &entry.path(), error))?;
        if !kind.is_dir() || !is_tempfile_name(&entry.file_name()) {
            continue;
        }
        safe_remove(&entry.path())?;
        reclaimed = true;
    }
    Ok(reclaimed)
}

fn is_tempfile_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(".tmp"))
        .is_some_and(|rest| {
            rest.len() == 6 && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

/// Returns `false` (not an error) when either path is missing, not a regular file,
/// or a symlink — target sync installs copies, so symlink destinations must be rewritten.
pub fn file_content_equal(left: &Path, right: &Path) -> Result<bool, MarsError> {
    let left_meta = match fs::symlink_metadata(left) {
        Ok(m) => m,
        Err(_) => return Ok(false),
    };
    let right_meta = match fs::symlink_metadata(right) {
        Ok(m) => m,
        Err(_) => return Ok(false),
    };
    if left_meta.file_type().is_symlink() || right_meta.file_type().is_symlink() {
        return Ok(false);
    }
    if !left_meta.is_file() || !right_meta.is_file() {
        return Ok(false);
    }
    let read = |path: &Path| fs::read(path).map_err(|error| MarsError::io("read", path, error));
    Ok(read(left)? == read(right)?)
}

/// Returns `false` when either root is a symlink, any nested entry is a symlink or
/// non-regular type, directory structure differs (including empty directories), or
/// any regular file's bytes differ.
pub fn directory_trees_content_equal(left: &Path, right: &Path) -> Result<bool, MarsError> {
    let Some(left) = strict_directory_tree_snapshot(left)? else {
        return Ok(false);
    };
    let Some(right) = strict_directory_tree_snapshot(right)? else {
        return Ok(false);
    };
    Ok(left == right)
}

/// The snapshot includes empty directories. Construction from disk rejects
/// symlinks and unsupported entry types so copied projections cannot compare
/// equal to user-controlled indirection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectoryTreeSnapshot {
    entries: std::collections::BTreeMap<String, TreeEntryKind>,
}

impl DirectoryTreeSnapshot {
    pub(crate) fn new() -> Self {
        Self {
            entries: std::collections::BTreeMap::new(),
        }
    }

    pub(crate) fn insert_directory(&mut self, rel_path: String) {
        self.entries.insert(rel_path, TreeEntryKind::Directory);
    }

    pub(crate) fn insert_file_hash(&mut self, rel_path: String, hash: String) {
        let mut parent = Path::new(&rel_path).parent();
        while let Some(path) = parent.filter(|path| !path.as_os_str().is_empty()) {
            let normalized = path
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            self.entries
                .entry(normalized)
                .or_insert(TreeEntryKind::Directory);
            parent = path.parent();
        }
        self.entries.insert(rel_path, TreeEntryKind::File(hash));
    }

    pub(crate) fn file_hash_manifest_entries(&self) -> Vec<(String, String)> {
        self.entries
            .iter()
            .filter_map(|(path, kind)| match kind {
                TreeEntryKind::Directory => None,
                TreeEntryKind::File(hash) => Some((path.clone(), hash.clone())),
                TreeEntryKind::Unsupported => None,
            })
            .collect()
    }

    pub(crate) fn file_hash_states(&self) -> std::collections::BTreeMap<String, Option<String>> {
        self.entries
            .iter()
            .filter_map(|(path, kind)| match kind {
                TreeEntryKind::Directory => None,
                TreeEntryKind::File(hash) => Some((path.clone(), Some(hash.clone()))),
                TreeEntryKind::Unsupported => Some((path.clone(), None)),
            })
            .collect()
    }

    pub(crate) fn is_strict(&self) -> bool {
        self.entries
            .values()
            .all(|kind| !matches!(kind, TreeEntryKind::Unsupported))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TreeEntryKind {
    Directory,
    File(String),
    Unsupported,
}

fn strict_directory_tree_snapshot(root: &Path) -> Result<Option<DirectoryTreeSnapshot>, MarsError> {
    strict_directory_tree_snapshot_filtered(root, &[])
}

pub(crate) fn strict_directory_tree_snapshot_filtered(
    root: &Path,
    excluded_top_level: &[&str],
) -> Result<Option<DirectoryTreeSnapshot>, MarsError> {
    match directory_tree_snapshot_filtered(root, excluded_top_level)? {
        DirectoryTreeSnapshotResult::Snapshot(snapshot) if snapshot.is_strict() => {
            Ok(Some(snapshot))
        }
        DirectoryTreeSnapshotResult::Snapshot(_)
        | DirectoryTreeSnapshotResult::Unavailable
        | DirectoryTreeSnapshotResult::NonUnicode(_) => Ok(None),
    }
}

pub(crate) enum DirectoryTreeSnapshotResult {
    Unavailable,
    NonUnicode(PathBuf),
    Snapshot(DirectoryTreeSnapshot),
}

pub(crate) fn directory_tree_snapshot_filtered(
    root: &Path,
    excluded_top_level: &[&str],
) -> Result<DirectoryTreeSnapshotResult, MarsError> {
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DirectoryTreeSnapshotResult::Unavailable);
        }
        Err(error) => return Err(MarsError::io("inspect", root, error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Ok(DirectoryTreeSnapshotResult::Unavailable);
    }
    let mut snapshot = DirectoryTreeSnapshot::new();
    if let Some(path) =
        collect_relative_tree_entries(root, root, excluded_top_level, &mut snapshot)?
    {
        return Ok(DirectoryTreeSnapshotResult::NonUnicode(path));
    }
    Ok(DirectoryTreeSnapshotResult::Snapshot(snapshot))
}

fn collect_relative_tree_entries(
    root: &Path,
    current: &Path,
    excluded_top_level: &[&str],
    snapshot: &mut DirectoryTreeSnapshot,
) -> Result<Option<PathBuf>, MarsError> {
    for entry in
        fs::read_dir(current).map_err(|error| MarsError::io("read directory", current, error))?
    {
        let entry = entry.map_err(|error| MarsError::io("read directory", current, error))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| MarsError::io("inspect", &path, error))?;
        let rel = path.strip_prefix(root).expect("path is always under root");
        if rel.components().next().is_some_and(|component| {
            excluded_top_level
                .iter()
                .any(|name| component.as_os_str() == *name)
        }) {
            continue;
        }
        let Some(rel_path) = crate::hash::portable_relative(root, &path) else {
            return Ok(Some(path));
        };

        if file_type.is_symlink() {
            snapshot
                .entries
                .insert(rel_path, TreeEntryKind::Unsupported);
        } else if file_type.is_dir() {
            snapshot.insert_directory(rel_path);
            if let Some(path) =
                collect_relative_tree_entries(root, &path, excluded_top_level, snapshot)?
            {
                return Ok(Some(path));
            }
        } else if file_type.is_file() {
            let content = fs::read(&path).map_err(|error| MarsError::io("read", &path, error))?;
            snapshot.insert_file_hash(rel_path, crate::hash::hash_bytes(&content));
        } else {
            snapshot
                .entries
                .insert(rel_path, TreeEntryKind::Unsupported);
        }
    }
    Ok(None)
}

/// The mode Mars installs for a copied file: readable and writable, plus the source's executable
/// bits. This is the one notion of "executable" the copy path has, so anything that compares an
/// installed tree with its source asks the same question.
pub(crate) fn installed_mode(metadata: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        installed_mode_from(metadata.permissions().mode())
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        0o644
    }
}

/// [`installed_mode`] for a source that is not on disk yet, such as an archive entry.
pub(crate) fn installed_mode_from(source_mode: u32) -> u32 {
    0o644 | (source_mode & 0o111)
}

/// Give each file under `installed` the executable bits of the same file under `source`, returning
/// whether any changed. No content hash records them, so a copy whose bytes are current can still
/// have the wrong ones. A file only one side has is left alone, as is everything when `source` is
/// not a directory. A `dry_run` changes nothing and answers the same.
pub(crate) fn match_executable_bits(
    source: &Path,
    installed: &Path,
    dry_run: bool,
) -> Result<bool, MarsError> {
    let mut changed = false;
    if !source.is_dir() {
        return Ok(changed);
    }
    for entry in walkdir::WalkDir::new(installed)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
    {
        let Ok(relative) = entry.path().strip_prefix(installed) else {
            continue;
        };
        if let (Ok(shipped), Ok(found)) = (fs::metadata(source.join(relative)), entry.metadata())
            && shipped.is_file()
            && installed_mode(&shipped) != installed_mode(&found)
        {
            if dry_run {
                return Ok(true);
            }
            changed |= set_mode(entry.path(), installed_mode(&shipped))?;
        }
    }
    Ok(changed)
}

/// Set `path`'s Unix permission bits to `mode` if they differ, returning whether they changed.
/// No-op returning `Ok(false)` on non-Unix platforms.
pub(crate) fn set_mode(path: &Path, mode: u32) -> Result<bool, MarsError> {
    if !mode_differs(path, mode)? {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| MarsError::io("set permissions on", path, e))?;
    }
    Ok(true)
}

/// Whether [`set_mode`] would change `path`: never on non-Unix platforms.
pub(crate) fn mode_differs(path: &Path, mode: u32) -> Result<bool, MarsError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let current = fs::metadata(path)
            .map_err(|e| MarsError::io("inspect", path, e))?
            .permissions()
            .mode()
            & 0o777;
        Ok(current != mode)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn replace_generated_dir_basic() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("src");
        let dest = tmp.path().join("dest");

        fs::create_dir(&src).unwrap();
        fs::write(src.join("file.txt"), "content").unwrap();

        replace_generated_dir(&src, &dest).unwrap();

        assert!(!src.exists());
        assert!(dest.join("file.txt").exists());
    }

    #[test]
    fn replace_generated_dir_replaces_existing() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("src");
        let dest = tmp.path().join("dest");

        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("old.txt"), "old").unwrap();

        fs::create_dir(&src).unwrap();
        fs::write(src.join("new.txt"), "new").unwrap();

        replace_generated_dir(&src, &dest).unwrap();

        assert!(!dest.join("old.txt").exists());
        assert!(dest.join("new.txt").exists());
    }

    #[test]
    fn publish_cache_dir_if_absent_publishes() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("src");
        let dest = tmp.path().join("dest");

        fs::create_dir(&src).unwrap();
        fs::write(src.join("file.txt"), "content").unwrap();

        let result = publish_cache_dir_if_absent(&src, &dest).unwrap();

        assert_eq!(result, CachePublishResult::Published);
        assert!(!src.exists());
        assert!(dest.join("file.txt").exists());
    }

    #[test]
    fn publish_cache_dir_if_absent_accepts_existing() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("src");
        let dest = tmp.path().join("dest");

        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("existing.txt"), "existing").unwrap();

        fs::create_dir(&src).unwrap();
        fs::write(src.join("new.txt"), "new").unwrap();

        let result = publish_cache_dir_if_absent(&src, &dest).unwrap();

        assert_eq!(result, CachePublishResult::AlreadyPresent);
        assert!(!src.exists());
        assert!(dest.join("existing.txt").exists());
        assert!(!dest.join("new.txt").exists());
    }

    #[test]
    fn safe_remove_handles_nonexistent() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("nonexistent");

        safe_remove(&path).unwrap();
    }

    #[test]
    fn safe_remove_removes_file_and_directory_tree() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("file.txt");
        fs::write(&file, "content").unwrap();

        safe_remove(&file).unwrap();
        assert!(!file.exists());

        let dir = tmp.path().join("dir");
        fs::create_dir_all(dir.join("nested")).unwrap();
        fs::write(dir.join("nested").join("file.txt"), "content").unwrap();

        safe_remove(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn replace_generated_dir_cleans_stale_backup_before_replace() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("src");
        let dest = tmp.path().join("dest");
        let old = tmp.path().join(".dest.old");

        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("old.txt"), "old").unwrap();
        fs::create_dir(&old).unwrap();
        fs::write(old.join("stale.txt"), "stale").unwrap();
        fs::create_dir(&src).unwrap();
        fs::write(src.join("new.txt"), "new").unwrap();

        replace_generated_dir(&src, &dest).unwrap();

        assert!(!old.exists());
        assert!(!dest.join("old.txt").exists());
        assert_eq!(fs::read_to_string(dest.join("new.txt")).unwrap(), "new");
    }

    #[test]
    fn cleanup_legacy_staging_removes_legacy_dirs_and_keeps_others() {
        let tmp = TempDir::new().unwrap();
        let mars_dir = tmp.path().join(".mars");
        fs::create_dir_all(mars_dir.join("staging/pkg")).unwrap();
        fs::write(mars_dir.join("staging/pkg/a.md"), "a").unwrap();
        fs::create_dir_all(mars_dir.join(".staging.pending/pkg")).unwrap();
        fs::create_dir_all(mars_dir.join(".staging.old/pkg")).unwrap();
        fs::create_dir_all(mars_dir.join("agents")).unwrap();
        fs::write(mars_dir.join("agents/keep.md"), "keep").unwrap();

        cleanup_legacy_staging(&mars_dir);

        assert!(!mars_dir.join("staging").exists());
        assert!(!mars_dir.join(".staging.pending").exists());
        assert!(!mars_dir.join(".staging.old").exists());
        assert_eq!(
            fs::read_to_string(mars_dir.join("agents/keep.md")).unwrap(),
            "keep"
        );

        // Idempotent when nothing exists.
        cleanup_legacy_staging(&mars_dir);
    }
}

#[cfg(test)]
mod content_tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn directory_trees_content_equal_detects_identical_and_different_trees() {
        let dir = TempDir::new().expect("temp dir");
        let left = dir.path().join("left");
        let right = dir.path().join("right");
        let other = dir.path().join("other");
        fs::create_dir_all(left.join("nested")).expect("create left");
        fs::create_dir_all(right.join("nested")).expect("create right");
        fs::create_dir_all(other.join("nested")).expect("create other");
        fs::write(left.join("root.txt"), "root").expect("write left root");
        fs::write(left.join("nested/child.txt"), "child").expect("write left child");
        fs::write(right.join("root.txt"), "root").expect("write right root");
        fs::write(right.join("nested/child.txt"), "child").expect("write right child");
        fs::write(other.join("root.txt"), "different").expect("write other root");
        fs::write(other.join("nested/child.txt"), "child").expect("write other child");

        assert!(directory_trees_content_equal(&left, &right).expect("compare equal"));
        assert!(!directory_trees_content_equal(&left, &other).expect("compare different"));
    }

    #[test]
    fn file_content_equal_compares_regular_files() {
        let dir = TempDir::new().expect("temp dir");
        let left = dir.path().join("left.txt");
        let right = dir.path().join("right.txt");
        let other = dir.path().join("other.txt");
        fs::write(&left, "same").expect("write left");
        fs::write(&right, "same").expect("write right");
        fs::write(&other, "different").expect("write other");

        assert!(file_content_equal(&left, &right).expect("compare equal"));
        assert!(!file_content_equal(&left, &other).expect("compare different"));
    }

    #[cfg(unix)]
    #[test]
    fn file_content_equal_rejects_symlink_dest_even_when_bytes_match() {
        let dir = TempDir::new().expect("temp dir");
        let target = dir.path().join("target.txt");
        fs::write(&target, "same bytes").expect("write target");

        let regular = dir.path().join("regular.txt");
        fs::write(&regular, "same bytes").expect("write regular");

        let symlink = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &symlink).expect("create symlink");

        assert!(
            !file_content_equal(&regular, &symlink).expect("compare symlink dest"),
            "symlink dest must force rewrite even when target bytes match"
        );
    }

    #[test]
    fn directory_trees_content_equal_detects_empty_directory_delta() {
        let dir = TempDir::new().expect("temp dir");
        let left = dir.path().join("left");
        let right = dir.path().join("right");
        fs::create_dir_all(left.join("empty-only")).expect("create left empty dir");
        fs::create_dir_all(&right).expect("create right root");
        fs::write(left.join("root.txt"), "root").expect("write left root");
        fs::write(right.join("root.txt"), "root").expect("write right root");

        assert!(
            !directory_trees_content_equal(&left, &right).expect("compare empty-dir delta"),
            "empty-directory-only structural delta must not compare equal"
        );
    }

    #[cfg(unix)]
    #[test]
    fn directory_trees_content_equal_rejects_symlink_entry() {
        let dir = TempDir::new().expect("temp dir");
        let left = dir.path().join("left");
        let right = dir.path().join("right");
        let shared = dir.path().join("shared.txt");
        fs::write(&shared, "shared").expect("write shared");

        fs::create_dir_all(&left).expect("create left");
        fs::create_dir_all(&right).expect("create right");
        fs::write(left.join("root.txt"), "root").expect("write left root");
        fs::write(right.join("root.txt"), "root").expect("write right root");
        std::os::unix::fs::symlink(&shared, right.join("link.txt")).expect("create symlink");

        assert!(
            !directory_trees_content_equal(&left, &right).expect("compare symlink entry"),
            "symlink entry in tree must force rewrite"
        );
    }

    #[test]
    fn atomic_copy_file_copies_regular_file() {
        let dir = TempDir::new().expect("temp dir");
        let source = dir.path().join("source.txt");
        let dest = dir.path().join("dest").join("copied.txt");
        fs::write(&source, "hello").expect("write source");

        atomic_copy_file(&source, &dest).expect("copy file");

        assert_eq!(fs::read_to_string(dest).expect("read dest"), "hello");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_copy_file_follows_source_symlink() {
        let dir = TempDir::new().expect("temp dir");
        let real = dir.path().join("real.txt");
        fs::write(&real, "from-real").expect("write real");

        let source_link = dir.path().join("source-link.txt");
        std::os::unix::fs::symlink(&real, &source_link).expect("create symlink");

        let dest = dir.path().join("dest").join("copied.txt");
        atomic_copy_file(&source_link, &dest).expect("copy through symlink");

        let dest_meta = fs::symlink_metadata(&dest).expect("dest metadata");
        assert!(
            !dest_meta.file_type().is_symlink(),
            "dest should be a regular file"
        );
        assert_eq!(fs::read_to_string(dest).expect("read dest"), "from-real");
    }
}
