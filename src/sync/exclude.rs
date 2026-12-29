//! The block Mars owns in a repository's `info/exclude`, which git reads for every work tree and
//! never commits: what `machine_local::settled` decides to keep out of commits is listed there.
//!
//! Git reads only the common directory's `info/exclude`, so every linked work tree of a
//! repository shares the file, and git applies every pattern in it relative to each work tree's
//! root. Each work tree has one block, keyed by its canonical path, which every Mars since the block
//! exists can read, and all projects in the work tree share it. No marker says whose a line is: its
//! path does ([`WorkTree::owner`]).
//! `settle` edits only its project's lines, in place and under a lock file beside the file, because
//! git gives a later pattern precedence: moving a line of the user's can change what it means. It
//! also drops lines and blocks whose project or work tree is gone. A block with no closing marker is
//! not one: what follows the marker may be the user's.
//!
//! This is a sync output, not how Mars finds a project: without git, or outside a work tree,
//! there is nothing to write. The work tree is found by walking up for `.git`, a directory or a
//! linked work tree's file.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::error::MarsError;
use crate::layout::Layout;

const BEGIN: &str = "# >>> mars: machine-local items of ";
const END: &str = "# <<< mars: machine-local items of ";

/// Where in a target Mars installs items.
const ITEM_FOLDERS: [&str; 4] = ["agents", "skills", "hooks", "mcp"];

/// The git work tree holding `project`, and its repository's common directory.
struct WorkTree {
    root: PathBuf,
    common_dir: PathBuf,
    project: PathBuf,
}

/// Whose a listed path is.
enum Owner {
    Project(PathBuf),
    /// Mars's, of a project that is no longer there.
    Gone,
    /// No path Mars lists looks like this.
    NotMars,
}

impl WorkTree {
    fn exclude(&self) -> PathBuf {
        self.common_dir.join("info").join("exclude")
    }

    /// The nearest folder above `listed` that is a project and could have listed it. A folder is a
    /// project while it has a `mars.toml`, or a `.mars`, which stays when git checks out a branch
    /// without the `mars.toml`.
    fn owner(&self, listed: &Path) -> Owner {
        let mut owner = Owner::NotMars;
        for dir in listed
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(&self.root))
        {
            if !listed.strip_prefix(dir).is_ok_and(is_output) {
                continue;
            }
            if dir.join("mars.toml").exists() || dir.join(".mars").exists() {
                return Owner::Project(dir.to_path_buf());
            }
            owner = Owner::Gone;
        }
        owner
    }

    fn is_own(&self, listed: &Path) -> bool {
        matches!(self.owner(listed), Owner::Project(project) if project == self.project)
    }
}

/// Whether Mars could list `relative` for the project it is relative to: something in a dot folder,
/// a dot file, or an item in a target `mars.toml` names by path (`tools/x/skills/plan`). It keeps
/// an outer project's `.mytool/skills/plan` apart from what a project at `.mytool` itself lists.
fn is_output(relative: &Path) -> bool {
    let parts: Vec<&str> = relative
        .components()
        .filter_map(|part| part.as_os_str().to_str())
        .collect();
    let [first, _, rest @ ..] = parts.as_slice() else {
        return parts.iter().any(|part| part.starts_with('.'));
    };
    first.starts_with('.')
        || rest
            .split_last()
            .is_some_and(|(_, folders)| folders.iter().any(|part| ITEM_FOLDERS.contains(part)))
}

fn work_tree(root: &Path) -> Option<WorkTree> {
    let project = dunce::canonicalize(root).ok()?;
    let top = project.ancestors().find(|dir| dir.join(".git").exists())?;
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
        project,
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

    /// Make `tree`'s block list `wanted` for its project, and drop what is listed for a project or a
    /// work tree that is gone. Whether the project's own lines changed.
    fn set(&mut self, tree: &WorkTree, key: &str, wanted: &BTreeSet<String>) -> bool {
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
                let Some(listed) = unpattern(&line) else {
                    continue;
                };
                match tree.owner(&tree.root.join(listed)) {
                    Owner::Project(project) if project == tree.project => own_changed = true,
                    Owner::Gone => {}
                    Owner::Project(_) | Owner::NotMars => continue,
                }
                dropped.insert(at);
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

/// The paths listed for this project, as absolute paths. Empty without a work tree or an
/// unreadable file: a path that is not listed is only one Mars does not take for its own.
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
        .map(|relative| tree.root.join(relative))
        .filter(|path| tree.is_own(path))
        .collect()
}

/// What [`settle`] did.
#[derive(Default)]
pub(crate) struct Settled {
    /// The file, when this project's lines in it changed. Dropping another's is not a change to
    /// this project.
    pub changed: Option<PathBuf>,
    /// The paths a line cannot hold: with a line break, or not UTF-8.
    pub unlisted: Vec<PathBuf>,
}

/// After a sync published its lock: list `paths` for this project and no other. A `dry_run` answers
/// the same without writing.
pub(crate) fn settle(
    layout: &Layout,
    paths: BTreeSet<PathBuf>,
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
    let edit = || -> Result<(bool, Option<Vec<u8>>), MarsError> {
        let mut file = ExcludeFile::read(&exclude)?;
        let before = file.lines.concat();
        let own_changed = file.set(&tree, key, &wanted);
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
