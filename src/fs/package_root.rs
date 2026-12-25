//! The one way Mars reads a package's own files: every path is resolved here and refused when it
//! leaves the package, so what a package may contain does not depend on which reader met it.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::ignore;
use super::{TreeIgnoreFilter, report_generated_tree};
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;

/// A package's folder and the name its errors give it.
///
/// A link may point anywhere inside the folder, absolute or relative, to a file or a folder.
#[derive(Debug)]
pub(crate) struct PackageRoot {
    package: String,
    root: PathBuf,
    canonical: PathBuf,
    /// Opens files below `canonical` without ever leaving it, so a link swapped in after
    /// [`Self::resolve`] is refused by the open itself.
    dir: cap_std::fs::Dir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackageEntryKind {
    Directory,
    File,
}

/// One entry of [`PackageRoot::walk`], `relative` to the folder walked. Read `source` with
/// [`PackageRoot::read`] or [`PackageRoot::copy`].
#[derive(Debug)]
pub(crate) struct PackageEntry {
    pub source: PathBuf,
    pub relative: PathBuf,
    pub kind: PackageEntryKind,
}

/// Which of a package's files a walk leaves out: paths are judged as `prefix/relative`.
pub(crate) struct WalkFilter<'a> {
    pub rules: &'a TreeIgnoreFilter,
    pub prefix: &'a str,
    pub scope: Option<&'a str>,
}

impl PackageRoot {
    pub(crate) fn open(root: &Path, package: &str) -> Result<Self, MarsError> {
        let error = |source| MarsError::io("resolve package root", root, source);
        let canonical = dunce::canonicalize(root).map_err(error)?;
        let dir = cap_std::fs::Dir::open_ambient_dir(&canonical, cap_std::ambient_authority())
            .map_err(error)?;
        Ok(Self {
            package: package.to_owned(),
            root: root.to_path_buf(),
            canonical,
            dir,
        })
    }

    /// The package's folder with every link resolved.
    pub(crate) fn canonical(&self) -> &Path {
        &self.canonical
    }

    /// Where `path` really is, refused outside the package.
    pub(crate) fn resolve(&self, path: &Path) -> Result<PathBuf, MarsError> {
        let resolved = dunce::canonicalize(path)
            .map_err(|source| MarsError::io("resolve package entry", path, source))?;
        if resolved.starts_with(&self.canonical) {
            return Ok(resolved);
        }
        Err(self.refused(
            path,
            &format!(
                "links to `{}`, outside the package. A package can only use files inside its own folder: replace the link with a copy of the file, or remove it",
                resolved.display()
            ),
        ))
    }

    fn open_file(&self, path: &Path) -> Result<fs::File, MarsError> {
        let resolved = self.resolve(path)?;
        let error = |source| MarsError::io("read package file", path, source);
        let relative = resolved
            .strip_prefix(&self.canonical)
            .expect("a resolved path is inside the package");
        // Before the open, which would block on a FIFO.
        if !self.dir.metadata(relative).map_err(error)?.is_file() {
            return Err(self.refused(path, "is not a regular file"));
        }
        Ok(self.dir.open(relative).map_err(error)?.into_std())
    }

    pub(crate) fn read(&self, path: &Path) -> Result<Vec<u8>, MarsError> {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut self.open_file(path)?, &mut bytes)
            .map_err(|source| MarsError::io("read package file", path, source))?;
        Ok(bytes)
    }

    pub(crate) fn read_to_string(&self, path: &Path) -> Result<String, MarsError> {
        String::from_utf8(self.read(path)?).map_err(|error| {
            MarsError::io(
                "read package file",
                path,
                std::io::Error::new(std::io::ErrorKind::InvalidData, error),
            )
        })
    }

    /// Copy the file at `path` to `output`, permissions included, making the folders above it.
    pub(crate) fn copy(&self, path: &Path, output: &Path) -> Result<(), MarsError> {
        let mut source = self.open_file(path)?;
        let copied = (|| {
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = fs::File::create(output)?;
            std::io::copy(&mut source, &mut file)?;
            file.set_permissions(source.metadata()?.permissions())
        })();
        copied.map_err(|source| MarsError::io("copy package file", path, source))
    }

    /// Every file and folder below `folder`, through links, leaving out what `filter` excludes and
    /// any generated plugin tree.
    pub(crate) fn walk(
        &self,
        folder: &Path,
        filter: &WalkFilter<'_>,
        diag: &mut DiagnosticCollector,
    ) -> Result<Vec<PackageEntry>, MarsError> {
        let resolved = self.resolve(folder)?;
        let mut entries = Vec::new();
        if crate::plugin_metadata::has_valid_plugin_sentinel(&resolved) {
            report_generated_tree(folder, diag);
            return Ok(entries);
        }
        let mut ancestors = HashSet::from([resolved.clone()]);
        self.walk_below(
            folder,
            &resolved,
            Path::new(""),
            filter,
            diag,
            &mut ancestors,
            &mut entries,
        )?;
        Ok(entries)
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_below(
        &self,
        folder: &Path,
        actual_dir: &Path,
        relative_dir: &Path,
        filter: &WalkFilter<'_>,
        diag: &mut DiagnosticCollector,
        ancestors: &mut HashSet<PathBuf>,
        entries: &mut Vec<PackageEntry>,
    ) -> Result<(), MarsError> {
        let list =
            |source| MarsError::io("list package folder", &folder.join(relative_dir), source);
        let mut children = fs::read_dir(actual_dir)
            .and_then(|children| children.collect::<Result<Vec<_>, _>>())
            .map_err(list)?;
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let relative = relative_dir.join(child.file_name());
            let path = folder.join(&relative);
            let file_type = child.file_type().map_err(list)?;
            let judged = if filter.prefix.is_empty() {
                ignore::slash_relative(&relative)
            } else {
                format!("{}/{}", filter.prefix, ignore::slash_relative(&relative))
            };
            let is_dir_hint = ignore::is_dir_hint(&child.path(), file_type);
            if filter.rules.is_excluded(&judged, is_dir_hint, filter.scope) {
                continue;
            }

            let source = match self.resolve(&path) {
                Err(MarsError::Io { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound && file_type.is_symlink() =>
                {
                    return Err(self.refused(&path, "links to something that does not exist"));
                }
                resolved => resolved?,
            };
            let metadata = fs::metadata(&source)
                .map_err(|error| MarsError::io("inspect package entry", &path, error))?;
            if metadata.is_dir() {
                if crate::plugin_metadata::has_valid_plugin_sentinel(&source) {
                    report_generated_tree(&path, diag);
                    continue;
                }
                if !ancestors.insert(source.clone()) {
                    return Err(self.refused(&path, "links to a folder that contains it"));
                }
                entries.push(PackageEntry {
                    source: source.clone(),
                    relative: relative.clone(),
                    kind: PackageEntryKind::Directory,
                });
                self.walk_below(folder, &source, &relative, filter, diag, ancestors, entries)?;
                ancestors.remove(&source);
            } else if metadata.is_file() {
                entries.push(PackageEntry {
                    source,
                    relative,
                    kind: PackageEntryKind::File,
                });
            } else {
                return Err(self.refused(&path, "is not a regular file or a folder"));
            }
        }
        Ok(())
    }

    fn refused(&self, path: &Path, reason: &str) -> MarsError {
        let relative = path
            .strip_prefix(&self.root)
            .or_else(|_| path.strip_prefix(&self.canonical))
            .unwrap_or(path);
        MarsError::InvalidRequest {
            message: format!(
                "package `{}`: `{}` {reason}",
                self.package,
                relative.display()
            ),
        }
    }
}
