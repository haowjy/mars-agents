//! The user's files in a hook or MCP server directory: those its recorded checksum does not cover,
//! such as a git-ignored `settings.local`. An update carries them into the new copy before it
//! swaps that in. A directory Mars would delete is moved to the save folder instead while it holds
//! one (`removal::judge`, [`to_carry`]).

use std::path::{Path, PathBuf};

use crate::conflict_saves::ConflictSaves;
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::fs::ignore::{CompiledItemIgnore, InstalledItemIgnore};
use crate::types::ContentHash;

/// Everything but directories in `dir` that `checksum` does not cover, relative to `dir`. `None`
/// when it does not cover Mars's files there either.
pub(crate) fn user_files(
    dir: &Path,
    item_ignore: Option<&InstalledItemIgnore>,
    checksum: &ContentHash,
) -> Result<Option<Vec<PathBuf>>, MarsError> {
    let Some(covered) = crate::hash::files_covered(dir, item_ignore, checksum) else {
        return Ok(None);
    };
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
    Ok(Some(files))
}

/// The user's files to [`carry`] when the package copy at `source`, which hashes to `installs`,
/// replaces `dest`, once a killed update's copy is put back and the name this one sets `dest` aside
/// under is free. A file with no place in the package copy is saved instead; `None` when that save
/// failed, and `dest` must stay as it is. A directory the checksum does not describe has none: it is
/// saved whole, or `--force` replaces it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn to_carry(
    source: &Path,
    dest: &Path,
    recorded: Option<&ContentHash>,
    installs: &ContentHash,
    item_ignore: Option<&InstalledItemIgnore>,
    target: &str,
    dest_rel: &str,
    saves: &ConflictSaves,
    diag: &mut DiagnosticCollector,
) -> Result<Option<Vec<PathBuf>>, MarsError> {
    let aside = crate::fs::set_aside_path(dest);
    let in_aside = recorded.map(|recorded| user_files(&aside, item_ignore, recorded));
    let mut dir = dest;
    if !crate::surface_ownership::target_dest_exists(dest) {
        if matches!(in_aside, Some(Ok(Some(_)))) {
            if saves.dry_run {
                dir = &aside;
            } else {
                std::fs::rename(&aside, dest)
                    .map_err(|error| MarsError::io("replace", dest, error))?;
            }
        }
    } else if matches!(in_aside, Some(Ok(Some(files))) if files.is_empty()) {
        if !saves.dry_run {
            crate::platform::fs::safe_remove(&aside)?;
        }
    } else if crate::surface_ownership::target_dest_exists(&aside) {
        let aside_rel = crate::fs::set_aside_path(Path::new(dest_rel));
        saves.take(target, aside_rel, &aside, diag)?;
    }
    let Some(files) = user_files(dir, item_ignore, recorded.unwrap_or(installs))? else {
        return Ok(Some(Vec::new()));
    };
    let package = match item_ignore {
        Some(meta) => CompiledItemIgnore::for_installed(meta, source),
        None => CompiledItemIgnore::for_disk_fallback(source),
    };
    let mut carried = Vec::new();
    for file in files {
        if has_place(source, &package, &file) {
            carried.push(file);
        } else if !saves.save_or_keep(
            target,
            Path::new(dest_rel).join(&file),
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
