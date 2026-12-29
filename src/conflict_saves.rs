//! What Mars replaces or removes and is not only its own: an edited item is copied here first, and
//! a hook or MCP server directory with files of the user's in it is moved here.
//!
//! One sync saves into one folder, `<store>/conflicts/<YYYYMMDDTHHMMSSZ>[-N]/<target>/<path>`,
//! made on its first save; the newest [`KEPT_FOLDERS`] stay. Two places know an edit is about to
//! go, and each saves it first and goes ahead only when the save succeeds: `sync::apply_plan` for
//! the `.mars` plan's edited `Overwrite` and `Remove`, and `TargetAction::ReplaceEdit` for every
//! target copy (`target_sync::approve`, native agents).
//!
//! The saved item is the user's, so the copy never follows a symlink or opens anything but a
//! regular file: a symlink is saved as a symlink (skipped where the OS needs privileges to make
//! one), and a FIFO, socket or device inside a directory is skipped.

use std::cell::{Cell, RefCell};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::diagnostic::{DiagnosticCollector, ItemGroup};
use crate::error::MarsError;
use crate::layout::Layout;

/// How many saved folders `<store>/conflicts/` keeps; a sync that saves prunes the older ones.
const KEPT_FOLDERS: usize = 10;
const CONFLICTS_DIR: &str = "conflicts";

/// What Mars is about to do to an edited item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Loss {
    /// A package update replaces it (`--force` too).
    Replaced,
    /// Its package dropped it from `.mars`.
    Removed,
    /// A hook or MCP server directory that holds more than Mars installed is moved into the save
    /// folder ([`ConflictSaves::take`]).
    Moved,
}

/// How an item got into the save folder. Only a copy leaves the original in place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stored {
    Renamed,
    Copied,
}

pub(crate) struct ConflictSaves {
    /// `<store>/conflicts`.
    root: PathBuf,
    /// `root` as a message names it, with a trailing `/`.
    label: String,
    pub(crate) dry_run: bool,
    /// This sync's folder and its name, made on the first save and dropped again when that save
    /// fails.
    folder: RefCell<Option<(PathBuf, String)>>,
    /// Whether a save into `folder` succeeded: the older folders are pruned once, after the first.
    saved: Cell<bool>,
}

impl ConflictSaves {
    pub(crate) fn new(layout: &Layout, dry_run: bool) -> Self {
        Self {
            root: layout.store().join(CONFLICTS_DIR),
            label: format!("{}{CONFLICTS_DIR}/", layout.store_label()),
            dry_run,
            folder: RefCell::new(None),
            saved: Cell::new(false),
        }
    }

    /// Remove the directory at `path`, `dest_rel` in `target`, by moving it into the save folder,
    /// so there is no moment when it is gone and not saved. On an error it is still there.
    pub(crate) fn take(
        &self,
        target: &str,
        dest_rel: impl AsRef<Path>,
        path: &Path,
        diag: &mut DiagnosticCollector,
    ) -> Result<(), MarsError> {
        self.save(target, dest_rel, path, Loss::Moved, diag)
            .map_err(|error| MarsError::io("move", path, std::io::Error::other(error.to_string())))
    }

