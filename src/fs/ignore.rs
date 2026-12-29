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
        let Some(content) = read_gitignore(&self.base_root.join(rel_dir)) else {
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
                // The package root itself (`root_rel`) is always the minimum scope: if the user
                // points a dependency at `./vendor/pkg` inside a gitignored `vendor/`, rules
                // ignoring `vendor/` must not hide the package's own contents.
                let full_scope = match scope_root {
                    Some(s) => join_rel(&st.root_rel, &normalize_rel(s)),
                    None => st.root_rel.clone(),
                };
                st.main.is_ignored(
                    &full_rel,
                    is_dir,
                    (!full_scope.is_empty()).then_some(full_scope.as_str()),
                )
            }
        }
    }
}

/// Resolve the root directory above `package_root` where covering ancestor `.gitignore`
/// collection stops.
///
/// - When `stop_root` is `Some(root)` (a fetched git checkout), stops at `root`.
/// - Otherwise stops at `git rev-parse --show-toplevel` when inside git.
/// - Outside git, falls back to `package_root` itself so a non-git package's root `.gitignore`
///   still covers its skills, hooks, MCP servers, and bootstrap docs.
///
/// Call this once per source/package instead of per item to avoid repeated git spawns.
pub(crate) fn resolve_ignore_base_root(package_root: &Path, stop_root: Option<&Path>) -> PathBuf {
    let canonical_pkg =
        dunce::canonicalize(package_root).unwrap_or_else(|_| package_root.to_path_buf());
    if let Some(stop) = stop_root {
        let canonical_stop = dunce::canonicalize(stop).unwrap_or_else(|_| stop.to_path_buf());
        if canonical_pkg.starts_with(&canonical_stop) {
            return canonical_stop;
        }
    } else if let Some(toplevel) = crate::platform::process::git_toplevel(&canonical_pkg)
        && canonical_pkg.starts_with(&toplevel)
    {
        return toplevel;
    }
    canonical_pkg
}

