//! The block Mars owns in a repository's `info/exclude`, which git reads for every work tree and
//! never commits: what `machine_local::settled` decides to keep out of commits is listed there.
//!
//! Git reads only the common directory's `info/exclude`, so every linked work tree of a
//! repository shares the file, and git applies every pattern in it relative to each work tree's
//! root. Each work tree has one block, keyed by its canonical path, which every Mars since the block
//! exists can read, and all projects in the work tree share it. Nothing says whose a line is, and
//! its path can't: `settle` removes a line its project does not want only when that project's lock
//! records the path, or nothing is there any more. Another project whose file is missing lists it
//! again when its sync writes the file back.
//!
//! Lines are edited in place, under a lock file beside the file, because git gives a later pattern
//! precedence: moving a line of the user's can change what it means. A block whose work tree is gone
//! is dropped. A block with no closing marker is not one: what follows the marker may be the user's.
//!
//! This is a sync output, not how Mars finds a project: without git, or outside a work tree,
//! there is nothing to write. The work tree is found by walking up for `.git`, a directory or a
//! linked work tree's file.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::error::MarsError;
use crate::layout::Layout;

const BEGIN: &str = "# >>> mars: machine-local items of ";
const END: &str = "# <<< mars: machine-local items of ";

/// The git work tree holding a root, and its repository's common directory.
struct WorkTree {
    root: PathBuf,
    common_dir: PathBuf,
}

impl WorkTree {
    fn exclude(&self) -> PathBuf {
        self.common_dir.join("info").join("exclude")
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

/// `info/exclude`, line by line. The user's lines need not be UTF-8: git takes a path in any
/// encoding.
struct ExcludeFile {
    lines: Vec<Vec<u8>>,
}

/// The lines of a block, markers included, as a range of [`ExcludeFile::lines`].
struct Block {
    owner: String,
    range: std::ops::Range<usize>,
}

fn text(line: &[u8]) -> String {
    String::from_utf8_lossy(line)
        .trim_end_matches(['\r', '\n'])
        .to_string()
}

impl ExcludeFile {
    fn read(path: &Path) -> Result<Self, MarsError> {
        let content = match std::fs::read(path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(MarsError::io("read", path, error)),
        };
        Ok(Self {
            lines: content
                .split_inclusive(|byte| *byte == b'\n')
                .map(<[u8]>::to_vec)
                .collect(),
        })
    }

    /// Every block with both markers. One that another marker interrupts has lost its own.
    fn blocks(&self) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut open: Option<(usize, String)> = None;
        for (at, line) in self.lines.iter().enumerate() {
            let line = text(line);
            if let Some(owner) = line.strip_prefix(BEGIN) {
                open = Some((at, owner.to_string()));
            } else if let Some(closed) = line.strip_prefix(END)
                && let Some((start, owner)) = open.take()
                && owner == closed
            {
                blocks.push(Block {
                    owner,
                    range: start..at + 1,
                });
            }
        }
        blocks
    }

    /// Make the block of the work tree at `root` list `wanted`, and none of the other `recorded`
    /// lines nor any whose path is gone; drop the block of a work tree that is gone. Whether a
    /// line changed that is the project's: wanted or recorded.
    fn set(
        &mut self,
        root: &Path,
        key: &str,
        wanted: &BTreeSet<String>,
        recorded: &BTreeSet<PathBuf>,
    ) -> bool {
        let mut missing: BTreeSet<&String> = wanted.iter().collect();
        let mut dropped = BTreeSet::new();
        let mut insert_at = None;
        let mut own_changed = false;
        let blocks = self.blocks();
        for Block { owner, range } in &blocks {
            if owner != key {
                if !Path::new(owner).join(".git").exists() {
                    dropped.extend(range.clone());
                }
                continue;
            }
            let listed_lines = range.start + 1..range.end - 1;
            for (at, line) in listed_lines.clone().zip(&self.lines[listed_lines]) {
                let line = text(line);
                if wanted.contains(&line) {
                    missing.remove(&line);
                    continue;
                }
                let Some(path) = unpattern(&line).map(|path| resolved(&root.join(path))) else {
                    continue;
                };
                let own = recorded.contains(&path);
                own_changed |= own;
                if own || is_gone(&path) {
                    dropped.insert(at);
                }
            }
            insert_at.get_or_insert(range.end - 1);
        }
        own_changed |= !missing.is_empty();
        for Block { range, .. } in blocks.iter().filter(|block| block.owner == key) {
            let filled = (range.start + 1..range.end - 1).any(|at| !dropped.contains(&at));
            if !filled && (missing.is_empty() || insert_at != Some(range.end - 1)) {
                dropped.extend(range.clone());
            }
        }

        let mut added: Vec<Vec<u8>> = missing
            .iter()
            .map(|line| format!("{line}\n").into_bytes())
            .collect();
        if !added.is_empty() && insert_at.is_none() {
            let begin = format!("{BEGIN}{key}");
            added.insert(0, format!("{begin}\n").into_bytes());
            added.push(format!("{END}{key}\n").into_bytes());
            // A marker that lost its block gives way to the new one. An older Mars would read from
            // it to the new block's end, and take the user's lines between them.
            let lost = self.lines.iter().position(|line| text(line) == begin);
            dropped.extend(lost);
            insert_at = lost;
        }
        let insert_at = insert_at.unwrap_or(self.lines.len());
        if !added.is_empty()
            && insert_at == self.lines.len()
            && let Some(last) = self.lines.last_mut()
            && !last.ends_with(b"\n")
        {
            last.push(b'\n');
        }
        let mut lines = Vec::new();
        for (at, line) in std::mem::take(&mut self.lines).into_iter().enumerate() {
            if at == insert_at {
                lines.append(&mut added);
            }
            if !dropped.contains(&at) {
                lines.push(line);
            }
        }
        lines.append(&mut added);
        self.lines = lines;
        own_changed
    }
}

/// Whether nothing is at `path`, a dangling link being something. One that can't be looked at is not
/// gone.
fn is_gone(path: &Path) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    path.symlink_metadata()
        .is_err_and(|error| matches!(error.kind(), NotFound | NotADirectory))
}

