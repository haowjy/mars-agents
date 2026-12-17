//! The block Mars owns in a repository's `info/exclude`, which git reads for every work tree and
//! never commits: what `machine_local::settled` decides to keep out of commits is listed there.
//!
//! Git reads only the common directory's `info/exclude`, so every linked work tree of a
//! repository shares the file, and git applies every pattern in it relative to each work tree's
//! root. Each work tree has its own block, keyed by its canonical path, and `settle` rewrites
//! only its own block from the published lock, under a lock file beside it, by tmp+rename. A
//! block whose work tree is gone is dropped by the next sync of any work tree. Lines outside the
//! blocks are the user's and stay as they are.
//!
//! This is a sync output, not how Mars finds a project: without git, or outside a work tree,
//! there is nothing to write. The work tree is found by walking up for `.git`, a directory or a
//! linked work tree's file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::error::MarsError;
use crate::layout::Layout;

const BEGIN: &str = "# >>> mars: machine-local items of ";
const END: &str = "# <<< mars: machine-local items of ";

/// The git work tree holding `root`, and its repository's common directory.
pub(crate) struct WorkTree {
    pub root: PathBuf,
    common_dir: PathBuf,
}

impl WorkTree {
    fn exclude(&self) -> PathBuf {
        self.common_dir.join("info").join("exclude")
    }

    fn key(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }
}

pub(crate) fn work_tree(root: &Path) -> Option<WorkTree> {
    let root = dunce::canonicalize(root).ok()?;
    let top = root.ancestors().find(|dir| dir.join(".git").exists())?;
    let dot_git = top.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let content = std::fs::read_to_string(&dot_git).ok()?;
        let target = content.trim().strip_prefix("gitdir:")?.trim();
        top.join(target)
    };
    let common_dir = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(common) => git_dir.join(common.trim()),
        Err(_) => git_dir,
    };
    Some(WorkTree {
        root: top.to_path_buf(),
        common_dir: dunce::canonicalize(&common_dir).unwrap_or(common_dir),
    })
}

/// The lines outside every block, and each block's patterns by owner, in file order.
struct Blocks {
    kept: Vec<String>,
    owners: BTreeMap<String, Vec<String>>,
}

fn read_blocks(exclude: &Path) -> Result<(String, Blocks), MarsError> {
    let content = match std::fs::read_to_string(exclude) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut blocks = Blocks {
        kept: Vec::new(),
        owners: BTreeMap::new(),
    };
    let mut lines = content.lines();
    while let Some(line) = lines.next() {
        let Some(owner) = line.strip_prefix(BEGIN) else {
            blocks.kept.push(line.to_string());
            continue;
        };
        let block: Vec<String> = lines
            .by_ref()
            .take_while(|line| line.strip_prefix(END) != Some(owner))
            .map(str::to_string)
            .collect();
        blocks
            .owners
            .entry(owner.to_string())
            .or_default()
            .extend(block);
    }
    Ok((content, blocks))
}

/// The paths this work tree's block lists, as absolute paths. Empty without a work tree or an
/// unreadable file: a path that is not listed is only one Mars does not take for its own.
pub(crate) fn listed(layout: &Layout) -> BTreeSet<PathBuf> {
    let Some(tree) = work_tree(layout.root()) else {
        return BTreeSet::new();
    };
    let Ok((_, blocks)) = read_blocks(&tree.exclude()) else {
        return BTreeSet::new();
    };
    blocks
        .owners
        .get(&tree.key())
        .into_iter()
        .flatten()
        .filter_map(|pattern| unpattern(pattern))
        .map(|relative| tree.root.join(relative))
        .collect()
}

/// The repository's `info/exclude` and the 1-based numbers of its lines inside any work tree's
/// block, markers included: a path one of them matches is hidden by Mars, not ignored by the
/// user.
pub(crate) fn block_lines(layout: &Layout) -> Option<(PathBuf, BTreeSet<usize>)> {
    let tree = work_tree(layout.root())?;
    let exclude = tree.exclude();
    let content = std::fs::read_to_string(&exclude).unwrap_or_default();
    let mut lines = BTreeSet::new();
    let mut open: Option<&str> = None;
    for (index, line) in content.lines().enumerate() {
        match open {
            Some(owner) => {
                lines.insert(index + 1);
                if line.strip_prefix(END) == Some(owner) {
                    open = None;
                }
            }
            None => {
                if let Some(owner) = line.strip_prefix(BEGIN) {
                    lines.insert(index + 1);
                    open = Some(owner);
                }
            }
        }
    }
    Some((exclude, lines))
}

/// After a sync published its lock: set this work tree's block to `paths` and drop any block
/// whose work tree is gone.
pub(crate) fn settle(layout: &Layout, paths: BTreeSet<PathBuf>) -> Result<(), MarsError> {
    let Some(tree) = work_tree(layout.root()) else {
        return Ok(());
    };
    let exclude = tree.exclude();
    let key = tree.key();
    // With no file there are no blocks: an empty block needs none.
    if paths.is_empty() && !exclude.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(exclude.parent().expect("info/exclude has a parent"))?;
    let _lock = crate::fs::FileLock::acquire(&tree.common_dir.join("mars-exclude.lock"))?;
    let (content, blocks) = read_blocks(&exclude)?;
    let Blocks { mut kept, owners } = blocks;

    for (owner, lines) in owners {
        if owner != key && Path::new(&owner).join(".git").exists() {
            kept.push(format!("{BEGIN}{owner}"));
            kept.extend(lines);
            kept.push(format!("{END}{owner}"));
        }
    }

    let lines: BTreeSet<String> = paths
        .iter()
        .filter_map(|path| path.strip_prefix(&tree.root).ok())
        .map(pattern)
        .collect();
    if !lines.is_empty() {
        kept.push(format!("{BEGIN}{key}"));
        kept.extend(lines);
        kept.push(format!("{END}{key}"));
    }
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    if out != content {
        crate::fs::atomic_write(&exclude, out.as_bytes())?;
    }
    Ok(())
}

fn slash(relative: &Path) -> String {
    relative.to_string_lossy().replace('\\', "/")
}

/// `relative` as an anchored gitignore pattern matching that one path.
fn pattern(relative: &Path) -> String {
    let mut out = String::from("/");
    for ch in slash(relative).chars() {
        if matches!(ch, '*' | '?' | '[' | '\\' | '!' | '#') {
            out.push('\\');
        }
        out.push(ch);
    }
    if out.ends_with(' ') {
        out.insert(out.len() - 1, '\\');
    }
    out
}

/// The path a [`pattern`] matches, relative and with `/`; `None` for a line Mars did not write.
fn unpattern(pattern: &str) -> Option<String> {
    let mut chars = pattern.strip_prefix('/')?.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            out.push(chars.next()?);
        } else {
            out.push(ch);
        }
    }
    Some(out)
}
