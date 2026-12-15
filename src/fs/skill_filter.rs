//! The single owner deciding which entries in an authored skill directory ship.
//!
//! - In a git work tree, untracked paths git ignores (respecting nested `.gitignore`,
//!   `info/exclude`, worktrees, submodules, and global excludes) are excluded; tracked files
//!   always ship.
//! - Outside a git work tree (or when `git` is unavailable, or the skill directory itself is
//!   gitignored, as a personal skill kept out of the repository is),
//!   [`SKILL_TOOLING_EXCLUDED_DIRS`] are excluded.
//! - Only a skill directory's contents are filtered: which items exist is never decided here.
//! - `.git` is always excluded from skill trees.
//! - Flat root skills (`is_flat = true`) also exclude [`super::FLAT_SKILL_EXCLUDED_TOP_LEVEL`] at
//!   the top level, plus any caller-supplied extra prefixes.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Tooling directories excluded from skill folders when git is unavailable or the directory is not
/// in a git work tree.
pub const SKILL_TOOLING_EXCLUDED_DIRS: &[&str] = &[
    ".direnv",
    ".venv",
    "__pycache__",
    "build",
    "dist",
    "node_modules",
    "target",
];

#[derive(Debug, Clone)]
pub(crate) struct SkillContentFilter {
    mode: IgnoreMode,
    extra_prefixes: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
enum IgnoreMode {
    /// No skill-ignore filtering (used for non-skill authored subtrees).
    None,
    /// Clean git commit export (already contains only committed files): exclude `.git` only.
    CleanExport,
    /// Inside a git work tree: untracked paths git ignores, relative to the root directory with
    /// `/` separators and no trailing slash.
    GitIgnored(HashSet<String>),
    /// Outside a git work tree (or git unavailable / directory itself ignored): exclude
    /// [`SKILL_TOOLING_EXCLUDED_DIRS`].
    ToolingDirs,
}

impl SkillContentFilter {
    /// Build the filter for an authored skill directory (flat root skill or nested `skills/<name>`).
    pub(crate) fn for_skill(skill_dir: &Path, is_flat: bool) -> Self {
        let mode = match crate::platform::process::git_ignored_paths(skill_dir) {
            Some(ignored) => IgnoreMode::GitIgnored(ignored),
            None => IgnoreMode::ToolingDirs,
        };
        let extra_prefixes = if is_flat {
            super::FLAT_SKILL_EXCLUDED_TOP_LEVEL
                .iter()
                .map(PathBuf::from)
                .collect()
        } else {
            Vec::new()
        };
        Self {
            mode,
            extra_prefixes,
        }
    }

    /// Build the filter for an authored package root, asked about the skill directories in it
    /// through [`Self::is_excluded_in_skill`]; git runs once for the whole package.
    pub(crate) fn for_package(root: &Path) -> Self {
        Self::for_skill(root, false)
    }

    /// Filter for a clean git export (already contains only committed files).
    pub(crate) fn clean_export() -> Self {
        Self {
            mode: IgnoreMode::CleanExport,
            extra_prefixes: Vec::new(),
        }
    }

    /// Filter that excludes nothing (for non-skill authored subtrees such as hooks or MCP servers).
    pub(crate) fn empty() -> Self {
        Self {
            mode: IgnoreMode::None,
            extra_prefixes: Vec::new(),
        }
    }

    /// Attach additional relative prefixes to exclude (e.g. target directories for flat self skills
    /// or generated plugin roots during publish fingerprinting).
    pub(crate) fn with_extra_prefixes(
        mut self,
        prefixes: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        self.extra_prefixes.extend(prefixes);
        self
    }

    /// Whether `relative` (relative to the skill directory) is excluded from shipping.
    pub(crate) fn is_excluded(&self, relative: &Path) -> bool {
        self.is_excluded_in_skill(Path::new(""), relative)
    }

    /// Whether `relative`, an entry of the skill directory `skill_dir` (relative to this
    /// filter's root), is excluded from shipping.
    pub(crate) fn is_excluded_in_skill(&self, skill_dir: &Path, relative: &Path) -> bool {
        let full = skill_dir.join(relative);
        if self
            .extra_prefixes
            .iter()
            .any(|prefix| full.starts_with(prefix))
        {
            return true;
        }
        if matches!(self.mode, IgnoreMode::None) {
            return false;
        }
        if has_component(relative, |name| name == ".git") {
            return true;
        }
        let tooling =
            || has_component(relative, |name| SKILL_TOOLING_EXCLUDED_DIRS.contains(&name));
        match &self.mode {
            IgnoreMode::None | IgnoreMode::CleanExport => false,
            IgnoreMode::ToolingDirs => tooling(),
            IgnoreMode::GitIgnored(ignored) => {
                if under_ignored(ignored, &slash_relative(skill_dir)) {
                    tooling()
                } else {
                    under_ignored(ignored, &slash_relative(&full))
                }
            }
        }
    }
}

fn has_component(path: &Path, matches: impl Fn(&str) -> bool) -> bool {
    path.components()
        .any(|component| component.as_os_str().to_str().is_some_and(&matches))
}

/// Whether `path` or one of its ancestors is in `ignored`; the root (`""`) never is.
fn under_ignored(ignored: &HashSet<String>, path: &str) -> bool {
    let mut rest = path;
    while !rest.is_empty() {
        if ignored.contains(rest) {
            return true;
        }
        rest = rest.rsplit_once('/').map_or("", |(parent, _)| parent);
    }
    false
}

fn slash_relative(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}