/// Collect covering ancestor `.gitignore` files strictly above `item_dir` up to `base_root`
/// (resolved once per source via [`resolve_ignore_base_root`]).
///
/// Returns `(item_rel, ancestor_ignores)` where `item_rel` is `item_dir` relative to `base_root`
/// and each `IgnoreFile.dir` is relative to `base_root`.
pub(crate) fn collect_ancestor_ignores_from_base(
    item_dir: &Path,
    base_root: &Path,
) -> (String, Vec<IgnoreFile>) {
    let canonical_item = dunce::canonicalize(item_dir).unwrap_or_else(|_| item_dir.to_path_buf());
    let Ok(rel) = canonical_item.strip_prefix(base_root) else {
        return (String::new(), Vec::new());
    };
    let item_rel = slash_relative(rel);
    if item_rel.is_empty() {
        return (String::new(), Vec::new());
    }

    let mut ignores = Vec::new();
    let mut cur_dir = base_root.to_path_buf();
    let mut cur_rel = String::new();
    let parts: Vec<&str> = item_rel.split('/').filter(|p| !p.is_empty()).collect();
    // Walk strictly above `item_dir`: base_root, then each parent component except the final one.
    for part in parts {
        if let Some(content) = read_gitignore(&cur_dir) {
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

    /// Whether the file changed, which a `dry_run` answers without writing.
    pub(crate) fn save(&self, mars_dir: &Path, dry_run: bool) -> Result<bool, MarsError> {
        let path = mars_dir.join(IGNORE_RULES_FILENAME);
        if self.items.is_empty() {
            // A directory here is not Mars's to delete.
            let present = path.symlink_metadata().is_ok_and(|found| !found.is_dir());
            if present && !dry_run {
                crate::platform::fs::safe_remove(&path)?;
            }
            return Ok(present);
        }
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|e| MarsError::InvalidRequest {
            message: format!("serialize ignore-rules.json: {e}"),
        })?;
        bytes.push(b'\n');
        let changed = !crate::fs::holds(&path, &bytes);
        if changed && !dry_run {
            crate::fs::atomic_write(&path, &bytes)?;
        }
        Ok(changed)
    }

    pub(crate) fn get(&self, dest_path: &str) -> Option<&InstalledItemIgnore> {
        self.items.get(dest_path)
    }

    /// Look up the ignore metadata for a target-relative output path (translating per-target
    /// hook/MCP paths like `hooks/h` in `.claude` back to their canonical `hooks/claude/h` key).
    pub(crate) fn get_for_target(
        &self,
        kind: mars_schema::item::ItemKind,
        target_name: &str,
        dest_rel: &str,
    ) -> Option<&InstalledItemIgnore> {
        if let Some(dir) =
            crate::sync::package_dir::PackageDir::from_native(kind, target_name, dest_rel)
        {
            self.get(dir.canonical().as_str())
        } else {
            self.get(dest_rel)
        }
    }
}

/// Ignore context for one installed directory item (skill, hook, MCP server, or bootstrap doc).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InstalledItemIgnore {
    /// Item's directory relative to its source base root (for anchored ancestor rules).
    #[serde(default)]
    pub item_rel: String,
    /// Covering `.gitignore` files strictly above the item in its source tree.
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

    /// Compile all covering `.gitignore` rules: ancestor layers plus every shipped `.gitignore`
    /// inside `rules_dir` (either the installed copy or the incoming staged directory).
    pub(crate) fn compile_rules(&self, rules_dir: &Path) -> IgnoreRules {
        let mut files = self.ancestor_ignores.clone();
        if !self.shipped.is_empty() {
            for rel in &self.shipped {
                let is_gitignore = rel == ".gitignore" || rel.ends_with("/.gitignore");
                if !is_gitignore {
                    continue;
                }
                let sub_dir = parent_rel(rel);
                if let Some(content) = read_gitignore(&rules_dir.join(sub_dir)) {
                    files.push(IgnoreFile {
                        dir: join_rel(&self.item_rel, sub_dir),
                        content,
                    });
                }
            }
        } else {
            collect_disk_gitignores(rules_dir, rules_dir, &mut files);
        }
        IgnoreRules::compile(&files)
    }

    /// Keep this item's recorded `shipped` list (describing what is on disk) while refreshing its
    /// covering ancestor `.gitignore` layers from the current package.
    pub(crate) fn with_refreshed_rules(&self, incoming: &Self) -> Self {
        let shipped = if self.shipped.is_empty() {
            incoming.shipped.clone()
        } else {
            self.shipped.clone()
        };
        Self {
            item_rel: incoming.item_rel.clone(),
            ancestor_ignores: incoming.ancestor_ignores.clone(),
            shipped,
        }
    }
}

/// Compiled ignore rules paired with the installed item's shipped-file manifest.
///
/// The single view used for edit detection (`is_ignored`) and target projection (`should_project`)
/// across skills, hooks, MCP servers, and bootstrap docs.
#[derive(Debug, Clone)]
pub(crate) struct CompiledItemIgnore<'a> {
    item_rel: &'a str,
    shipped: &'a [String],
    rules: IgnoreRules,
}

impl<'a> CompiledItemIgnore<'a> {
    /// Compile rules for an installed directory using its recorded metadata and `.gitignore` files
    /// inside `rules_dir`.
    pub(crate) fn for_installed(item_ignore: &'a InstalledItemIgnore, rules_dir: &Path) -> Self {
        Self {
            item_rel: &item_ignore.item_rel,
            shipped: &item_ignore.shipped,
            rules: item_ignore.compile_rules(rules_dir),
        }
    }

