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

use std::collections::HashSet;
use std::path::{Component, Path};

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
}

#[derive(Debug, Clone)]
enum IgnoreMode {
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
    /// Build the filter for an authored package root, asked about the skill directories in it
    /// through [`Self::is_excluded_in_skill`]; git runs once for the whole package.
    pub(crate) fn for_package(root: &Path) -> Self {
        let mode = match crate::platform::process::git_ignored_paths(root) {
            Some(ignored) => IgnoreMode::GitIgnored(ignored),
            None => IgnoreMode::ToolingDirs,
        };
        Self { mode }
    }

    /// Filter for a clean git export (already contains only committed files).
    pub(crate) fn clean_export() -> Self {
        Self {
            mode: IgnoreMode::CleanExport,
        }
    }

    /// Whether `relative`, an entry of the skill directory `skill_dir` (relative to this
    /// filter's root), is excluded from shipping.
    pub(crate) fn is_excluded_in_skill(&self, skill_dir: &Path, relative: &Path) -> bool {
        if has_component(relative, |name| name == ".git") {
            return true;
        }
        let tooling =
            || has_component(relative, |name| SKILL_TOOLING_EXCLUDED_DIRS.contains(&name));
        match &self.mode {
            IgnoreMode::CleanExport => false,
            IgnoreMode::ToolingDirs => tooling(),
            IgnoreMode::GitIgnored(ignored) => {
                if under_ignored(ignored, &slash_relative(skill_dir)) {
                    tooling()
                } else {
                    under_ignored(ignored, &slash_relative(&skill_dir.join(relative)))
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
