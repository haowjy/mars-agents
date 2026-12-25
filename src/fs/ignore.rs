//! The single owner deciding which paths are ignored by covering `.gitignore` files across
//! discovery, packaging, hashing, and install-time edit checks.
//!
//! - Uses `mars_schema::ignore::IgnoreRules` (real gitignore semantics: negations, nested
//!   `.gitignore` files, directory-only patterns, parent-directory lockout) with no built-in
//!   default skip list.
//! - Tracked files in a git work tree (and all files in a clean git export or installed `shipped`
//!   set) are always kept regardless of `.gitignore` rules.
//! - `.git` is always excluded as VCS metadata.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use mars_schema::ignore::{IgnoreFile, IgnoreRules, normalize_rel};
use serde::{Deserialize, Serialize};

use crate::error::MarsError;
use crate::platform::process::GitWorkTree;

/// Sidecar stored under `.mars/` recording each installed directory item's covering ancestor
/// `.gitignore` layers and shipped file list.
pub(crate) const IGNORE_RULES_FILENAME: &str = "ignore-rules.json";
const IGNORE_RULES_VERSION: u32 = 1;

/// Lazy `.gitignore` loader rooted at `base_root` (either the git repo toplevel or package root).
/// Discovers `.gitignore` files top-down on demand so gitignored subtrees (such as a large
/// `node_modules/` or `.venv/`) are never walked.
#[derive(Debug, Clone)]
struct LazyIgnoreState {
    base_root: PathBuf,
    /// Directories (relative to `base_root`) already probed for a `.gitignore` file.
    probed: HashSet<String>,
    files: Vec<IgnoreFile>,
    rules: IgnoreRules,
}

impl LazyIgnoreState {
    fn new(base_root: PathBuf) -> Self {
        let mut state = Self {
            base_root,
            probed: HashSet::new(),
            files: Vec::new(),
            rules: IgnoreRules::default(),
        };
        state.ensure_chain("");
        state
    }

    /// Ensure `.gitignore` files are loaded for `""` and every prefix along `rel_dir` (inclusive).
    fn ensure_chain(&mut self, rel_dir: &str) {
        let mut changed = self.probe_dir("");
        if !rel_dir.is_empty() {
            let mut prefix = String::new();
            for part in rel_dir.split('/').filter(|p| !p.is_empty()) {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(part);
                if self.probe_dir(&prefix) {
                    changed = true;
                }
            }
        }
        if changed {
            self.rules = IgnoreRules::compile(&self.files);
        }
    }

    fn probe_dir(&mut self, rel_dir: &str) -> bool {
        if !self.probed.insert(rel_dir.to_owned()) {
            return false;
        }
        let path = if rel_dir.is_empty() {
            self.base_root.join(".gitignore")
        } else {
            self.base_root.join(rel_dir).join(".gitignore")
        };
        let Ok(meta) = fs::metadata(&path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            return false;
        };
        self.files.push(IgnoreFile {
            dir: rel_dir.to_owned(),
            content,
        });
        true
    }

    fn is_ignored(&mut self, rel_path: &str, is_dir: bool, scope_root: Option<&str>) -> bool {
        let parent = parent_rel(rel_path);
        self.ensure_chain(parent);
        self.rules.is_ignored(rel_path, is_dir, scope_root)
    }
}

#[derive(Debug)]
struct WorkTreeState {
    /// Package root relative to `main.base_root` (`""` when package root == repo root).
    root_rel: String,
    main: LazyIgnoreState,
    /// Per-submodule lazy ignore state (keyed by submodule path relative to package root).
    submodules: HashMap<String, LazyIgnoreState>,
}

/// Filter deciding which entries in an authored source directory are excluded from discovery and
/// packaging.
#[derive(Debug)]
pub(crate) struct TreeIgnoreFilter {
    mode: FilterMode,
}

#[derive(Debug)]
enum FilterMode {
    /// Clean git commit export (every file is tracked): exclude `.git` only.
    CleanExport,
    /// Working tree (inside or outside git): tracked files always ship; untracked entries are
    /// filtered by every covering `.gitignore` file with no built-in default skip list.
    WorkingTree(Box<WorkingTreeFilter>),
}

#[derive(Debug)]
struct WorkingTreeFilter {
    root: PathBuf,
    git: Option<GitWorkTree>,
    state: RefCell<WorkTreeState>,
}

