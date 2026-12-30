//! Filesystem adapter for crate-owned package preparation.
//!
//! The schema crate owns classification, definition selection, normalization and
//! strict reading. This module supplies lazy authored-tree IO and maps the pure
//! result onto binary diagnostics and materialization.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use mars_schema::dialect::Dialect;
use mars_schema::prepare::{Classification, PrepareContext, Prepared};
use mars_schema::tree::TreeSource;

use crate::diagnostic::{DiagnosticCollector, Owner};
use crate::error::MarsError;
use crate::fs::PackageRoot;

/// Lazy, package-confined filesystem implementation of `TreeSource`.
///
/// IO/policy failures are latched because the host-independent trait deliberately
/// has no error type. Callers must take the error immediately after `prepare`.
pub(crate) struct DiskTreeSource {
    root: PathBuf,
    package: PackageRoot,
    filter: RefCell<Option<crate::fs::TreeIgnoreFilter>>,
    /// Preserve gitignored items directly under `.mars-src/` (personal local agents/skills).
    preserve_local_src: bool,
    /// True when `root` itself is `.mars-src` (`PrepareContext::AuthoredLocal`).
    root_is_local_src: bool,
    /// Each path already found inside the package: preparing asks for the same file many times, and
    /// resolving it reads every component of its path. Only for asking what is there: contents
    /// come from [`PackageRoot::read`], which resolves again and cannot leave the package.
    found: RefCell<HashMap<PathBuf, Found>>,
    /// Each link met whose target does not exist, by package path: it is read as no file.
    broken_links: RefCell<BTreeSet<String>>,
    error: RefCell<Option<MarsError>>,
}

/// What a package path names, links followed.
#[derive(Clone)]
struct Found {
    /// Where it really is, inside the package.
    actual: PathBuf,
    kind: fs::FileType,
}

impl DiskTreeSource {
    /// `package` is the name its errors give the package.
    pub(crate) fn new(root: &Path, package: &str) -> Result<Self, MarsError> {
        Self::with_options(root, package, None, false, false)
    }

    pub(crate) fn new_for_context(root: &Path, context: PrepareContext) -> Result<Self, MarsError> {
        let preserve_local_src = matches!(
            context,
            PrepareContext::Project | PrepareContext::AuthoredLocal
        );
        let root_is_local_src = matches!(context, PrepareContext::AuthoredLocal);
        Self::with_options(
            root,
            &root.display().to_string(),
            None,
            preserve_local_src,
            root_is_local_src,
        )
    }

    pub(crate) fn new_clean_export(root: &Path, package: &str) -> Result<Self, MarsError> {
        Self::with_options(
            root,
            package,
            Some(crate::fs::TreeIgnoreFilter::clean_export()),
            false,
            false,
        )
    }

    fn with_options(
        root: &Path,
        package: &str,
        filter: Option<crate::fs::TreeIgnoreFilter>,
        preserve_local_src: bool,
        root_is_local_src: bool,
    ) -> Result<Self, MarsError> {
        Ok(Self {
            root: root.to_path_buf(),
            package: PackageRoot::open(root, package)?,
            filter: RefCell::new(filter),
            preserve_local_src,
            root_is_local_src,
            found: RefCell::default(),
            broken_links: RefCell::default(),
            error: RefCell::new(None),
        })
    }

    /// Whether the `.gitignore` filter excludes `entry_name` inside `actual_dir`.
    fn is_entry_excluded(
        &self,
        skill_dir: Option<&Path>,
        actual_dir: &Path,
        entry_name: &std::ffi::OsStr,
        is_dir: bool,
    ) -> bool {
        let Ok(dir_rel) = actual_dir.strip_prefix(self.package.canonical()) else {
            return false;
        };
        let entry_rel = crate::fs::ignore::slash_relative(&dir_rel.join(entry_name));
        let scope_root = match skill_dir {
            Some(skill_dir) => {
                let Ok(skill_rel) = skill_dir.strip_prefix(self.package.canonical()) else {
                    return false;
                };
                Some(crate::fs::ignore::slash_relative(skill_rel))
            }
            None => {
                if self.preserve_local_src
                    && (self.root_is_local_src
                        || entry_rel == crate::local_source::LOCAL_SOURCE_DIR
                        || entry_rel
                            .starts_with(&format!("{}/", crate::local_source::LOCAL_SOURCE_DIR)))
                {
                    return false;
                }
                None
            }
        };
        let mut slot = self.filter.borrow_mut();
        let filter = slot.get_or_insert_with(|| {
            crate::fs::TreeIgnoreFilter::for_package(self.package.canonical())
        });
        filter.is_excluded(&entry_rel, is_dir, scope_root.as_deref())
    }

