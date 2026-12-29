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

fn work_tree(root: &Path) -> Option<WorkTree> {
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

/// The bytes outside every block, and each block's patterns by owner. The user's lines need not be
/// UTF-8: git takes a path in any encoding.
#[derive(Default)]
struct Blocks {
    kept: Vec<u8>,
    owners: BTreeMap<String, BTreeSet<String>>,
}

fn read_blocks(exclude: &Path) -> Result<Blocks, MarsError> {
    let content = match std::fs::read(exclude) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(MarsError::io("read", exclude, error)),
    };
    let mut blocks = Blocks::default();
    let text = |line: &[u8]| {
        String::from_utf8_lossy(line)
            .trim_end_matches(['\r', '\n'])
            .to_string()
    };
    let mut lines = content.split_inclusive(|byte| *byte == b'\n');
    while let Some(line) = lines.next() {
        let marker = text(line);
        let Some(owner) = marker.strip_prefix(BEGIN) else {
            blocks.kept.extend_from_slice(line);
            continue;
        };
        let block = lines
            .by_ref()
            .map(text)
            .take_while(|line| line.strip_prefix(END) != Some(owner));
        blocks
            .owners
            .entry(owner.to_string())
            .or_default()
            .extend(block);
    }
    Ok(blocks)
}

/// The paths this work tree's block lists, as absolute paths. Empty without a work tree or an
/// unreadable file: a path that is not listed is only one Mars does not take for its own.
pub(crate) fn listed(layout: &Layout) -> BTreeSet<PathBuf> {
    let Some(tree) = work_tree(layout.root()) else {
        return BTreeSet::new();
    };
    let Ok(blocks) = read_blocks(&tree.exclude()) else {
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

/// After a sync published its lock: set this work tree's block to `paths` and drop any block
/// whose work tree is gone. The file, when that changes it, which a `dry_run` answers without
/// writing.
pub(crate) fn settle(
    layout: &Layout,
    paths: BTreeSet<PathBuf>,
    dry_run: bool,
) -> Result<Option<PathBuf>, MarsError> {
    let Some(tree) = work_tree(layout.root()) else {
        return Ok(None);
    };
    let exclude = tree.exclude();
    // With no file there are no blocks: an empty block needs none.
    if paths.is_empty() && !exclude.is_file() {
        return Ok(None);
    }
    let lines: BTreeSet<String> = paths
        .iter()
        .filter_map(|path| path.strip_prefix(&tree.root).ok())
        .map(pattern)
        .collect();
    // Checked before the lock: a git directory Mars cannot write (a sandbox's) fails nothing while
    // the file already says this.
    if rewritten(&tree, &lines)?.is_none() {
        return Ok(None);
    }
    if dry_run {
        return Ok(Some(exclude));
    }
    let info = exclude.parent().expect("info/exclude has a parent");
    std::fs::create_dir_all(info)
        .map_err(|error| MarsError::io("create directory", info, error))?;
    let _lock = crate::fs::FileLock::acquire(&tree.common_dir.join("mars-exclude.lock"))?;
    if let Some(content) = rewritten(&tree, &lines)? {
        crate::fs::atomic_write(&exclude, &content)?;
    }
    Ok(Some(exclude))
}

/// The exclude file with `tree`'s block listing `lines` and no block of a work tree that is gone;
/// `None` when it is so already.
fn rewritten(tree: &WorkTree, lines: &BTreeSet<String>) -> Result<Option<Vec<u8>>, MarsError> {
    let key = tree.key();
    let Blocks {
        kept: mut content,
        mut owners,
    } = read_blocks(&tree.exclude())?;
    let listed = owners.remove(&key).unwrap_or_default();
    let found = owners.len();
    owners.retain(|owner, _| Path::new(owner).join(".git").exists());
    if listed == *lines && owners.len() == found {
        return Ok(None);
    }
    owners.insert(key, lines.clone());

    if !content.is_empty() && !content.ends_with(b"\n") {
        content.push(b'\n');
    }
    for (owner, lines) in owners.iter().filter(|(_, lines)| !lines.is_empty()) {
        content.extend_from_slice(format!("{BEGIN}{owner}\n").as_bytes());
        for line in lines {
            content.extend_from_slice(format!("{line}\n").as_bytes());
        }
        content.extend_from_slice(format!("{END}{owner}\n").as_bytes());
    }
    Ok(Some(content))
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