impl TreeIgnoreFilter {
    /// Build a filter for an authored directory on disk.
    pub(crate) fn for_package(root: &Path) -> Self {
        let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let git = crate::platform::process::git_tracked_paths(&canonical_root);
        let (base_root, root_rel) = match git.as_ref() {
            Some(wt) => match canonical_root.strip_prefix(&wt.toplevel) {
                Ok(rel) => (wt.toplevel.clone(), slash_relative(rel)),
                Err(_) => (canonical_root.clone(), String::new()),
            },
            None => (canonical_root.clone(), String::new()),
        };
        let mut main = LazyIgnoreState::new(base_root);
        if !root_rel.is_empty() {
            main.ensure_chain(&root_rel);
        }
        Self {
            mode: FilterMode::WorkingTree(Box::new(WorkingTreeFilter {
                root: canonical_root,
                git,
                state: RefCell::new(WorkTreeState {
                    root_rel,
                    main,
                    submodules: HashMap::new(),
                }),
            })),
        }
    }

    /// Filter for a clean git export (already contains only committed files).
    pub(crate) fn clean_export() -> Self {
        Self {
            mode: FilterMode::CleanExport,
        }
    }

    /// Whether `rel_path` (relative to the filter's package root, POSIX `/`) is excluded.
    ///
    /// When `scope_root` is `Some(scope)` (relative to the package root), ignore rules matching
    /// `scope` itself or its ancestors are not applied (so a gitignored personal skill directory
    /// still evaluates rules for files inside it).
    pub(crate) fn is_excluded(
        &self,
        rel_path: &str,
        is_dir: bool,
        scope_root: Option<&str>,
    ) -> bool {
        let rel = normalize_rel(rel_path);
        if rel.is_empty() {
            return false;
        }
        if rel.split('/').any(|part| part == ".git") {
            return true;
        }
        match &self.mode {
            FilterMode::CleanExport => false,
            FilterMode::WorkingTree(wt_filter) => {
                let WorkingTreeFilter { root, git, state } = wt_filter.as_ref();
                if let Some(wt) = git {
                    if is_dir {
                        if wt.tracked_dirs.contains(&rel) || wt.tracked_files.contains(&rel) {
                            return false;
                        }
                    } else if wt.tracked_files.contains(&rel) {
                        return false;
                    }
                    // Entries strictly inside an initialized submodule are governed by that
                    // submodule's own `.gitignore` hierarchy, not the superproject's.
                    if let Some(sub) = wt.submodules.iter().find(|sub| {
                        rel.strip_prefix(sub.as_str())
                            .is_some_and(|rest| rest.starts_with('/'))
                    }) {
                        let sub_rel = &rel[sub.len() + 1..];
                        let sub_scope = scope_root.map(normalize_rel).and_then(|s| {
                            if s == *sub {
                                Some(String::new())
                            } else {
                                s.strip_prefix(sub.as_str())
                                    .and_then(|rest| rest.strip_prefix('/'))
                                    .map(str::to_owned)
                            }
                        });
                        let mut st = state.borrow_mut();
                        let sub_state = st
                            .submodules
                            .entry(sub.clone())
                            .or_insert_with(|| LazyIgnoreState::new(root.join(sub)));
                        return sub_state.is_ignored(
                            sub_rel,
                            is_dir,
                            sub_scope.as_deref().filter(|s| !s.is_empty()),
                        );
                    }
                }

                let mut st = state.borrow_mut();
                let full_rel = join_rel(&st.root_rel, &rel);
                let full_scope = scope_root.map(|s| join_rel(&st.root_rel, &normalize_rel(s)));
                st.main.is_ignored(
                    &full_rel,
                    is_dir,
                    full_scope.as_deref().filter(|s| !s.is_empty()),
                )
            }
        }
    }
}