    /// Compile rules for a live sync check:
    /// - *Rules* come from `incoming` (including `.gitignore` files in `incoming_dir`) when an
    ///   incoming package item is present, so adding a `.gitignore` line takes effect immediately.
    /// - *Shipped files* come from `recorded` when present, because they describe what is on disk.
    pub(crate) fn for_live_check(
        recorded: Option<&'a InstalledItemIgnore>,
        incoming: Option<&'a InstalledItemIgnore>,
        incoming_dir: Option<&Path>,
        installed_dir: &Path,
    ) -> Option<Self> {
        match (recorded, incoming) {
            (Some(rec), Some(inc)) => {
                let rules_dir = incoming_dir.filter(|d| d.is_dir()).unwrap_or(installed_dir);
                let shipped = if rec.shipped.is_empty() {
                    &inc.shipped
                } else {
                    &rec.shipped
                };
                Some(Self {
                    item_rel: &inc.item_rel,
                    shipped,
                    rules: inc.compile_rules(rules_dir),
                })
            }
            (None, Some(inc)) => {
                let rules_dir = incoming_dir.filter(|d| d.is_dir()).unwrap_or(installed_dir);
                Some(Self::for_installed(inc, rules_dir))
            }
            (Some(rec), None) => Some(Self::for_installed(rec, installed_dir)),
            (None, None) => None,
        }
    }

