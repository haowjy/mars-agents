pub(crate) mod ignore;
mod package_root;

pub(crate) use ignore::TreeIgnoreFilter;
pub use ignore::UnignoredAddition;
pub(crate) use package_root::{PackageEntryKind, PackageRoot, WalkFilter};

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;

pub const FLAT_SKILL_EXCLUDED_TOP_LEVEL: &[&str] = &[
    ".git",
    ".mars",
    "mars.toml",
    "mars.lock",
    "mars.local.toml",
    "mars.curated.toml",
    "mars.curated.local.toml",
];

/// `path` made absolute against the working directory, with `.` and `..` removed by text.
pub(crate) fn lexical_absolute(path: &Path) -> Result<PathBuf, MarsError> {
    let absolute =
        std::path::absolute(path).map_err(|error| MarsError::io("resolve", path, error))?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            component => normalized.push(component.as_os_str()),
        }
    }
    Ok(normalized)
}

pub(crate) fn canonicalize_existing_prefix(path: &Path) -> Result<PathBuf, MarsError> {
    let normalized = lexical_absolute(path)?;

    let mut existing = normalized.as_path();
    let mut missing = Vec::new();
    loop {
        match dunce::canonicalize(existing) {
            Ok(mut canonical) => {
                for component in missing.iter().rev() {
                    canonical.push(component);
                }
                return Ok(canonical);
            }
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                let component = existing.file_name().ok_or_else(|| MarsError::Io {
                    operation: "resolve path".to_string(),
                    path: normalized.clone(),
                    source,
                })?;
                missing.push(component.to_os_string());
                existing = existing.parent().ok_or_else(|| MarsError::InvalidRequest {
                    message: format!("cannot resolve path {}", normalized.display()),
                })?;
            }
            Err(source) => {
                return Err(MarsError::Io {
                    operation: "resolve path".to_string(),
                    path: existing.to_path_buf(),
                    source,
                });
            }
        }
    }
}

/// The rename is atomic on POSIX. Temp files are in the same directory
/// as the destination to guarantee same-filesystem atomic rename.
pub fn atomic_write(dest: &Path, content: &[u8]) -> Result<(), MarsError> {
    write_through_temp(dest, content, tempfile::Builder::new())
}

/// How long a temp file of [`atomic_write_sweeping`] may sit before the next write treats it as
/// left by a killed one: far beyond any live write, so a concurrent writer's file is never taken.
const STALE_TEMP_AGE: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether `name` is a temp file of [`atomic_write_sweeping`]: a name Mars reserves, so one found
/// beside the files it writes is a killed write's leftover, never a user's file.
pub(crate) fn is_sweeping_temp(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".mars-tmp")
}

fn temp_affixes(dest: &Path) -> (String, &'static str) {
    let name = dest
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    (format!(".{name}."), ".mars-tmp")
}

/// [`atomic_write`] for a file a person edits (the config files): its temp file is named after
/// `dest`, and the temp files of killed writes to `dest` are removed first.
pub fn atomic_write_sweeping(dest: &Path, content: &[u8]) -> Result<(), MarsError> {
    let (prefix, suffix) = temp_affixes(dest);
    let parent = dest.parent().unwrap_or(Path::new("."));
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let stale = entry
                .metadata()
                .ok()
                .filter(|metadata| metadata.is_file())
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age >= STALE_TEMP_AGE);
            if name.starts_with(&prefix) && name.ends_with(suffix) && stale {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(&prefix).suffix(suffix);
    write_through_temp(dest, content, builder)
}

fn write_through_temp(
    dest: &Path,
    content: &[u8],
    builder: tempfile::Builder<'_, '_>,
) -> Result<(), MarsError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| MarsError::io("create directory", parent, error))?;
    }

    let parent = dest.parent().unwrap_or(Path::new("."));
    let mut tmp = builder
        .tempfile_in(parent)
        .map_err(|error| MarsError::io("write", dest, without_temp_name(error)))?;
    // Through the file: `NamedTempFile` would add its random name to the error.
    tmp.as_file_mut()
        .write_all(content)
        .map_err(|error| MarsError::io("write", dest, error))?;
    tmp.as_file()
        .sync_all()
        .map_err(|error| MarsError::io("write", dest, error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .map_err(|error| MarsError::io("set permissions on", dest, error))?;
    }
    tmp.persist(dest)
        .map_err(|error| MarsError::io("write", dest, error.error))?;
    Ok(())
}