/// Collect covering ancestor `.gitignore` files strictly above `item_dir` up to its repository
/// root.
///
/// When `stop_root` is `Some(root)` (for a fetched git checkout), ancestor traversal stops at
/// `root`. Otherwise it stops at `git rev-parse --show-toplevel` if inside git, or returns empty
/// when outside git.
///
/// Returns `(item_rel, ancestor_ignores)` where `item_rel` is `item_dir` relative to the repo root
/// and each `IgnoreFile.dir` is relative to that same repo root.
pub(crate) fn collect_ancestor_ignores(
    item_dir: &Path,
    stop_root: Option<&Path>,
) -> (String, Vec<IgnoreFile>) {
    let canonical_item = dunce::canonicalize(item_dir).unwrap_or_else(|_| item_dir.to_path_buf());
    let repo_root = if let Some(stop) = stop_root {
        let canonical_stop = dunce::canonicalize(stop).unwrap_or_else(|_| stop.to_path_buf());
        if canonical_item.starts_with(&canonical_stop) {
            canonical_stop
        } else {
            return (String::new(), Vec::new());
        }
    } else if let Some(toplevel) = crate::platform::process::git_toplevel(&canonical_item)
        && canonical_item.starts_with(&toplevel)
    {
        toplevel
    } else {
        return (String::new(), Vec::new());
    };

    let Ok(rel) = canonical_item.strip_prefix(&repo_root) else {
        return (String::new(), Vec::new());
    };
    let item_rel = slash_relative(rel);
    if item_rel.is_empty() {
        return (String::new(), Vec::new());
    }

    let mut ignores = Vec::new();
    let mut cur_dir = repo_root.clone();
    let mut cur_rel = String::new();
    let parts: Vec<&str> = item_rel.split('/').filter(|p| !p.is_empty()).collect();
    // Walk strictly above `item_dir`: root, then each parent component except the final one.
    for part in parts {
        let gitignore = cur_dir.join(".gitignore");
        if gitignore.is_file()
            && let Ok(content) = fs::read_to_string(&gitignore)
        {
            ignores.push(IgnoreFile {
                dir: cur_rel.clone(),
                content,
            });
        }
        cur_dir.push(part);
        if !cur_rel.is_empty() {
            cur_rel.push('/');
        }
        cur_rel.push_str(part);
    }

    (item_rel, ignores)
}

/// Persisted `.mars/ignore-rules.json` storing covering ancestor `.gitignore` layers and shipped
/// file lists for installed directory items.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InstalledIgnoreRules {
    pub version: u32,
    #[serde(default)]
    pub items: BTreeMap<String, InstalledItemIgnore>,
}

impl Default for InstalledIgnoreRules {
    fn default() -> Self {
        Self {
            version: IGNORE_RULES_VERSION,
            items: BTreeMap::new(),
        }
    }
}

impl InstalledIgnoreRules {
    pub(crate) fn load(mars_dir: &Path) -> Self {
        let path = mars_dir.join(IGNORE_RULES_FILENAME);
        let Ok(content) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&content).unwrap_or_default()
    }

    pub(crate) fn save(&self, mars_dir: &Path) -> Result<(), MarsError> {
        let path = mars_dir.join(IGNORE_RULES_FILENAME);
        if self.items.is_empty() {
            if path.exists() {
                let _ = fs::remove_file(&path);
            }
            return Ok(());
        }
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|e| MarsError::InvalidRequest {
            message: format!("serialize ignore-rules.json: {e}"),
        })?;
        bytes.push(b'\n');
        crate::fs::atomic_write(&path, &bytes)
    }

    pub(crate) fn get(&self, dest_path: &str) -> Option<&InstalledItemIgnore> {
        self.items.get(dest_path)
    }
}

/// Ignore context for one installed directory item (skill, hook, MCP server, or bootstrap doc).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InstalledItemIgnore {
    /// Item's directory relative to its source repository root (for anchored ancestor rules).
    #[serde(default)]
    pub item_rel: String,
    /// Covering `.gitignore` files strictly above the item in its source repository.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ancestor_ignores: Vec<IgnoreFile>,
    /// Sorted item-relative POSIX paths of all files shipped by the package for this item.
    #[serde(default)]
    pub shipped: Vec<String>,
}

impl InstalledItemIgnore {
    pub(crate) fn new(
        item_rel: String,
        ancestor_ignores: Vec<IgnoreFile>,
        mut shipped: Vec<String>,
    ) -> Self {
        shipped.sort();
        shipped.dedup();
        Self {
            item_rel,
            ancestor_ignores,
            shipped,
        }
    }

    /// Fallback for installed directories written before `.mars/ignore-rules.json` existed:
    /// reads only `.gitignore` files inside `installed_dir` itself with no shipped-file list.
    pub(crate) fn for_disk_fallback(installed_dir: &Path) -> Self {
        let mut files = Vec::new();
        collect_disk_gitignores(installed_dir, installed_dir, &mut files);
        Self {
            item_rel: String::new(),
            ancestor_ignores: files,
            shipped: Vec::new(),
        }
    }

