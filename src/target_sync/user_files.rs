//! The user's files in a hook or MCP server directory: those its recorded checksum does not cover,
//! such as a git-ignored `settings.local`. Mars replaces the directory whole, so an update carries
//! them into the new copy before the swap; a removal deletes only the covered files
//! (`removal::judge`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::conflict_saves::ConflictSaves;
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::fs::ignore::{CompiledItemIgnore, InstalledItemIgnore};
use crate::types::ContentHash;

/// Everything but directories in `dir` outside `covered`, relative to `dir`.
pub(crate) fn uncovered(dir: &Path, covered: &BTreeSet<String>) -> Result<Vec<PathBuf>, MarsError> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(dir) {
        let entry = entry.map_err(|error| MarsError::io("read directory", dir, error.into()))?;
        let is_covered = crate::hash::portable_relative(dir, entry.path())
            .is_some_and(|path| covered.contains(&path));
        if !entry.file_type().is_dir() && !is_covered {
            let relative = entry.path().strip_prefix(dir);
            files.push(relative.expect("walked from `dir`").to_path_buf());
        }
    }
    Ok(files)
}

/// The user's files to [`carry`] when the package copy at `source` replaces `dest`, whose own files
/// `checksum` covers. One with no place in the package copy is saved instead; `None` when that save
/// failed, and `dest` must stay as it is. A directory `checksum` does not describe has none:
/// it is saved whole, or `--force` replaces it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn to_carry(
    source: &Path,
    dest: &Path,
    checksum: &ContentHash,
    item_ignore: Option<&InstalledItemIgnore>,
    target: &str,
    dest_rel: &str,
    saves: &ConflictSaves,
    diag: &mut DiagnosticCollector,
) -> Result<Option<Vec<PathBuf>>, MarsError> {
    let dir = if crate::surface_ownership::target_dest_exists(dest) {
        dest.to_path_buf()
    } else {
        crate::fs::set_aside_path(dest)
    };
    let Some(covered) = crate::hash::files_covered(&dir, item_ignore, Some(checksum)) else {
        return Ok(Some(Vec::new()));
    };
    let package = match item_ignore {
        Some(meta) => CompiledItemIgnore::for_installed(meta, source),
        None => CompiledItemIgnore::for_disk_fallback(source),
    };
    let mut carried = Vec::new();
    for file in uncovered(&dir, &covered)? {
        if has_place(source, &package, &file) {
            carried.push(file);
        } else if !saves.save_or_keep(
            target,
            &format!("{dest_rel}/{}", file.display()),
            &dir.join(&file),
            diag,
        ) {
            return Ok(None);
        }
    }
    Ok(Some(carried))
}

/// Whether `file` has a place in the package copy at `source`: ignored there, so it does not make
/// the directory look edited, which would unregister the hook, and nothing of the package's in the way.
fn has_place(source: &Path, package: &CompiledItemIgnore<'_>, file: &Path) -> bool {
    let relative = crate::fs::ignore::rel_posix(source, &source.join(file));
    package.is_ignored(&relative, false)
        && file.ancestors().all(|path| {
            source
                .join(path)
                .symlink_metadata()
                .map_or(true, |metadata| path != file && metadata.is_dir())
        })
}

/// Put `files` of `dest` into `staged`, the copy about to replace it. A hard link keeps the mode, a
/// symlink and a file some process holds open as they are, and a large `node_modules` cheap.
pub(crate) fn carry(files: &[PathBuf], dest: &Path, staged: &Path) -> Result<(), MarsError> {
    for file in files {
        let (from, to) = (dest.join(file), staged.join(file));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| MarsError::io("create directory", parent, error))?;
        }
        if std::fs::hard_link(&from, &to).is_err() {
            crate::conflict_saves::copy_entry(&from, &to)?;
        }
    }
    Ok(())
}
