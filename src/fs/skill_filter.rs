//! The single owner deciding which entries in an authored skill directory ship.
//!
//! - In a git work tree, untracked paths git ignores (respecting nested `.gitignore`,
//!   `info/exclude`, worktrees, and global excludes) are excluded; tracked files always ship.
//! - Outside a git work tree (or when `git` is unavailable, or the directory itself sits under a
//!   gitignored ancestor), [`SKILL_TOOLING_EXCLUDED_DIRS`] are excluded.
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

    /// Build the filter for an authored package root directory (not known to be a flat skill).
    pub(crate) fn for_dir(dir: &Path) -> Self {
        Self::for_skill(dir, false)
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

    pub(crate) fn is_tooling_fallback(&self) -> bool {
        matches!(self.mode, IgnoreMode::ToolingDirs)
    }

    /// Whether `relative` (relative to the skill directory) is excluded from shipping.
    pub(crate) fn is_excluded(&self, relative: &Path) -> bool {
        self.is_excluded_in_package(relative, true)
    }

    /// Whether `relative` (relative to a package root) is excluded. Outside git, tooling
    /// directories are excluded only when `in_skill_dir` is true, so a skill itself named
    /// `skills/build` or `skills/target` is still discovered.
    pub(crate) fn is_excluded_in_package(&self, relative: &Path, in_skill_dir: bool) -> bool {
        if self
            .extra_prefixes
            .iter()
            .any(|prefix| relative.starts_with(prefix))
        {
            return true;
        }
        if !matches!(self.mode, IgnoreMode::None)
            && relative
                .components()
                .any(|component| component.as_os_str() == ".git")
        {
            return true;
        }
        match &self.mode {
            IgnoreMode::None | IgnoreMode::CleanExport => false,
            IgnoreMode::ToolingDirs => {
                in_skill_dir
                    && relative.components().any(|component| {
                        component
                            .as_os_str()
                            .to_str()
                            .is_some_and(|name| SKILL_TOOLING_EXCLUDED_DIRS.contains(&name))
                    })
            }
            IgnoreMode::GitIgnored(ignored) => {
                if ignored.is_empty() {
                    return false;
                }
                let slash = slash_relative(relative);
                if slash.is_empty() {
                    return false;
                }
                if ignored.contains(&slash) {
                    return true;
                }
                let mut rest = slash.as_str();
                while let Some((parent, _)) = rest.rsplit_once('/') {
                    if ignored.contains(parent) {
                        return true;
                    }
                    rest = parent;
                }
                false
            }
        }
    }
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