    /// Save `path`, the user's edit of `dest_rel` in `target`, before `loss` happens to it, and
    /// say so in one line per target. A dry run saves nothing and says it would. On an error the
    /// caller must leave `path` as it is.
    pub(crate) fn save(
        &self,
        target: &str,
        dest_rel: impl AsRef<Path>,
        path: &Path,
        loss: Loss,
        diag: &mut DiagnosticCollector,
    ) -> Result<(), MarsError> {
        let code = match loss {
            Loss::Replaced => "conflict-overwrite",
            Loss::Removed | Loss::Moved => "conflict-removed",
        };
        let dest_rel = dest_rel.as_ref();
        let item = format!("`{}`", crate::fs::ignore::slash_relative(dest_rel));
        if self.dry_run {
            let describe = match loss {
                Loss::Replaced => describe_replace_preview,
                Loss::Removed => describe_remove_preview,
                Loss::Moved => describe_move_preview,
            };
            diag.warn_each(
                ItemGroup {
                    code,
                    subject: target,
                    describe,
                },
                item,
            );
            return Ok(());
        }
        let (saved_in, stored) = self.store(target, dest_rel, path, loss)?;
        let describe = match loss {
            Loss::Replaced => describe_replaced,
            Loss::Removed => describe_removed,
            Loss::Moved => describe_moved,
        };
        diag.warn_each(
            ItemGroup {
                code,
                subject: &format!("{target}{SUBJECT_SEPARATOR}{saved_in}"),
                describe,
            },
            item,
        );
        // After a rename, whatever is at `path` was put there since and is not saved.
        if loss == Loss::Moved && stored == Stored::Copied {
            crate::platform::fs::safe_remove(path)?;
        }
        Ok(())
    }

    /// [`Self::save`] for an item a failed save leaves as it is, saying so: whether to go ahead.
    pub(crate) fn save_or_keep(
        &self,
        target: &str,
        dest_rel: impl AsRef<Path>,
        path: &Path,
        diag: &mut DiagnosticCollector,
    ) -> bool {
        let dest_rel = dest_rel.as_ref();
        let Err(error) = self.save(target, dest_rel, path, Loss::Replaced, diag) else {
            return true;
        };
        diag.error(
            "conflict-save-failed",
            format!(
                "target `{target}` item `{}` has local modifications, and saving them to \
                 {} failed: {error}. Mars left your copy as it is; once the save can succeed, \
                 `{}` saves it and updates the item",
                crate::fs::ignore::slash_relative(dest_rel),
                self.label,
                crate::layout::root_cmd("sync --force"),
            ),
        );
        false
    }

    /// Copy or move `path` to `<folder>/<target>/<dest_rel>`, `target` as one [`folder_name`]; the
    /// folder's label for this target, and which of the two it was.
    fn store(
        &self,
        target: &str,
        dest_rel: &Path,
        path: &Path,
        loss: Loss,
    ) -> Result<(String, Stored), MarsError> {
        let mut rel = PathBuf::from(folder_name(target));
        for part in dest_rel.components() {
            let Component::Normal(part) = part else {
                let error = std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("not a path inside target `{target}`"),
                );
                return Err(MarsError::io("save", path, error));
            };
            rel.push(part);
        }
        let (folder, name) = self.folder()?;
        match stash(path, &folder, &rel, loss == Loss::Moved) {
            Ok(stored) => {
                if !self.saved.replace(true) {
                    prune(&self.root, &folder);
                }
                let saved_in = format!("{}{name}/{}/", self.label, folder_name(target));
                Ok((saved_in, stored))
            }
            Err(error) => {
                if !self.saved.get() {
                    // Nothing else is in a folder whose first save failed.
                    let _ = std::fs::remove_dir_all(&folder);
                    self.folder.replace(None);
                }
                Err(error)
            }
        }
    }

    fn folder(&self) -> Result<(PathBuf, String), MarsError> {
        if let Some(folder) = self.folder.borrow().as_ref() {
            return Ok(folder.clone());
        }
        std::fs::create_dir_all(&self.root)
            .map_err(|error| MarsError::io("create", &self.root, error))?;
        let stamp = utc_stamp(SystemTime::now());
        let mut n = 0;
        let folder = loop {
            let name = match n {
                0 => stamp.clone(),
                n => format!("{stamp}-{n}"),
            };
            let path = self.root.join(&name);
            match std::fs::create_dir(&path) {
                Ok(()) => break (path, name),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                Err(error) => return Err(MarsError::io("create", &path, error)),
            }
        };
        self.folder.replace(Some(folder.clone()));
        Ok(folder)
    }
}

