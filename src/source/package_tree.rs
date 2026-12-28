//! The link rule's tree of a folder on disk: an author's package for `mars check`, and a path
//! source. The rule itself (`links`) never reads the disk.

use std::ffi::OsStr;
use std::fs;
use std::path::Path;

use super::links::{Node, Tree};
use crate::error::MarsError;
use crate::fs::TreeIgnoreFilter;
use crate::fs::ignore::slash_relative;
use crate::platform::process::{git_toplevel, run_git, run_git_with};

/// The folder as a consumer would get it: in git, what a download of it would hold once the author
/// commits ([`git_tree`]); outside git, its files after the ignore rules.
pub(crate) fn package_tree(folder: &Path) -> Result<Tree, MarsError> {
    let canonical = dunce::canonicalize(folder)?;
    match git_toplevel(&canonical) {
        Some(toplevel) => git_tree(&canonical, &toplevel),
        None => disk_tree(&canonical, &TreeIgnoreFilter::for_package(&canonical)),
    }
}

/// The folder's entries that `filter` keeps, links unfollowed.
pub(crate) fn disk_tree(folder: &Path, filter: &TreeIgnoreFilter) -> Result<Tree, MarsError> {
    let mut tree = Tree::default();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = fs::read_dir(&dir).map_err(|error| MarsError::io("read", &dir, error))?;
        for entry in entries {
            let path = entry
                .map_err(|error| MarsError::io("read", &dir, error))?
                .path();
            let relative = slash_relative(path.strip_prefix(folder).unwrap_or(&path));
            let kind = fs::symlink_metadata(&path)
                .map_err(|error| MarsError::io("read", &path, error))?
                .file_type();
            if filter.is_excluded(&relative, kind.is_dir(), None) {
                continue;
            }
            if kind.is_symlink() {
                let target =
                    fs::read_link(&path).map_err(|error| MarsError::io("read", &path, error))?;
                // A target Windows wrote with `\` is the same target git stores with `/`.
                let target = target.to_string_lossy().replace('\\', "/");
                tree.insert(&relative, Node::Link(target));
            } else if kind.is_dir() {
                tree.insert(&relative, Node::Dir);
                pending.push(path);
            } else if kind.is_file() {
                tree.insert(&relative, Node::File);
            }
        }
    }
    Ok(tree)
}

/// What `git archive` would write for `folder` if the author committed every change now: the
/// changes are staged into a copy of the index with a scratch object folder, so the author's index
/// and objects are untouched. `export-ignore`, ignored files and submodules come out as a download
/// has them.
fn git_tree(folder: &Path, toplevel: &Path) -> Result<Tree, MarsError> {
    let scratch = crate::fs::temp_dir()?;
    let git_path = |name: &str| -> Result<std::path::PathBuf, MarsError> {
        let path = run_git(
            &["rev-parse", "--path-format=absolute", "--git-path", name],
            folder,
            "find the repository's files",
        )?;
        Ok(std::path::PathBuf::from(path))
    };
    let index = scratch.path().join("index");
    let author_index = git_path("index")?;
    if author_index.is_file() {
        fs::copy(&author_index, &index)
            .map_err(|error| MarsError::io("copy", &author_index, error))?;
    }
    let objects = scratch.path().join("objects");
    fs::create_dir(&objects).map_err(|error| MarsError::io("create directory", &objects, error))?;
    let alternates = git_path("objects")?;
    let env: [(&str, &OsStr); 3] = [
        ("GIT_INDEX_FILE", index.as_os_str()),
        ("GIT_OBJECT_DIRECTORY", objects.as_os_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", alternates.as_os_str()),
    ];
    let context = "read the package as a download would hold it";
    run_git_with(&["add", "--all", "--", "."], folder, &env, context)?;
    let tree = run_git_with(&["write-tree"], folder, &env, context)?;
    let tar = scratch.path().join("package.tar");
    let output = format!("--output={}", tar.display());
    let inside = slash_relative(folder.strip_prefix(toplevel).unwrap_or(Path::new("")));
    let mut args = vec![
        "archive",
        "--format=tar",
        "--prefix=commit/",
        &output,
        &tree,
    ];
    if !inside.is_empty() {
        args.extend(["--", &inside]);
    }
    run_git_with(&args, toplevel, &env, context)?;
    let file = fs::File::open(&tar).map_err(|error| MarsError::io("open", &tar, error))?;
    super::archive::read_tree(std::io::BufReader::new(file), &inside)
}