pub(crate) fn atomic_write_preserving_permissions(
    dest: &Path,
    content: &[u8],
) -> Result<(), MarsError> {
    let permissions = fs::metadata(dest)
        .map_err(|error| MarsError::io("inspect", dest, error))?
        .permissions();
    #[cfg(windows)]
    clear_readonly(dest)
        .map_err(|error| MarsError::io("clear the read-only bit of", dest, error))?;
    atomic_write(dest, content)?;
    fs::set_permissions(dest, permissions)
        .map_err(|error| MarsError::io("set permissions on", dest, error))?;
    Ok(())
}

/// are always replaced rather than treated as managed output.
pub fn atomic_write_if_changed(dest: &Path, content: &[u8]) -> Result<bool, MarsError> {
    if holds(dest, content) {
        return Ok(false);
    }
    atomic_write(dest, content)?;
    Ok(true)
}

/// Whether `dest` is a regular file with this `content`.
pub(crate) fn holds(dest: &Path, content: &[u8]) -> bool {
    dest.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file())
        && fs::read(dest).is_ok_and(|existing| existing == content)
}

/// Atomic directory install: copy source tree to a temp dir in the same
/// parent as `dest`, then rename into place.
///
/// Uses rename-old-then-rename-new to minimize the window where `dest`
/// doesn't exist. If `dest` already exists, it's renamed to `.{name}.old`
/// before the new content takes its place. Stale `.old` from prior crashes
/// is cleaned up automatically.
///
/// `rewritten` is `(file, content)`: that file of `src` installs with `content` instead. It is
/// written before the rename, so a kill never leaves `dest` holding the source's text.
pub(crate) fn atomic_install_dir(
    src: &Path,
    dest: &Path,
    excluded_top_level: &[&str],
    rewritten: Option<(&str, &str)>,
) -> Result<(), MarsError> {
    install_through_temp(dest, |staged| {
        copy_dir_recursive(src, staged, src, &|relative| {
            is_excluded_top_level(relative, excluded_top_level)
        })?;
        match rewritten {
            Some((file, content)) => {
                atomic_write_preserving_permissions(&staged.join(file), content.as_bytes())
            }
            None => Ok(()),
        }
    })
}

/// Let `fill` write a fresh directory beside `dest`, then rename it into place. A failure names
/// the path in `dest` it was for.
fn install_through_temp(
    dest: &Path,
    fill: impl FnOnce(&Path) -> Result<(), MarsError>,
) -> Result<(), MarsError> {
    let parent = dest.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|error| MarsError::io("create directory", parent, error))?;
    let staged = tempfile::TempDir::new_in(parent)
        .map_err(|error| MarsError::io("write", dest, without_temp_name(error)))?;
    fill(staged.path()).map_err(|error| error.relocated(staged.path(), dest))?;
    install_prepared_temp_dir(staged, dest)
}

/// A temporary directory in the system's temp folder.
pub(crate) fn temp_dir() -> Result<tempfile::TempDir, MarsError> {
    temp_dir_in(&std::env::temp_dir())
}

pub(crate) fn temp_dir_in(parent: &Path) -> Result<tempfile::TempDir, MarsError> {
    tempfile::TempDir::new_in(parent).map_err(|error| {
        MarsError::io(
            "create a temporary directory in",
            parent,
            without_temp_name(error),
        )
    })
}

/// `tempfile` ends the OS error with ` at path "<the random name it tried>"`, which tells the
/// reader nothing, and gives no way to the error inside.
pub(crate) fn without_temp_name(error: std::io::Error) -> std::io::Error {
    let text = error.to_string();
    match text.split_once(" at path ") {
        Some((os_error, _)) => std::io::Error::new(error.kind(), os_error),
        None => error,
    }
}