/// `target` as one file name: bytes outside `[A-Za-z0-9._-]` percent-encoded, and the dots too
/// when the name is all dots, so `/abs`, `../up` and `a/b` each stay one folder under the stamp.
fn folder_name(target: &str) -> String {
    let all_dots = target.bytes().all(|b| b == b'.');
    let mut name = String::with_capacity(target.len());
    for byte in target.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'_' | b'-')
            || (byte == b'.' && !all_dots)
        {
            name.push(char::from(byte));
        } else {
            name.push_str(&format!("%{byte:02X}"));
        }
    }
    name
}

/// Copy the item at `source` to `folder/rel` through a staging directory in `folder`, so a save
/// killed part way leaves no half-copied item at `rel`. With `rename` it is renamed there instead
/// when both are on one file system.
fn stash(source: &Path, folder: &Path, rel: &Path, rename: bool) -> Result<Stored, MarsError> {
    let dest = folder.join(rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|error| MarsError::io("create", parent, error))?;
    }
    if rename {
        match std::fs::rename(source, &dest) {
            Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
            renamed => {
                return renamed
                    .map(|()| Stored::Renamed)
                    .map_err(|error| MarsError::io("write", &dest, error));
            }
        }
    }
    let staging = crate::fs::temp_dir_in(folder)?;
    let staged = staging.path().join("item");
    if !copy_entry(source, &staged).map_err(|error| error.relocated(&staged, &dest))? {
        let error = std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a file, directory or symlink",
        );
        return Err(MarsError::io("save", source, error));
    }
    std::fs::rename(&staged, &dest)
        .map(|()| Stored::Copied)
        .map_err(|error| MarsError::io("save", &dest, error))
}