    /// Fallback for pre-sidecar installs with no `.mars/ignore-rules.json` entry: scans only
    /// `.gitignore` files inside `installed_dir` with no shipped-file list.
    pub(crate) fn for_disk_fallback(installed_dir: &Path) -> Self {
        let mut files = Vec::new();
        collect_disk_gitignores(installed_dir, installed_dir, &mut files);
        Self {
            item_rel: "",
            shipped: &[],
            rules: IgnoreRules::compile(&files),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub(crate) fn shipped(&self) -> &[String] {
        self.shipped
    }

    pub(crate) fn is_shipped_file(&self, rel: &str) -> bool {
        self.shipped
            .binary_search_by(|s| s.as_str().cmp(rel))
            .is_ok()
    }

    pub(crate) fn has_shipped_descendant(&self, rel: &str) -> bool {
        let prefix = format!("{rel}/");
        let idx = self
            .shipped
            .partition_point(|s| s.as_str() < prefix.as_str());
        self.shipped
            .get(idx)
            .is_some_and(|s| s.starts_with(&prefix))
    }

    /// Whether an entry at item-relative `rel` is ignored (never true for shipped files or
    /// directories holding shipped files). Used for edit detection in `.mars/` and targets.
    pub(crate) fn is_ignored(&self, rel: &str, is_dir: bool) -> bool {
        if is_dir {
            if self.has_shipped_descendant(rel) {
                return false;
            }
        } else if self.is_shipped_file(rel) {
            return false;
        }
        let full = join_rel(self.item_rel, rel);
        let scope = (!self.item_rel.is_empty()).then_some(self.item_rel);
        self.rules.is_ignored(&full, is_dir, scope)
    }

    /// Whether an entry at item-relative `rel` should be projected from `.mars/` into a linked
    /// target: only shipped files when the manifest is known, otherwise all non-ignored entries.
    pub(crate) fn should_project(&self, rel: &str, is_dir: bool) -> bool {
        if !self.shipped.is_empty() {
            if is_dir {
                self.has_shipped_descendant(rel)
            } else {
                self.is_shipped_file(rel)
            }
        } else {
            !self.is_ignored(rel, is_dir)
        }
    }
}

/// Shared directory-hint check matching symlinks to directories consistently across walkers.
pub(crate) fn is_dir_hint(path: &Path, file_type: fs::FileType) -> bool {
    file_type.is_dir() || (file_type.is_symlink() && fs::metadata(path).is_ok_and(|m| m.is_dir()))
}

/// Shared POSIX `/`-separated relative path formatter for `path` under `root`.
pub(crate) fn rel_posix(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).expect("path is always under root");
    slash_relative(rel)
}

/// Escape a file or directory basename into a literal `.gitignore` pattern (without trailing `/`).
pub(crate) fn escape_gitignore_pattern(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    let len = name.len();
    for (idx, ch) in name.char_indices() {
        let is_leading_special = idx == 0 && matches!(ch, '!' | '#');
        let is_trailing_space = idx + ch.len_utf8() == len && ch == ' ';
        if is_leading_special || is_trailing_space || matches!(ch, '\\' | '[' | ']' | '*' | '?') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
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
    compiled: &CompiledItemIgnore<'_>,
) -> Result<Vec<UnignoredAddition>, MarsError> {
    if compiled.shipped().is_empty() {
        return Ok(Vec::new());
    }
    let mut disk_files = Vec::new();
    collect_unignored_rel_files(installed_dir, installed_dir, compiled, &mut disk_files)?;

    let mut shipped_dirs: HashSet<&str> = HashSet::new();
    shipped_dirs.insert("");
    for path in compiled.shipped() {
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
        if compiled.is_shipped_file(&file) {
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
            collapsed.insert((
                format!("{dir}/"),
                format!("{}/", escape_gitignore_pattern(base)),
            ));
        } else {
            let base = file.rsplit('/').next().unwrap_or(&file);
            collapsed.insert((file.clone(), escape_gitignore_pattern(base)));
        }
    }

    Ok(collapsed
        .into_iter()
        .map(|(path, ignore_line)| UnignoredAddition { path, ignore_line })
        .collect())
}

/// Compare shipped files on disk in `installed_dir` against the pristine staged copy in
/// `source_dir` (and optional rewritten `SKILL.md` content) to list shipped files that were
/// modified or deleted locally.
pub(crate) fn find_changed_shipped_files(
    installed_dir: &Path,
    source_dir: &Path,
    rewritten_skill_md: Option<&str>,
    shipped: &[String],
) -> Vec<String> {
    let mut changed = Vec::new();
    for rel in shipped {
        let disk_file = installed_dir.join(rel);
        let Ok(disk_bytes) = fs::read(&disk_file) else {
            changed.push(rel.clone());
            continue;
        };
        let expected_matches = if rel == "SKILL.md"
            && let Some(rewritten) = rewritten_skill_md
        {
            disk_bytes == rewritten.as_bytes()
        } else {
            fs::read(source_dir.join(rel)).is_ok_and(|src_bytes| disk_bytes == src_bytes)
        };
        if !expected_matches {
            changed.push(rel.clone());
        }
    }
    changed
}

fn collect_unignored_rel_files(
    root: &Path,
    current: &Path,
    compiled: &CompiledItemIgnore<'_>,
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
        let rel_str = rel_posix(root, &path);
        let dir_hint = is_dir_hint(&path, file_type);
        if compiled.is_ignored(&rel_str, dir_hint) {
            continue;
        }
        if file_type.is_dir() {
            collect_unignored_rel_files(root, &path, compiled, out)?;
        } else {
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
            out.push(rel_posix(root, &path));
        }
    }
    Ok(())
}

/// The `.gitignore` in `dir`. One that is a link is not read, as in git: its rules are stored in
/// the project, and a package's link could point at any file.
fn read_gitignore(dir: &Path) -> Option<String> {
    let path = dir.join(".gitignore");
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    fs::read_to_string(&path).ok()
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
            if let Some(content) = read_gitignore(current) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn escape_gitignore_pattern_escapes_special_characters() {
        assert_eq!(escape_gitignore_pattern("__pycache__"), "__pycache__");
        assert_eq!(escape_gitignore_pattern("!x[1].md"), "\\!x\\[1\\].md");
        assert_eq!(escape_gitignore_pattern("#notes.txt"), "\\#notes.txt");
        assert_eq!(escape_gitignore_pattern("a*b?c\\d"), "a\\*b\\?c\\\\d");
        assert_eq!(escape_gitignore_pattern("trail "), "trail\\ ");
        // Mid-string `!` and `#` are literal in gitignore and stay clean.
        assert_eq!(escape_gitignore_pattern("a!b#c"), "a!b#c");
    }

    #[test]
    fn outside_git_base_root_falls_back_to_package_root() {
        let dir = TempDir::new().unwrap();
        let pkg = dir.path().join("pkg");
        let skill = pkg.join("skills/s");
        fs::create_dir_all(&skill).unwrap();
        fs::write(pkg.join(".gitignore"), "__pycache__/\n").unwrap();

        let base = resolve_ignore_base_root(&pkg, None);
        let (item_rel, ancestors) = collect_ancestor_ignores_from_base(&skill, &base);
        assert_eq!(item_rel, "skills/s");
        assert_eq!(ancestors.len(), 1);
        assert_eq!(ancestors[0].dir, "");
        assert_eq!(ancestors[0].content, "__pycache__/\n");
    }
}
