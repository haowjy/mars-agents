//! The link rule's tree of an author's folder, for `mars check`: only names and links are read, never
//! what a file holds. The rule itself (`links`) never reads the disk.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::links::{Node, Tree};
use crate::error::MarsError;
use crate::fs::TreeIgnoreFilter;
use crate::fs::ignore::slash_relative;
use crate::platform::process::{
    git_ls_files, git_makes_links, git_paths_with_attribute, git_toplevel,
};

/// The folder as a consumer would get it: in git, what a download of it would hold once the author
/// commits ([`git_tree`]); outside git, or where the repository has none of it (it ignores the
/// folder), its files after the ignore rules.
pub(crate) fn package_tree(folder: &Path) -> Result<Tree, MarsError> {
    let canonical = dunce::canonicalize(folder)?;
    match git_tree(&canonical)? {
        Some(tree) => Ok(tree),
        None => disk_tree(&canonical),
    }
}

/// The folder's entries that the ignore rules keep, links unfollowed.
fn disk_tree(folder: &Path) -> Result<Tree, MarsError> {
    let filter = TreeIgnoreFilter::for_package(folder);
    let mut tree = Tree::default();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = fs::read_dir(&dir).map_err(|error| MarsError::io("read", &dir, error))?;
        for entry in entries {
            let path = entry
                .map_err(|error| MarsError::io("read", &dir, error))?
                .path();
            let relative = slash_relative(path.strip_prefix(folder).unwrap_or(&path));
            let Some(node) = disk_node(&path)? else {
                continue;
            };
            if filter.is_excluded(&relative, node == Node::Dir, None) {
                continue;
            }
            if node == Node::Dir {
                pending.push(path);
            }
            tree.insert(&relative, node);
        }
    }
    Ok(tree)
}

/// What is at `path`, a link unfollowed; `None` for nothing, or a special file.
fn disk_node(path: &Path) -> Result<Option<Node>, MarsError> {
    let kind = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata.file_type(),
        Err(error) if crate::package_prepare::is_absent(&error) => return Ok(None),
        Err(error) => return Err(MarsError::io("read", path, error)),
    };
    Ok(if kind.is_symlink() {
        let target = fs::read_link(path).map_err(|error| MarsError::io("read", path, error))?;
        // A target Windows wrote with `\` is the same target git stores with `/`.
        let target = target.to_string_lossy().replace('\\', "/");
        Some(Node::Link(target))
    } else if kind.is_dir() {
        Some(Node::Dir)
    } else {
        kind.is_file().then_some(Node::File)
    })
}

/// What `git archive` would write for `folder` if the author committed every change now: the files
/// git tracks or would add, less those marked `export-ignore`. A submodule or a repository inside
/// it is an empty folder. `None` when the repository has none of it, or there is none.
fn git_tree(folder: &Path) -> Result<Option<Tree>, MarsError> {
    if git_toplevel(folder).is_none() {
        return Ok(None);
    }
    let listed = (
        git_ls_files(folder, &["--stage"]),
        git_ls_files(folder, &["--others", "--exclude-standard"]),
    );
    let (Some(tracked), Some(untracked)) = listed else {
        return Ok(None);
    };
    // By path, whether git has it as a link.
    let mut paths: Vec<(&str, bool)> = tracked
        .iter()
        .filter_map(|entry| entry.split_once('\t'))
        .map(|(meta, path)| (path, meta.starts_with("120000 ")))
        .collect();
    // A repository inside this one is listed as its folder, with a `/`.
    let untracked = untracked.iter().map(|path| path.trim_end_matches('/'));
    paths.extend(untracked.map(|path| (path, false)));
    if paths.is_empty() {
        return Ok(None);
    }

    let links_are_files = paths.iter().any(|(_, link)| *link) && !git_makes_links(folder);
    let mut nodes = Vec::new();
    for (path, link) in paths {
        // A tracked file the author deleted is not there.
        let Some(node) = disk_node(&folder.join(path))? else {
            continue;
        };
        nodes.push(match node {
            Node::File if link && links_are_files => {
                let file = folder.join(path);
                let target = fs::read_to_string(&file)
                    .map_err(|error| MarsError::io("read", &file, error))?;
                (path, Node::Link(target))
            }
            node => (path, node),
        });
    }

    let own = |path: &str, node: &Node| match node {
        Node::Dir => format!("{path}/"),
        _ => path.to_owned(),
    };
    let asked: BTreeSet<String> = nodes
        .iter()
        .flat_map(|(path, node)| folders_above(path).chain([own(path, node)]))
        .collect();
    let Some(ignored) = git_paths_with_attribute(folder, "export-ignore", asked.into_iter()) else {
        return Ok(None);
    };
    let mut tree = Tree::default();
    for (path, node) in nodes {
        let mut judged = folders_above(path).chain([own(path, &node)]);
        if !judged.any(|path| ignored.contains(&path)) {
            tree.insert(path, node);
        }
    }
    Ok(Some(tree))
}

/// Each folder `path` is in, ending in `/`.
fn folders_above(path: &str) -> impl Iterator<Item = String> + '_ {
    path.match_indices('/')
        .map(|(end, _)| path[..=end].to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::platform::process::run_git;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn tree_in_git_holds_what_a_download_would() {
        let dir = TempDir::new().unwrap();
        let package = dir.path().join("package");
        run_git(&["init", "-q"], dir.path(), "test").unwrap();
        write(dir.path(), ".gitattributes", "tests/ export-ignore\n");
        write(&package, ".gitignore", "built.md\n");
        for path in ["new.md", "built.md", "tests/t.md", "nested/n.md"] {
            write(&package, path, "text");
        }
        // `git add` refuses a repository with no commit, so staging the folder would fail.
        run_git(&["init", "-q"], &package.join("nested"), "test").unwrap();
        for (link, target) in [
            ("a", "new.md"),
            ("b", "built.md"),
            ("c", "tests/t.md"),
            ("d", "nested/n.md"),
        ] {
            std::os::unix::fs::symlink(target, package.join(link)).unwrap();
        }

        let left_out = package_tree(&package).unwrap().copies().left_out;

        let paths: Vec<&str> = left_out.iter().map(|link| link.path.as_str()).collect();
        assert_eq!(paths, ["b", "c", "d"]);
    }

    #[test]
    fn folder_the_repository_ignores_is_read_from_disk() {
        let dir = TempDir::new().unwrap();
        run_git(&["init", "-q"], dir.path(), "test").unwrap();
        write(dir.path(), ".gitignore", "package/\n");
        let package = dir.path().join("package");
        write(&package, "new.md", "text");
        std::os::unix::fs::symlink("new.md", package.join("a")).unwrap();
        std::os::unix::fs::symlink("nowhere", package.join("b")).unwrap();

        let left_out = package_tree(&package).unwrap().copies().left_out;

        assert_eq!(left_out.len(), 1);
        assert_eq!(left_out[0].path, "b");
    }
}