    /// Compile all covering `.gitignore` rules: ancestor layers plus every shipped `.gitignore`
    /// inside `installed_dir`.
    pub(crate) fn compile_rules(&self, installed_dir: &Path) -> IgnoreRules {
        let mut files = self.ancestor_ignores.clone();
        if !self.shipped.is_empty() {
            for rel in &self.shipped {
                let is_gitignore = rel == ".gitignore" || rel.ends_with("/.gitignore");
                if !is_gitignore {
                    continue;
                }
                let path = installed_dir.join(rel);
                if let Ok(content) = fs::read_to_string(&path) {
                    let sub_dir = parent_rel(rel);
                    files.push(IgnoreFile {
                        dir: join_rel(&self.item_rel, sub_dir),
                        content,
                    });
                }
            }
        } else if self.ancestor_ignores.is_empty() {
            collect_disk_gitignores(installed_dir, installed_dir, &mut files);
        }
        IgnoreRules::compile(&files)
    }

    /// Whether `rel` (item-relative POSIX path) is a shipped file.
    pub(crate) fn is_shipped_file(&self, rel: &str) -> bool {
        self.shipped
            .binary_search_by(|s| s.as_str().cmp(rel))
            .is_ok()
    }

    /// Whether `rel` (item-relative POSIX directory path) contains any shipped file.
    pub(crate) fn has_shipped_descendant(&self, rel: &str) -> bool {
        let prefix = format!("{rel}/");
        let idx = self
            .shipped
            .partition_point(|s| s.as_str() < prefix.as_str());
        self.shipped
            .get(idx)
            .is_some_and(|s| s.starts_with(&prefix))
    }

    /// Whether a directory at item-relative `rel` should be skipped during hashing/projection.
    pub(crate) fn is_ignored_dir(&self, rules: &IgnoreRules, rel: &str) -> bool {
        if self.has_shipped_descendant(rel) {
            return false;
        }
        let full = join_rel(&self.item_rel, rel);
        let scope = (!self.item_rel.is_empty()).then_some(self.item_rel.as_str());
        rules.is_ignored(&full, true, scope)
    }

    /// Whether a file at item-relative `rel` should be skipped during hashing/projection.
    pub(crate) fn is_ignored_file(&self, rules: &IgnoreRules, rel: &str) -> bool {
        if self.is_shipped_file(rel) {
            return false;
        }
        let full = join_rel(&self.item_rel, rel);
        let scope = (!self.item_rel.is_empty()).then_some(self.item_rel.as_str());
        rules.is_ignored(&full, false, scope)
    }
}

/// One unignored new path (file or collapsed unshipped directory) found in an installed item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnignoredAddition {
    /// Item-relative POSIX path (directories end with `/`).
    pub path: String,
    /// Suggested `.gitignore` line that silences this entry (e.g. `__pycache__/` or `output.tmp`).
    pub ignore_line: String,
}

/// Find unignored new files/directories present in `installed_dir` that were not shipped by the
/// package, collapsed to their highest unshipped directories (e.g. `scripts/backends/__pycache__/`
/// -> `__pycache__/`).
pub(crate) fn find_unignored_additions(
    installed_dir: &Path,
    item_ignore: &InstalledItemIgnore,
    rules: &IgnoreRules,
) -> Result<Vec<UnignoredAddition>, MarsError> {
    if item_ignore.shipped.is_empty() {
        return Ok(Vec::new());
    }
    let mut disk_files = Vec::new();
    collect_unignored_rel_files(
        installed_dir,
        installed_dir,
        item_ignore,
        rules,
        &mut disk_files,
    )?;

    let mut shipped_dirs: HashSet<&str> = HashSet::new();
    shipped_dirs.insert("");
    for path in &item_ignore.shipped {
        let mut rest = path.as_str();
        while let Some((parent, _)) = rest.rsplit_once('/') {
            if !shipped_dirs.insert(parent) {
                break;
            }
            rest = parent;
        }
    }

    let mut collapsed: BTreeSet<(String, String)> = BTreeSet::new();
    for file in disk_files {
        if item_ignore.is_shipped_file(&file) {
            continue;
        }
        // Walk parent prefixes top-down to find the highest directory holding no shipped files.
        let mut top_unshipped_dir: Option<&str> = None;
        for (idx, byte) in file.bytes().enumerate() {
            if byte == b'/' {
                let prefix = &file[..idx];
                if !shipped_dirs.contains(prefix) {
                    top_unshipped_dir = Some(prefix);
                    break;
                }
            }
        }
        if let Some(dir) = top_unshipped_dir {
            let base = dir.rsplit('/').next().unwrap_or(dir);
            collapsed.insert((format!("{dir}/"), format!("{base}/")));
        } else {
            let base = file.rsplit('/').next().unwrap_or(&file);
            collapsed.insert((file.clone(), base.to_owned()));
        }
    }

    Ok(collapsed
        .into_iter()
        .map(|(path, ignore_line)| UnignoredAddition { path, ignore_line })
        .collect())
}