    /// The nearest directory at or above `actual_dir`, within the root, that holds a `SKILL.md`.
    fn skill_dir_of<'p>(&self, actual_dir: &'p Path) -> Option<&'p Path> {
        let mut cursor = actual_dir;
        loop {
            if cursor.join("SKILL.md").is_file() {
                return Some(cursor);
            }
            if cursor == self.package.canonical() {
                return None;
            }
            cursor = cursor.parent()?;
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn broken_links(&self) -> BTreeSet<String> {
        self.broken_links.borrow().clone()
    }

    pub(crate) fn take_error(&self) -> Option<MarsError> {
        self.error.borrow_mut().take()
    }

    fn path(&self, relative: &str) -> Option<PathBuf> {
        if !valid_relative(relative) {
            self.latch(MarsError::InvalidRequest {
                message: format!("invalid package-relative path `{relative}`"),
            });
            return None;
        }
        Some(if relative.is_empty() {
            self.root.clone()
        } else {
            self.root.join(relative)
        })
    }

    /// What `logical` names; `None` when it is absent or refused, which is latched.
    fn find(&self, logical: &Path) -> Option<Found> {
        if let Some(found) = self.found.borrow().get(logical) {
            return Some(found.clone());
        }
        // Most asks are for a file that isn't there (every folder's plugin marker), and one stat
        // says so without resolving each folder above it. A path below a file
        // (`agents/x.md/.mars-plugin.json`) is absent, as in `FileTree`: callers probe every
        // prefix of a path they were given.
        if logical
            .symlink_metadata()
            .is_err_and(|error| is_absent(&error))
        {
            return None;
        }
        match self.package.resolve(logical) {
            Ok(actual) => {
                let kind = fs::metadata(&actual).ok()?.file_type();
                Some(self.remember(logical.to_path_buf(), Found { actual, kind }))
            }
            Err(MarsError::Io { source, .. }) if is_absent(&source) => None,
            Err(error) => {
                self.latch(error);
                None
            }
        }
    }

    fn remember(&self, logical: PathBuf, found: Found) -> Found {
        self.found.borrow_mut().insert(logical, found.clone());
        found
    }

    fn latch(&self, error: MarsError) {
        let mut slot = self.error.borrow_mut();
        if slot.is_none() {
            *slot = Some(error);
        }
    }
}