/// [`fs::copy`] whose error names the side that failed, which the OS error does not say.
pub(crate) fn copy_file(src: &Path, dest: &Path) -> Result<(), MarsError> {
    fs::copy(src, dest)
        .map(|_| ())
        .map_err(|error| match fs::File::open(src) {
            Ok(_) => MarsError::io("write", dest, error),
            Err(unreadable) => MarsError::io("read", src, unreadable),
        })
}

/// Atomic directory copy projecting only entries accepted by `compiled.should_project(...)`
/// (or every entry when `compiled` is `None`). Used when copying hook/MCP/bootstrap directories
/// from `.mars/` into a linked target so neither ignored cache files nor unshipped additions leak.
pub(crate) fn atomic_install_dir_projected(
    src: &Path,
    dest: &Path,
    compiled: Option<&ignore::CompiledItemIgnore<'_>>,
    finish: impl FnOnce(&Path) -> Result<(), MarsError>,
) -> Result<(), MarsError> {
    install_through_temp(dest, |staged| {
        copy_dir_projected(src, staged, src, compiled)?;
        finish(staged)
    })
}

fn copy_dir_projected(
    src: &Path,
    dest: &Path,
    root: &Path,
    compiled: Option<&ignore::CompiledItemIgnore<'_>>,
) -> Result<(), MarsError> {
    for entry in fs::read_dir(src).map_err(|error| MarsError::io("read directory", src, error))? {
        let entry = entry.map_err(|error| MarsError::io("read directory", src, error))?;
        let file_type = entry
            .file_type()
            .map_err(|error| MarsError::io("inspect", &entry.path(), error))?;
        let src_path = entry.path();
        let dest_path = dest.join(entry.file_name());
        let rel_posix = ignore::rel_posix(root, &src_path);
        let dir_hint = ignore::is_dir_hint(&src_path, file_type);
        if let Some(filter) = compiled
            && !filter.should_project(&rel_posix, dir_hint)
        {
            continue;
        }
        if file_type.is_dir() {
            fs::create_dir_all(&dest_path)
                .map_err(|error| MarsError::io("create directory", &dest_path, error))?;
            copy_dir_projected(&src_path, &dest_path, root, compiled)?;
        } else {
            copy_file(&src_path, &dest_path)?;
            let metadata = fs::metadata(&src_path)
                .map_err(|error| MarsError::io("inspect", &src_path, error))?;
            let mode = crate::platform::fs::installed_mode(&metadata);
            crate::platform::fs::set_mode(&dest_path, mode)?;
        }
    }
    Ok(())
}

/// Where the directory at `dest` waits while another takes its place, or to be deleted. After a
/// kill it can be the only copy.
pub(crate) fn set_aside_path(dest: &Path) -> PathBuf {
    dest.with_file_name(format!(
        ".{}.old",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ))
}

/// Remove the directory at `dest` by setting it aside first, so a killed removal never leaves part
/// of it in place. Called again, it removes what is still set aside.
pub(crate) fn remove_dir_aside(dest: &Path) -> Result<(), MarsError> {
    let aside = set_aside_path(dest);
    if dest.symlink_metadata().is_ok() {
        crate::platform::fs::safe_remove(&aside)?;
        fs::rename(dest, &aside).map_err(|error| MarsError::io("remove", dest, error))?;
    }
    crate::platform::fs::safe_remove(&aside)
}

fn install_prepared_temp_dir(tmp_dir: tempfile::TempDir, dest: &Path) -> Result<(), MarsError> {
    if dest.exists() {
        let old_path = set_aside_path(dest);
        if old_path.exists() {
            fs::remove_dir_all(&old_path)
                .map_err(|error| MarsError::io("remove directory", &old_path, error))?;
        }
        fs::rename(dest, &old_path).map_err(|error| MarsError::io("replace", dest, error))?;
        if let Err(error) = fs::rename(tmp_dir.path(), dest) {
            let _ = fs::rename(&old_path, dest);
            return Err(MarsError::io("write", dest, error));
        }
    } else {
        fs::rename(tmp_dir.path(), dest).map_err(|error| MarsError::io("write", dest, error))?;
    }
    let _ = fs::remove_dir_all(set_aside_path(dest));
    // It is `dest` now; dropped before this, a failed install takes its temporary copy with it.
    let _ = tmp_dir.keep();

    Ok(())
}