fn collect_unignored_rel_files(
    root: &Path,
    current: &Path,
    item_ignore: &InstalledItemIgnore,
    rules: &IgnoreRules,
    out: &mut Vec<String>,
) -> Result<(), MarsError> {
    for entry in
        fs::read_dir(current).map_err(|error| MarsError::io("read directory", current, error))?
    {
        let entry = entry.map_err(|error| MarsError::io("read directory", current, error))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| MarsError::io("inspect", &path, error))?;
        let rel = path.strip_prefix(root).expect("path is always under root");
        let rel_str = crate::hash::portable_relative(root, &path)
            .unwrap_or_else(|| rel.to_string_lossy().replace('\\', "/"));
        if file_type.is_dir() {
            if item_ignore.is_ignored_dir(rules, &rel_str) {
                continue;
            }
            collect_unignored_rel_files(root, &path, item_ignore, rules, out)?;
        } else {
            if item_ignore.is_ignored_file(rules, &rel_str) {
                continue;
            }
            out.push(rel_str);
        }
    }
    Ok(())
}

/// Collect all regular file paths (POSIX `/`) under `dir`, excluding top-level names in
/// `excluded_top_level`.
pub(crate) fn collect_shipped_files(
    dir: &Path,
    excluded_top_level: &[&str],
) -> Result<Vec<String>, MarsError> {
    let mut files = Vec::new();
    collect_shipped_files_rec(dir, dir, excluded_top_level, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_shipped_files_rec(
    root: &Path,
    current: &Path,
    excluded_top_level: &[&str],
    out: &mut Vec<String>,
) -> Result<(), MarsError> {
    for entry in
        fs::read_dir(current).map_err(|error| MarsError::io("read directory", current, error))?
    {
        let entry = entry.map_err(|error| MarsError::io("read directory", current, error))?;
        let path = entry.path();
        let rel = path.strip_prefix(root).expect("path is always under root");
        if let Some(first) = rel.components().next().map(|c| c.as_os_str())
            && excluded_top_level.iter().any(|ex| first == *ex)
        {
            continue;
        }
        let file_type = entry
            .file_type()
            .map_err(|error| MarsError::io("inspect", &path, error))?;
        if file_type.is_dir() {
            collect_shipped_files_rec(root, &path, excluded_top_level, out)?;
        } else {
            let rel_str = crate::hash::portable_relative(root, &path)
                .unwrap_or_else(|| rel.to_string_lossy().replace('\\', "/"));
            out.push(rel_str);
        }
    }
    Ok(())
}

/// Best-effort walk collecting `.gitignore` files inside `dir` (for pre-sidecar installs).
fn collect_disk_gitignores(root: &Path, current: &Path, out: &mut Vec<IgnoreFile>) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let path = entry.path();
        if name == ".gitignore" {
            if path.is_file()
                && let Ok(content) = fs::read_to_string(&path)
            {
                let dir = current
                    .strip_prefix(root)
                    .map(slash_relative)
                    .unwrap_or_default();
                out.push(IgnoreFile { dir, content });
            }
        } else if entry.file_type().is_ok_and(|ft| ft.is_dir()) && name != ".git" {
            subdirs.push(path);
        }
    }
    for sub in subdirs {
        collect_disk_gitignores(root, &sub, out);
    }
}

fn parent_rel(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn join_rel(prefix: &str, rel: &str) -> String {
    match (prefix.is_empty(), rel.is_empty()) {
        (true, _) => rel.to_owned(),
        (_, true) => prefix.to_owned(),
        _ => format!("{prefix}/{rel}"),
    }
}

pub(crate) fn slash_relative(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}