impl TreeSource for DiskTreeSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if !self.is_file(path) {
            return None;
        }
        self.package
            .read(&self.path(path)?)
            .map_err(|error| self.latch(error))
            .ok()
    }

    fn is_file(&self, path: &str) -> bool {
        self.path(path)
            .and_then(|path| self.find(&path))
            .is_some_and(|found| found.kind.is_file())
    }

    fn is_dir(&self, path: &str) -> bool {
        self.path(path)
            .and_then(|path| self.find(&path))
            .is_some_and(|found| found.kind.is_dir())
    }

    fn children(&self, dir: &str) -> Vec<String> {
        let Some(logical) = self.path(dir) else {
            return Vec::new();
        };
        let Some(Found { actual, kind }) = self.find(&logical) else {
            return Vec::new();
        };
        // A file has no children, as in the in-memory tree the WASM build reads: discovery asks
        // for the children of every `skills/` entry, and a foreign tree's `skills/` can hold
        // files (`__init__.py`, `README.md`) beside the skill directories.
        if !kind.is_dir() {
            return Vec::new();
        }
        let entries = match fs::read_dir(&actual) {
            Ok(entries) => entries,
            Err(source) => {
                self.latch(MarsError::Io {
                    operation: "list authored package directory".to_string(),
                    path: logical,
                    source,
                });
                return Vec::new();
            }
        };
        let skill_dir = self.skill_dir_of(&actual);
        let mut children = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => {
                    let raw_name = entry.file_name();
                    let file_type = entry.file_type().ok();
                    let is_dir = file_type.is_some_and(|ft| {
                        ft.is_dir()
                            || (ft.is_symlink()
                                && fs::metadata(entry.path()).is_ok_and(|m| m.is_dir()))
                    });
                    // Skip ignored entries before UTF-8 or confinement checks so ignored tooling
                    // directories (e.g. `.venv/` with symlinks to system Python) are never walked.
                    if self.is_entry_excluded(skill_dir, &actual, &raw_name, is_dir) {
                        continue;
                    }
                    let Some(name) = raw_name.to_str().map(str::to_owned) else {
                        self.latch(MarsError::InvalidRequest {
                            message: format!(
                                "authored package entry name is not UTF-8 below {}",
                                logical.display()
                            ),
                        });
                        continue;
                    };
                    let child = if dir.is_empty() {
                        name
                    } else {
                        format!("{dir}/{name}")
                    };
                    let Some(logical_child) = self.path(&child) else {
                        continue;
                    };
                    // Resolve now so an escaping symlink cannot masquerade as an
                    // absent definition or payload entry. An entry that is no link is where
                    // `actual`, which has none left to resolve, says it is.
                    let found = match file_type {
                        Some(kind) if !kind.is_symlink() => {
                            let actual = entry.path();
                            Some(self.remember(logical_child, Found { actual, kind }))
                        }
                        _ => self.find(&logical_child),
                    };
                    match found {
                        Some(_) => children.push(child),
                        // Anything but a target that isn't there is latched, and fails the read.
                        None => {
                            self.broken_links.borrow_mut().insert(child);
                        }
                    }
                }
                Err(source) => self.latch(MarsError::Io {
                    operation: "read authored package directory entry".to_string(),
                    path: logical.clone(),
                    source,
                }),
            }
        }
        children.sort();
        children
    }
}

pub(crate) fn is_absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

fn valid_relative(path: &str) -> bool {
    !path.starts_with('/')
        && !path.contains('\\')
        && (path.is_empty()
            || !path
                .split('/')
                .any(|component| component.is_empty() || matches!(component, "." | "..")))
}

/// What preparing a resolved dependency's files found, framed for its consumer: who can edit the
/// files (`ResolvedNode::owner`) decides how a finding is worded.
pub(crate) fn report_dependency(
    owner: Owner<'_>,
    source_name: &crate::types::SourceName,
    version: Option<&semver::Version>,
    upgrading: bool,
    prepared: &Prepared,
    normalized: &std::collections::BTreeMap<String, Vec<mars_schema::diagnostic::SchemaDiagnostic>>,
    diag: &mut DiagnosticCollector,
) {
    for (path, diagnostics) in normalized {
        for diagnostic in diagnostics {
            diag.schema(diagnostic, &format!("{source_name}: {path}"), owner);
        }
    }
    // The installer reads a dependency's `[models]` and nothing else of its `mars.toml`, so the
    // alias that names a retired harness is only reported here.
    if let Some(table) = prepared
        .manifest
        .as_ref()
        .and_then(|manifest| std::str::from_utf8(&manifest.normalized_bytes).ok())
        .and_then(|text| text.parse::<toml::Table>().ok())
    {
        for diagnostic in mars_schema::retired::model_harness_diagnostics(&table) {
            diag.schema(&diagnostic, &format!("{source_name}: mars.toml"), owner);
        }
    }
    let package_name = dependency_name(prepared, source_name);
    let subject = match owner {
        Owner::Dependency(_) => Subject::Dependency(package_name, owner, version, upgrading),
        _ => Subject::Package(package_name, owner),
    };
    let label = |relative: &str| format!("{package_name}: {relative}");
    // Everything the package ships still installs, so its author's error is advice here.
    if let Some(mut finding) = mars_schema::check::primary_agent(prepared) {
        finding.severity = mars_schema::diagnostic::Severity::Warning;
        diag.schema(&finding, &label("mars.toml"), owner);
    }
    report_diagnostics(prepared, &label, &subject, false, diag);
}