fn copy_dir_recursive(
    src: &Path,
    dest: &Path,
    root: &Path,
    excluded: &impl Fn(&Path) -> bool,
) -> Result<(), MarsError> {
    for entry in fs::read_dir(src).map_err(|error| MarsError::io("read directory", src, error))? {
        let entry = entry.map_err(|error| MarsError::io("read directory", src, error))?;
        let file_type = entry
            .file_type()
            .map_err(|error| MarsError::io("inspect", &entry.path(), error))?;
        let src_path = entry.path();
        let dest_path = dest.join(entry.file_name());

        let rel_path = src_path
            .strip_prefix(root)
            .expect("copy traversal path should be under root");
        if excluded(rel_path) {
            continue;
        }
        if file_type.is_dir() {
            fs::create_dir_all(&dest_path)
                .map_err(|error| MarsError::io("create directory", &dest_path, error))?;
            copy_dir_recursive(&src_path, &dest_path, root, excluded)?;
        } else {
            copy_file(&src_path, &dest_path)?;
            // `fs::copy` carries the source's full mode; installs use Mars's one rule instead, so
            // a provided tree's digest (bytes plus executable bit) describes what landed.
            let metadata = fs::metadata(&src_path)
                .map_err(|error| MarsError::io("inspect", &src_path, error))?;
            let mode = crate::platform::fs::installed_mode(&metadata);
            crate::platform::fs::set_mode(&dest_path, mode)?;
        }
    }
    Ok(())
}

pub(crate) fn copy_dir_filtered(
    src: &Path,
    dest: &Path,
    excluded_paths: &[PathBuf],
) -> Result<(), MarsError> {
    fs::create_dir_all(dest).map_err(|error| MarsError::io("create directory", dest, error))?;
    copy_dir_recursive(src, dest, src, &|relative| {
        excluded_paths
            .iter()
            .any(|excluded| relative.starts_with(excluded))
    })
}

pub(crate) fn report_generated_tree(path: &Path, diag: &mut DiagnosticCollector) {
    let path = path.components().collect::<PathBuf>();
    diag.info_once(
        "generated-plugin-tree-skipped",
        format!(
            "skipping generated plugin tree at `{}` while reading authored package input",
            path.display()
        ),
    );
}

fn is_excluded_top_level(path: &Path, excluded_top_level: &[&str]) -> bool {
    let Some(first) = path.components().next().map(|c| c.as_os_str()) else {
        return false;
    };
    excluded_top_level.iter().any(|excluded| first == *excluded)
}

#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
pub fn clear_readonly(path: &Path) -> std::io::Result<()> {
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut perms = metadata.permissions();
        if perms.readonly() {
            perms.set_readonly(false);
            std::fs::set_permissions(path, perms)?;
        }
    }
    Ok(())
}

pub struct FileLock {
    _fd: fs::File,
}

impl FileLock {
    pub fn acquire(lock_path: &Path) -> Result<Self, MarsError> {
        let file = Self::open_lock_file(lock_path)?;
        platform::lock_exclusive(&file).map_err(|error| MarsError::io("lock", lock_path, error))?;
        Ok(FileLock { _fd: file })
    }