/// Copy `source` to `dest` without following symlinks: directories recursed, regular files
/// streamed, symlinks made again as symlinks. Whether anything was copied: a FIFO, socket or
/// device is skipped, because opening one can block.
pub(crate) fn copy_entry(source: &Path, dest: &Path) -> Result<bool, MarsError> {
    let file_type = std::fs::symlink_metadata(source)
        .map_err(|error| MarsError::io("inspect", source, error))?
        .file_type();
    if file_type.is_dir() {
        std::fs::create_dir(dest).map_err(|error| MarsError::io("create", dest, error))?;
        let entries =
            std::fs::read_dir(source).map_err(|error| MarsError::io("read", source, error))?;
        for entry in entries {
            let entry = entry.map_err(|error| MarsError::io("read", source, error))?;
            copy_entry(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(true)
    } else if file_type.is_file() {
        crate::fs::copy_file(source, dest)?;
        Ok(true)
    } else if file_type.is_symlink() {
        copy_symlink(source, dest)
    } else {
        Ok(false)
    }
}

#[cfg(unix)]
fn copy_symlink(source: &Path, dest: &Path) -> Result<bool, MarsError> {
    let link = std::fs::read_link(source).map_err(|error| MarsError::io("read", source, error))?;
    std::os::unix::fs::symlink(link, dest)
        .map_err(|error| MarsError::io("create symlink", dest, error))?;
    Ok(true)
}

/// Windows needs a privilege to make a symlink, so a save skips one rather than fail on it.
#[cfg(not(unix))]
fn copy_symlink(_source: &Path, _dest: &Path) -> Result<bool, MarsError> {
    Ok(false)
}

/// Remove all but `current` and the newest [`KEPT_FOLDERS`]` - 1` other saved folders.
/// `current` is never a candidate: folders named by a clock that ran ahead would otherwise sort
/// after it and delete the copy this sync just saved. Best-effort: a folder that will not go
/// stays until the next save tries again.
fn prune(root: &Path, current: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut folders: Vec<((String, u32), PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            if entry.path() == current {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            let key = folder_order(&name)?;
            entry
                .file_type()
                .ok()?
                .is_dir()
                .then(|| (key, entry.path()))
        })
        .collect();
    folders.sort();
    let surplus = folders.len().saturating_sub(KEPT_FOLDERS - 1);
    for (_, path) in folders.into_iter().take(surplus) {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// The order of a folder [`ConflictSaves`] names, `None` for any other name: by time, then by
/// the `-N` of a folder made in the same second (`-10` after `-9`).
fn folder_order(name: &str) -> Option<(String, u32)> {
    let (stamp, n) = match name.split_once('-') {
        Some((stamp, n)) => (stamp, n.parse().ok().filter(|n| *n > 0)?),
        None => (name, 0),
    };
    let well_formed = stamp.len() == 16
        && stamp.as_bytes()[8] == b'T'
        && stamp.ends_with('Z')
        && stamp[..8].bytes().all(|b| b.is_ascii_digit())
        && stamp[9..15].bytes().all(|b| b.is_ascii_digit());
    well_formed.then(|| (stamp.to_string(), n))
}

/// `now` in UTC as `YYYYMMDDTHHMMSSZ`: sortable, with no `:` for file systems that refuse it.
fn utc_stamp(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, time) = (secs / 86_400, secs % 86_400);
    // Days to a civil date (Howard Hinnant's `civil_from_days`), for days since 1970.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        time / 3_600,
        time % 3_600 / 60,
        time % 60
    )
}

fn items(count: usize) -> &'static str {
    if count == 1 { "item" } else { "items" }
}

/// Joins the target and its saved folder's label in a saved item's group subject. The label never
/// holds it (it encodes the target), so the last one splits the two.
const SUBJECT_SEPARATOR: char = '\0';

/// A saved item's group subject: its target and the folder it was saved in.
fn saved_subject(subject: &str) -> (&str, &str) {
    subject
        .rsplit_once(SUBJECT_SEPARATOR)
        .unwrap_or((subject, subject))
}

fn describe_replaced(subject: &str, count: usize, names: &str) -> String {
    let (target, saved_in) = saved_subject(subject);
    format!(
        "target `{}` has {count} {} with local modifications — overwriting with upstream: {names}. \
         Your edited copy is saved in {saved_in}; lasting changes belong in `.mars-src/`",
        target,
        items(count),
    )
}

fn describe_removed(subject: &str, count: usize, names: &str) -> String {
    let (target, saved_in) = saved_subject(subject);
    format!(
        "target `{}` had {count} {} with local modifications that their package no longer ships, \
         removed: {names}. Your edited copy is saved in {saved_in}; lasting changes belong in \
         `.mars-src/`",
        target,
        items(count),
    )
}

fn describe_moved(subject: &str, count: usize, names: &str) -> String {
    let (target, saved_in) = saved_subject(subject);
    let it = if count == 1 { "it" } else { "they" };
    format!(
        "target `{target}`: moved {names} to {saved_in} instead of deleting, because {it} may hold \
         files of yours"
    )
}

fn describe_move_preview(target: &str, count: usize, names: &str) -> String {
    let it = if count == 1 { "it" } else { "they" };
    format!(
        "target `{target}`: sync moves {names} to {}{CONFLICTS_DIR}/ instead of deleting, because \
         {it} may hold files of yours",
        crate::layout::store_label(),
    )
}

fn describe_replace_preview(target: &str, count: usize, names: &str) -> String {
    format!(
        "target `{target}` has {count} {} with local modifications that sync overwrites with \
         upstream: {names}. It saves your edited copy in {}{CONFLICTS_DIR}/ first; lasting changes \
         belong in `.mars-src/`",
        items(count),
        crate::layout::store_label(),
    )
}

fn describe_remove_preview(target: &str, count: usize, names: &str) -> String {
    format!(
        "target `{target}` has {count} {} with local modifications that their package no longer \
         ships, which sync removes: {names}. It saves your edited copy in {}{CONFLICTS_DIR}/ \
         first; lasting changes belong in `.mars-src/`",
        items(count),
        crate::layout::store_label(),
    )
}