/// How diagnostics name a dependency: by its manifest, else by its source name; never by where
/// the cache keeps its archive.
pub(crate) fn dependency_name<'a>(
    prepared: &'a Prepared,
    source_name: &'a crate::types::SourceName,
) -> &'a str {
    prepared
        .manifest
        .as_ref()
        .and_then(|manifest| manifest.reading.package.fields.as_ref())
        .map(|package| package.name.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(source_name.as_ref())
}

pub(crate) fn prepare_authored(
    root: &Path,
    context: PrepareContext,
    dialect: Option<Dialect>,
    diag: &mut DiagnosticCollector,
) -> Result<Prepared, MarsError> {
    let source = DiskTreeSource::new_for_context(root, context)?;
    let prepared = mars_schema::prepare::prepare(&source, context, dialect);
    let broken_links = source.broken_links();
    let prepared = reported(root, source, prepared, false, FileFindings::Print, diag)?;
    report_broken_links(root, &prepared, &broken_links, diag);
    Ok(prepared)
}

/// Warn for each broken link that costs the user's own items a file: any in `.mars-src`, and in a
/// package, whose folder holds more than items, one inside a skill (`mars check` judges the rest).
fn report_broken_links(
    root: &Path,
    prepared: &Prepared,
    broken_links: &BTreeSet<String>,
    diag: &mut DiagnosticCollector,
) {
    let skills: Vec<&str> = prepared
        .definitions
        .iter()
        .filter_map(|definition| definition.source_path.strip_suffix("SKILL.md"))
        .collect();
    let label = source_label(root);
    for link in broken_links {
        if prepared.manifest.is_none() || skills.iter().any(|folder| link.starts_with(folder)) {
            diag.hold_until_written(
                Owner::Own { dir: root },
                crate::diagnostic::Diagnostic::warning(
                    "link-left-out",
                    format!(
                        "{} is left out: its link points at something that does not exist; fix the link or delete it",
                        label(link)
                    ),
                ),
            );
        }
    }
}

fn reported(
    root: &Path,
    source: DiskTreeSource,
    prepared: Prepared,
    own_files: bool,
    findings: FileFindings,
    diag: &mut DiagnosticCollector,
) -> Result<Prepared, MarsError> {
    let variants = match findings {
        FileFindings::Print => mars_schema::check::skill_variants(&source, &prepared),
        FileFindings::Leave => Vec::new(),
    };
    if let Some(error) = source.take_error() {
        return Err(error);
    }
    // A package carries its manifest, or is a folder `mars check` names; authored content has
    // neither to name it by.
    let package_name =
        (prepared.manifest.is_some() || own_files).then(|| authored_package_name(&prepared, root));
    let subject = match &package_name {
        Some(name) => Subject::Package(name, Owner::Own { dir: root }),
        None => Subject::AuthoredSource(root),
    };
    match findings {
        FileFindings::Print => {
            let label = source_label(root);
            report_diagnostics(&prepared, &label, &subject, own_files, diag);
            for (path, diagnostic) in &variants {
                diag.schema(diagnostic, &label(path), Owner::Own { dir: root });
            }
            if let Some(finding) = mars_schema::check::primary_agent(&prepared) {
                diag.schema(&finding, &label("mars.toml"), Owner::Own { dir: root });
            }
        }
        FileFindings::Leave => report_translation(&prepared, &subject, diag),
    }
    Ok(prepared)
}

/// Whether preparing a package prints what `prepare` found in each file.
#[derive(Clone, Copy)]
pub(crate) enum FileFindings {
    Print,
    /// The caller prints them itself, from `mars_schema::check::check`.
    Leave,
}