/// `path` without `.` and `..`, which a target in `mars.toml` can have (`./tools`, `../shared`) and
/// git matches no pattern with.
fn resolved(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// The paths this work tree's block lists, whichever project's they are, as absolute paths. Empty
/// without a work tree or an unreadable file: a path that is not listed is only one Mars does not take for its own.
pub(crate) fn listed(layout: &Layout) -> BTreeSet<PathBuf> {
    let Some(tree) = work_tree(layout.root()) else {
        return BTreeSet::new();
    };
    let Ok(file) = ExcludeFile::read(&tree.exclude()) else {
        return BTreeSet::new();
    };
    file.blocks()
        .into_iter()
        .filter(|block| tree.root.to_str() == Some(&block.owner))
        .flat_map(|block| &file.lines[block.range])
        .filter_map(|line| unpattern(&text(line)))
        .map(|relative| resolved(&tree.root.join(relative)))
        .collect()
}

/// What [`settle`] did.
#[derive(Default)]
pub(crate) struct Settled {
    /// The file, when this project's lines in it changed. Dropping a line only because its path is
    /// gone is not a change to this project.
    pub changed: Option<PathBuf>,
    /// The paths a line cannot hold: with a line break, or not UTF-8.
    pub unlisted: Vec<PathBuf>,
}

/// List `paths`, and no other path of `recorded`, which is what this project's lock records or did
/// before this run. A `dry_run` answers the same without writing.
pub(crate) fn settle(
    layout: &Layout,
    paths: BTreeSet<PathBuf>,
    recorded: &BTreeSet<PathBuf>,
    dry_run: bool,
) -> Result<Settled, MarsError> {
    let Some(tree) = work_tree(layout.root()) else {
        return Ok(Settled::default());
    };
    let exclude = tree.exclude();
    // With no file there are no blocks: an empty block needs none.
    if paths.is_empty() && !exclude.is_file() {
        return Ok(Settled::default());
    }
    let Some(key) = tree.root.to_str().filter(|key| !has_line_break(key)) else {
        return Ok(Settled {
            changed: None,
            unlisted: paths.into_iter().collect(),
        });
    };
    let mut wanted = BTreeSet::new();
    let mut unlisted = Vec::new();
    for path in paths {
        let path = resolved(&path);
        let Ok(relative) = path.strip_prefix(&tree.root) else {
            continue;
        };
        match pattern(relative) {
            Some(line) => {
                wanted.insert(line);
            }
            None => unlisted.push(path),
        }
    }
    let recorded = recorded.iter().map(|path| resolved(path)).collect();
    let edit = || -> Result<(bool, Option<Vec<u8>>), MarsError> {
        let mut file = ExcludeFile::read(&exclude)?;
        let before = file.lines.concat();
        let own_changed = file.set(&tree.root, key, &wanted, &recorded);
        let after = file.lines.concat();
        Ok((own_changed, (after != before).then_some(after)))
    };
    // Checked before the lock: a git directory Mars cannot write (a sandbox's) fails nothing while
    // the file already says this.
    let (own_changed, content) = edit()?;
    if content.is_some() && !dry_run {
        let info = exclude.parent().expect("info/exclude has a parent");
        std::fs::create_dir_all(info)
            .map_err(|error| MarsError::io("create directory", info, error))?;
        let _lock = crate::fs::FileLock::acquire(&tree.common_dir.join("mars-exclude.lock"))?;
        if let (_, Some(content)) = edit()? {
            crate::fs::atomic_write(&exclude, &content)?;
        }
    }
    Ok(Settled {
        changed: own_changed.then_some(exclude),
        unlisted,
    })
}

fn has_line_break(text: &str) -> bool {
    text.contains(['\n', '\r'])
}

/// `relative` as an anchored gitignore pattern matching that one path; `None` when one line cannot
/// hold it.
fn pattern(relative: &Path) -> Option<String> {
    let slashed = relative
        .to_str()
        .filter(|path| !has_line_break(path))?
        .replace(std::path::MAIN_SEPARATOR, "/");
    let mut out = String::from("/");
    for ch in slashed.chars() {
        if matches!(ch, '*' | '?' | '[' | '\\' | '!' | '#') {
            out.push('\\');
        }
        out.push(ch);
    }
    if out.ends_with(' ') {
        out.insert(out.len() - 1, '\\');
    }
    Some(out)
}

/// The path a line of [`pattern`]'s matches, relative and with `/`; `None` for one that is not
/// anchored or has a wildcard, which Mars does not write.
fn unpattern(line: &str) -> Option<String> {
    let mut chars = line.strip_prefix('/')?.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push(chars.next()?),
            '*' | '?' | '[' => return None,
            ch => out.push(ch),
        }
    }
    Some(out)
}