    /// `Ok(None)` means another holder has it. Every other failure is an error:
    /// a caller that reads a broken lock file as contention cannot tell the two
    /// apart and silently skips its work forever.
    pub fn try_acquire(lock_path: &Path) -> Result<Option<Self>, MarsError> {
        let file = Self::open_lock_file(lock_path)?;
        match platform::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(FileLock { _fd: file })),
            Err(error) if platform::is_lock_held(&error) => Ok(None),
            Err(source) => Err(MarsError::Io {
                operation: "lock".to_string(),
                path: lock_path.to_path_buf(),
                source,
            }),
        }
    }

    /// A reader that must not add the lock file to the project (a dry run) uses
    /// this to serialize only with an owner that already created it. `None`
    /// means no lock file existed, so no writer holds the resource.
    pub fn acquire_existing(lock_path: &Path) -> Result<Option<Self>, MarsError> {
        // Opened for writing (without create) because NFS emulates flock with
        // fcntl locks, which refuse an exclusive lock on a read-only handle.
        let file = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(lock_path)
        {
            Ok(file) => file,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(MarsError::Io {
                    operation: "open lock file".to_string(),
                    path: lock_path.to_path_buf(),
                    source,
                });
            }
        };
        platform::lock_exclusive(&file).map_err(|error| MarsError::io("lock", lock_path, error))?;
        Ok(Some(FileLock { _fd: file }))
    }

    fn open_lock_file(lock_path: &Path) -> Result<fs::File, MarsError> {
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| MarsError::io("create directory", parent, error))?;
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|error| MarsError::io("open lock file", lock_path, error))?;
        Ok(file)
    }
}

#[cfg(unix)]
mod platform {
    use std::fs;
    use std::os::unix::io::AsRawFd;

    pub fn lock_exclusive(file: &fs::File) -> std::io::Result<()> {
        // SAFETY: the file descriptor is valid while `file` is alive.
        let ret = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if ret != 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn try_lock_exclusive(file: &fs::File) -> std::io::Result<()> {
        // SAFETY: the file descriptor is valid while `file` is alive.
        let ret = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if ret != 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn is_lock_held(error: &std::io::Error) -> bool {
        error.raw_os_error() == Some(libc::EWOULDBLOCK)
    }
}

#[cfg(windows)]
mod platform {
    use std::fs;
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    };

    pub fn lock_exclusive(file: &fs::File) -> std::io::Result<()> {
        lock(file, LOCKFILE_EXCLUSIVE_LOCK)
    }

    pub fn try_lock_exclusive(file: &fs::File) -> std::io::Result<()> {
        lock(file, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)
    }

    pub fn is_lock_held(error: &std::io::Error) -> bool {
        error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32)
    }

    fn lock(file: &fs::File, flags: u32) -> std::io::Result<()> {
        let handle = file.as_raw_handle() as HANDLE;
        // SAFETY: zero-initialized OVERLAPPED is accepted by LockFileEx for
        // whole-file locks at offset 0.
        let mut overlapped = unsafe { std::mem::zeroed() };
        // SAFETY: handle is valid while `file` is alive and `overlapped` outlives the call.
        let ret = unsafe { LockFileEx(handle, flags, 0, !0, !0, &mut overlapped) };
        if ret == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn atomic_install_dir_excludes_top_level_entries() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src_dir");
        let dest = dir.path().join("dest_dir");

        fs::create_dir_all(src.join(".git")).unwrap();
        fs::create_dir_all(src.join("resources")).unwrap();
        fs::write(src.join("SKILL.md"), "skill").unwrap();
        fs::write(src.join("mars.toml"), "ignored").unwrap();
        fs::write(src.join("mars.curated.toml"), "ignored").unwrap();
        fs::write(src.join("mars.curated.local.toml"), "ignored").unwrap();
        fs::write(src.join(".gitignore"), "ignored").unwrap();
        fs::write(src.join(".git").join("config"), "ignored").unwrap();
        fs::write(src.join("resources").join("guide.md"), "kept").unwrap();

        atomic_install_dir(&src, &dest, FLAT_SKILL_EXCLUDED_TOP_LEVEL, None).unwrap();

        assert!(dest.join("SKILL.md").exists());
        assert!(dest.join("resources").join("guide.md").exists());
        assert!(!dest.join(".git").exists());
        assert!(!dest.join("mars.toml").exists());
        assert!(!dest.join("mars.curated.toml").exists());
        assert!(!dest.join("mars.curated.local.toml").exists());
        assert!(dest.join(".gitignore").exists());
    }
}