/// Prepare a directory that is a package root or a consumer project, with the `mars.toml`
/// bytes a publish lens reads: the prepared manifest, or a consumer project's own
/// configuration, which preparation does not touch. With `plugin`, the directory is that plugin
/// of a marketplace, read as installing it reads it.
pub(crate) fn prepare_project(
    root: &Path,
    plugin: Option<&mars_schema::inspect::PluginHint>,
    findings: FileFindings,
    diag: &mut DiagnosticCollector,
) -> Result<(Prepared, Option<Vec<u8>>), MarsError> {
    let (source, mut prepared) = match plugin {
        Some(plugin) => {
            let source = DiskTreeSource::new_for_context(root, PrepareContext::Package)?;
            let prepared = mars_schema::prepare::prepare_plugin(&source, plugin);
            (source, prepared)
        }
        None => {
            let source = DiskTreeSource::new_for_context(root, PrepareContext::Project)?;
            let prepared = mars_schema::prepare::prepare(&source, PrepareContext::Project, None);
            (source, prepared)
        }
    };
    // `mars check` judges the package's own layout; a sync judges installed trees.
    mars_schema::links::package(&mut prepared);
    let prepared = reported(root, source, prepared, true, findings, diag)?;
    let manifest = match &prepared.manifest {
        Some(manifest) => Some(manifest.normalized_bytes.clone()),
        None => match fs::read(root.join("mars.toml")) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(source) => {
                return Err(MarsError::Io {
                    operation: "read consumer configuration".to_string(),
                    path: root.join("mars.toml"),
                    source,
                });
            }
        },
    };
    Ok((prepared, manifest))
}

pub(crate) enum Subject<'a> {
    /// A package whose files the user can edit: its name, and who holds it (the project, or a
    /// path dependency the lock records its items under).
    Package(&'a str, Owner<'a>),
    /// A released package a consumer depends on: its name, its owner (`Owner::Dependency`, the
    /// source the lock records its items under), and the version the sync resolved. The flag is set when the command is `mars
    /// upgrade` for this package, which has already tried to move it.
    Dependency(&'a str, Owner<'a>, Option<&'a semver::Version>, bool),
    /// The project's own `.mars-src`, at this folder.
    AuthoredSource(&'a Path),
}

/// `label` names a package-relative path in a diagnostic. A dependency is named by its
/// package (`meridian-base: skills/poc/SKILL.md`), never by where the cache keeps its
/// archive; a project's own sources keep their real path.
///
/// What translating changed in each file (`Prepared::changes`) is not repeated on every sync: a
/// translated package gets a summary line with the count of files. Except the ones that lost a
/// restriction, which are printed every time with the file they are in. `own_files` is a package's own checkout
/// (`mars check`), where the author can fix the file: it also prints each ignored execution
/// field and each quoted frontmatter value.
pub(crate) fn report_diagnostics(
    prepared: &Prepared,
    label: &dyn Fn(&str) -> String,
    subject: &Subject<'_>,
    own_files: bool,
    diag: &mut DiagnosticCollector,
) {
    report_files(prepared, label, subject, own_files, diag);
    report_translation(prepared, subject, diag);
}

/// What `prepare` found in each file, and the changes the author can act on.
fn report_files(
    prepared: &Prepared,
    label: &dyn Fn(&str) -> String,
    subject: &Subject<'_>,
    own_files: bool,
    diag: &mut DiagnosticCollector,
) {
    let owner = match subject {
        Subject::Dependency(_, owner, ..) => *owner,
        Subject::Package(_, owner) => *owner,
        Subject::AuthoredSource(dir) => Owner::Own { dir },
    };
    for (relative, diagnostics) in prepared.all_diagnostics() {
        let context = label(relative);
        for diagnostic in diagnostics {
            match subject {
                // The consumer cannot edit the package, so the schema's wording for its author
                // is no use to them.
                Subject::Dependency(_, Owner::Dependency(source), version, upgrading)
                    if diagnostic.code == "manifest.schema-missing" =>
                {
                    let mut for_consumer = diagnostic.clone();
                    let resolved = version
                        .map_or_else(String::new, |version| format!(", resolved to {version},"));
                    // `upgrading` is set only by `mars upgrade` for this package.
                    let way_out = if *upgrading {
                        format!(
                            "`{}` cannot move it past its `version` constraint: widen that constraint in mars.toml",
                            crate::layout::root_cmd("upgrade")
                        )
                    } else {
                        format!(
                            "{} takes a newer version (widen its `version` constraint if it keeps this one)",
                            crate::diagnostic::newer_release(source)
                        )
                    };
                    for_consumer.message = format!(
                        "this dependency{resolved} was published before schema 1. Mars 0.34.0 and later do not read it: {way_out}, or stay on a Mars before 0.34.0"
                    );
                    diag.schema(&for_consumer, &context, owner);
                }
                _ => diag.schema(diagnostic, &context, owner),
            }
        }
    }
    for (relative, lost) in prepared.lost_restrictions() {
        diag.schema(lost, &label(relative), owner);
    }
    if own_files {
        for (relative, ignored) in prepared
            .ignored_execution_fields()
            .chain(prepared.repaired_values())
        {
            diag.schema(ignored, &label(relative), owner);
        }
    }
}

/// One line for a translated package: how many files were changed.
fn report_translation(prepared: &Prepared, subject: &Subject<'_>, diag: &mut DiagnosticCollector) {
    let files = prepared.changed_files();
    if files == 0 {
        return;
    }
    if let Classification::Foreign(choice) = &prepared.classification {
        let name = match subject {
            Subject::Package(name, _) | Subject::Dependency(name, ..) => {
                format!("package `{name}`")
            }
            Subject::AuthoredSource(_) => "authored `.mars-src` content".to_string(),
        };
        let count = format!("{files} file{}", if files == 1 { "" } else { "s" });
        diag.info(
            "package-translated",
            format!("{name} is read as {}: {count} translated", choice.dialect),
        );
    }
}

pub(crate) fn source_label(root: &Path) -> impl Fn(&str) -> String + '_ {
    move |relative| format!("source `{}`", root.join(relative).display())
}

