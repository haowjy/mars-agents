//! The user's edited copy of an installed item, saved before Mars replaces or removes it.
//!
//! One sync saves into one folder, `<store>/conflicts/<YYYYMMDDTHHMMSSZ>[-N]/<target>/<path>`,
//! made on its first save; the newest [`KEPT_FOLDERS`] stay. Two places know an edit is about to
//! go, and each saves it first and goes ahead only when the save succeeds: `sync::apply_plan` for
//! the `.mars` plan's edited `Overwrite` and `Remove`, and `TargetAction::ReplaceEdit` for every
//! target copy (`target_sync::approve`, native agents).

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::diagnostic::{DiagnosticCollector, ItemGroup};
use crate::error::MarsError;
use crate::layout::Layout;
use crate::platform::fs as fs_ops;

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
}

pub(crate) struct ConflictSaves {
    /// `<store>/conflicts`.
    root: PathBuf,
    /// `root` as a message names it, with a trailing `/`.
    label: String,
    dry_run: bool,
    /// This sync's folder and its label, made on the first save.
    folder: OnceCell<(PathBuf, String)>,
}

impl ConflictSaves {
    pub(crate) fn new(layout: &Layout, dry_run: bool) -> Self {
        Self {
            root: layout.store().join(CONFLICTS_DIR),
            label: format!("{}{CONFLICTS_DIR}/", layout.store_label()),
            dry_run,
            folder: OnceCell::new(),
        }
    }

    /// Save `path`, the user's edit of `dest_rel` in `target`, before `loss` happens to it, and
    /// say so in one line per target. A dry run saves nothing and says it would. On an error the
    /// caller must leave `path` as it is.
    pub(crate) fn save(
        &self,
        target: &str,
        dest_rel: &str,
        path: &Path,
        loss: Loss,
        diag: &mut DiagnosticCollector,
    ) -> Result<(), MarsError> {
        let code = match loss {
            Loss::Replaced => "conflict-overwrite",
            Loss::Removed => "conflict-removed",
        };
        let item = format!("`{dest_rel}`");
        if self.dry_run {
            let describe = match loss {
                Loss::Replaced => describe_replace_preview,
                Loss::Removed => describe_remove_preview,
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
        let saved_in = self.copy(target, dest_rel, path)?;
        let describe = match loss {
            Loss::Replaced => describe_replaced,
            Loss::Removed => describe_removed,
        };
        diag.warn_each(
            ItemGroup {
                code,
                // The folder names the target: the describe reads it back.
                subject: &saved_in,
                describe,
            },
            item,
        );
        Ok(())
    }

    /// [`Self::save`] for an item a failed save leaves as it is, saying so: whether to go ahead.
    pub(crate) fn save_or_keep(
        &self,
        target: &str,
        dest_rel: &str,
        path: &Path,
        diag: &mut DiagnosticCollector,
    ) -> bool {
        let Err(error) = self.save(target, dest_rel, path, Loss::Replaced, diag) else {
            return true;
        };
        diag.warn(
            "conflict-save-failed",
            format!(
                "target `{target}` item `{dest_rel}` has local modifications, and saving them to \
                 {} failed: {error}. Mars left your copy as it is; once that folder is writable, \
                 `{}` saves it and updates the item",
                self.label,
                crate::layout::root_cmd("sync --force"),
            ),
        );
        false
    }

    /// Copy `path` to `<folder>/<target>/<dest_rel>`; the folder's label for this target.
    fn copy(&self, target: &str, dest_rel: &str, path: &Path) -> Result<String, MarsError> {
        let (folder, name) = self.folder()?;
        let dest = folder.join(target).join(dest_rel);
        if path.is_dir() {
            fs_ops::atomic_copy_dir(path, &dest)?;
        } else {
            let parent = dest.parent().unwrap_or(folder);
            std::fs::create_dir_all(parent)
                .map_err(|error| MarsError::io("create", parent, error))?;
            fs_ops::atomic_copy_file(path, &dest)?;
        }
        Ok(format!("{}{name}/{target}/", self.label))
    }

    fn folder(&self) -> Result<&(PathBuf, String), MarsError> {
        if let Some(folder) = self.folder.get() {
            return Ok(folder);
        }
        std::fs::create_dir_all(&self.root)
            .map_err(|error| MarsError::io("create", &self.root, error))?;
        let stamp = utc_stamp(SystemTime::now());
        let mut n = 0;
        let (path, name) = loop {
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
        prune(&self.root);
        Ok(self.folder.get_or_init(|| (path, name)))
    }
}

/// Remove all but the newest [`KEPT_FOLDERS`] saved folders. Best-effort: a folder that will not
/// go stays until the next save tries again.
fn prune(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut folders: Vec<((String, u32), PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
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
    let surplus = folders.len().saturating_sub(KEPT_FOLDERS);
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

/// The target a saved folder's label names: its last component.
fn saved_target(saved_in: &str) -> &str {
    saved_in
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(saved_in)
}

fn describe_replaced(saved_in: &str, count: usize, names: &str) -> String {
    format!(
        "target `{}` has {count} {} with local modifications — overwriting with upstream: {names}. \
         Your edited copy is saved in {saved_in}; lasting changes belong in `.mars-src/`",
        saved_target(saved_in),
        items(count),
    )
}

fn describe_removed(saved_in: &str, count: usize, names: &str) -> String {
    format!(
        "target `{}` had {count} {} with local modifications that their package no longer ships, \
         removed: {names}. Your edited copy is saved in {saved_in}; lasting changes belong in \
         `.mars-src/`",
        saved_target(saved_in),
        items(count),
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