fn authored_package_name(prepared: &Prepared, root: &Path) -> String {
    prepared
        .manifest
        .as_ref()
        .and_then(|manifest| manifest.reading.package.fields.as_ref())
        .map(|package| package.name.as_str())
        .filter(|name| !name.is_empty())
        .or_else(|| root.file_name().and_then(|name| name.to_str()))
        .unwrap_or("unknown")
        .to_string()
}

#[cfg(test)]
pub(crate) fn prepare_tree_for_test(
    name: &str,
    root: &std::path::Path,
) -> std::sync::Arc<Prepared> {
    use mars_schema::inspect::Hint;
    use mars_schema::normalize::{NormalizeRequest, Selection, SourceInfo, normalize};
    let source = DiskTreeSource::new(root, name).unwrap();
    let request = NormalizeRequest {
        tree: &source,
        source: SourceInfo {
            name: Some(name.to_string()),
            ..SourceInfo::default()
        },
        hint: Hint::default(),
        selection: Selection::default(),
    };
    let mut normalized = normalize(&request);
    std::sync::Arc::new(normalized.packages.remove(0).prepared)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin lists `./agent.md`; discovery then asks whether `agent.md/.mars-plugin.json`
    /// holds a generated-tree marker. A file has no children: that is absent, not an I/O error.
    #[test]
    fn a_path_below_a_file_is_absent() {
        let dir = tempfile::TempDir::new().unwrap();
        fs::write(dir.path().join("agent.md"), "body").unwrap();
        let source = DiskTreeSource::new(dir.path(), "pkg").unwrap();

        assert_eq!(source.read("agent.md/.mars-plugin.json"), None);
        assert!(!source.is_file("agent.md/.mars-plugin.json"));
        assert!(!source.is_dir("agent.md/x"));
        assert!(source.take_error().is_none());
    }
}
