//! Archive extraction, and publishing a content directory into the cache. A cache entry is
//! `tree/`, the commit's files, beside `left-out.json`, the links that could not be copied.

use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use super::links::{Copy, LeftOut, Node, Tree};
use crate::error::MarsError;
use crate::platform::fs::{
    installed_mode_from, publish_cache_dir_if_absent, safe_remove, set_mode,
};
use tar::Archive;

/// The file beside a content directory's `tree/` that lists the links left out of it.
const LEFT_OUT_FILE: &str = "left-out.json";

/// Publish `tree`, a content directory's `tree/`, whole: `populate` writes the files into the
/// folder it is given and returns the links it left out, which are written beside them. Both are
/// published by one rename, so a reader that finds the tree finds its list.
pub(crate) fn publish_archive_entry<F>(tree: &Path, populate: F) -> Result<PathBuf, MarsError>
where
    F: FnOnce(&Path) -> Result<Vec<LeftOut>, MarsError>,
{
    if tree.exists() {
        return Ok(tree.to_path_buf());
    }
    let entry = tree
        .parent()
        .expect("a content tree is inside its cache entry");
    let archives_dir = entry.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(archives_dir)
        .map_err(|error| MarsError::io("create directory", archives_dir, error))?;

    let temp_dir = tempfile::Builder::new()
        .prefix(".tmp-")
        .tempdir_in(archives_dir)
        .map_err(|error| MarsError::io("write", entry, crate::fs::without_temp_name(error)))?;

    let staged_tree = temp_dir.path().join(TREE_DIR);
    let populated = populate(&staged_tree).and_then(|left_out| {
        let list = temp_dir.path().join(LEFT_OUT_FILE);
        let json = serde_json::to_vec_pretty(&left_out).expect("a left-out list serializes");
        fs::write(&list, json).map_err(|error| MarsError::io("write", &list, error))
    });
    populated.map_err(|error| error.relocated(temp_dir.path(), entry))?;

    let temp_path = temp_dir.keep();
    if let Err(err) = publish_cache_dir_if_absent(&temp_path, entry) {
        let _ = safe_remove(&temp_path);
        return Err(err);
    }

    Ok(tree.to_path_buf())
}

/// The folder inside a cache entry that holds the commit's files.
pub(crate) const TREE_DIR: &str = "tree";

/// The links left out of a content directory's `tree/`, by path in the repository.
pub(crate) fn left_out(tree: &Path) -> Result<Vec<LeftOut>, MarsError> {
    let list = tree.with_file_name(LEFT_OUT_FILE);
    let bytes = fs::read(&list).map_err(|error| MarsError::io("read", &list, error))?;
    serde_json::from_slice(&bytes).map_err(|error| MarsError::InvalidRequest {
        message: format!(
            "{} is not a list of links: {error}; delete its folder to fetch the package again",
            list.display()
        ),
    })
}

/// The path of a tar entry that `git archive` made, without its top directory and with `/`
/// between components; `None` for the top directory itself. A path that would leave the archive
/// is refused.
fn entry_relative(entry_path: &Path) -> Result<Option<String>, MarsError> {
    if entry_path.is_absolute() {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "archive entry contains absolute path: {}",
                entry_path.display()
            ),
        });
    }
    let mut relative = Vec::new();
    for component in entry_path.components().skip(1) {
        match component {
            Component::Normal(seg) => relative.push(seg.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(MarsError::InvalidRequest {
                    message: format!(
                        "archive entry attempts parent traversal: {}",
                        entry_path.display()
                    ),
                });
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(MarsError::InvalidRequest {
                    message: format!("archive entry has invalid path: {}", entry_path.display()),
                });
            }
        }
    }
    Ok((!relative.is_empty()).then(|| relative.join("/")))
}

/// What a tar entry is in the link rule's tree: hard links and special files are none of these.
fn entry_node<R: Read>(entry: &tar::Entry<'_, R>) -> Result<Option<Node>, MarsError> {
    let entry_type = entry.header().entry_type();
    Ok(if entry_type.is_dir() {
        Some(Node::Dir)
    } else if entry_type.is_symlink() {
        entry
            .link_name()?
            .map(|target| Node::Link(target.to_string_lossy().into_owned()))
    } else if entry_type.is_file() {
        Some(Node::File)
    } else {
        None
    })
}

/// The link rule's tree of the entries of a `git archive` tar at or below `folder`, by path from
/// `folder`. Nothing is written.
pub(crate) fn read_tree(tar: impl Read, folder: &str) -> Result<Tree, MarsError> {
    let mut tree = Tree::default();
    for entry in Archive::new(tar).entries()? {
        let entry = entry?;
        let Some(relative) = entry_relative(&entry.path()?)? else {
            continue;
        };
        let inside = match folder {
            "" => Some(relative.as_str()),
            folder => relative
                .strip_prefix(folder)
                .and_then(|rest| rest.strip_prefix('/')),
        };
        if let (Some(path), Some(node)) = (inside, entry_node(&entry)?) {
            tree.insert(path, node);
        }
    }
    Ok(tree)
}

/// Unpack a tar that `git archive` made, here or at GitHub, without its top directory, into
/// `dest`. Its links are not made: each one that resolves inside the archive is written as a copy
/// of what it reaches (`links::Tree::copies`), and the rest are returned.
pub(crate) fn extract_and_strip_archive(
    tar: impl Read,
    dest: &Path,
) -> Result<Vec<LeftOut>, MarsError> {
    let mut tree = Tree::default();
    fs::create_dir_all(dest).map_err(|error| MarsError::io("create directory", dest, error))?;

    for entry in Archive::new(tar).entries()? {
        let mut entry = entry?;
        let Some(relative) = entry_relative(&entry.path()?)? else {
            continue;
        };
        let Some(node) = entry_node(&entry)? else {
            continue;
        };
        let target_path = on_disk(dest, &relative);
        match node {
            Node::Dir => fs::create_dir_all(&target_path)
                .map_err(|error| MarsError::io("create directory", &target_path, error))?,
            Node::Link(_) => {}
            Node::File => {
                if let Some(parent) = target_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| MarsError::io("create directory", parent, error))?;
                }
                fs::File::create(&target_path)
                    .and_then(|mut output| io::copy(&mut entry, &mut output))
                    .map_err(|error| MarsError::io("unpack", &target_path, error))?;
                set_mode(&target_path, installed_mode_from(entry.header().mode()?))?;
            }
        }
        tree.insert(&relative, node);
    }

    if let Some(link) = tree.entry_below_link() {
        return Err(MarsError::InvalidRequest {
            message: format!("archive has entries inside its link `{link}`"),
        });
    }
    let outcome = tree.copies();
    // A copy never replaces what is there: on a case-insensitive disk `claude.md -> CLAUDE.md`
    // names its own target, and writing it would empty the file. The archive's own entry stays,
    // and so does what is below a folder that could not be made.
    let mut taken: Vec<&str> = Vec::new();
    for copy in &outcome.copies {
        let to = match copy {
            Copy::Dir(to) | Copy::File { to, .. } => to.as_str(),
        };
        if taken
            .iter()
            .any(|folder| super::links::is_at_or_below(to, folder))
        {
            continue;
        }
        let path = on_disk(dest, to);
        let made = match copy {
            Copy::Dir(_) => fs::create_dir(&path),
            Copy::File { from, .. } => copy_new(&on_disk(dest, from), &path),
        };
        match made {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if matches!(copy, Copy::Dir(_)) {
                    taken.push(to);
                }
            }
            Err(error) => return Err(MarsError::io("unpack", &path, error)),
        }
    }
    Ok(outcome.left_out)
}

/// Copy `from`, a file this extraction wrote, to a new file at `to`, with its mode.
fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    io::copy(&mut fs::File::open(from)?, &mut output)?;
    fs::set_permissions(to, fs::metadata(from)?.permissions())
}

fn on_disk(dest: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(dest.to_path_buf(), |path, part| path.join(part))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::links::Reason;
    use flate2::Compression;
    use flate2::read::GzDecoder;
    use flate2::write::GzEncoder;
    use std::io::Write;
    use tar::Builder;
    use tempfile::TempDir;

    /// A `git archive` tar of `files` (path, contents) and `links` (path, target), in that order.
    fn tar_of(files: &[(&str, &str)], links: &[(&str, &str)]) -> Vec<u8> {
        let mut builder = Builder::new(Vec::new());
        for (path, contents) in files {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(contents.len() as u64);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("repo/{path}"), contents.as_bytes())
                .unwrap();
        }
        for (path, target) in links {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_mode(0o777);
            header.set_size(0);
            builder
                .append_link(&mut header, format!("repo/{path}"), target)
                .unwrap();
        }
        builder.into_inner().unwrap()
    }

    /// Every file under `dir`, by `/` path, with its contents.
    fn files_in(dir: &Path) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for entry in walkdir::WalkDir::new(dir).sort_by_file_name() {
            let entry = entry.unwrap();
            assert!(
                !entry.path_is_symlink(),
                "made a link: {}",
                entry.path().display()
            );
            if entry.file_type().is_file() {
                let path = entry.path().strip_prefix(dir).unwrap();
                found.push((
                    crate::fs::ignore::slash_relative(path),
                    fs::read_to_string(entry.path()).unwrap(),
                ));
            }
        }
        found
    }

    fn write_tar_field(dst: &mut [u8], value: &[u8]) {
        let len = value.len().min(dst.len());
        dst[..len].copy_from_slice(&value[..len]);
    }

    fn write_tar_octal(dst: &mut [u8], value: u64) {
        let width = dst.len().saturating_sub(1);
        let octal = format!("{value:0width$o}");
        let bytes = octal.as_bytes();
        let copy_len = bytes.len().min(width);
        dst[..copy_len].copy_from_slice(&bytes[..copy_len]);
        dst[dst.len() - 1] = 0;
    }

    fn build_raw_tar_gz_single_file(path: &str, contents: &[u8]) -> Vec<u8> {
        let mut header = [0_u8; 512];
        write_tar_field(&mut header[0..100], path.as_bytes());
        write_tar_octal(&mut header[100..108], 0o644);
        write_tar_octal(&mut header[108..116], 0);
        write_tar_octal(&mut header[116..124], 0);
        write_tar_octal(&mut header[124..136], contents.len() as u64);
        write_tar_octal(&mut header[136..148], 0);
        header[156] = b'0';
        write_tar_field(&mut header[257..263], b"ustar\0");
        write_tar_field(&mut header[263..265], b"00");

        for b in &mut header[148..156] {
            *b = b' ';
        }
        let checksum: u32 = header.iter().map(|b| *b as u32).sum();
        let checksum_field = format!("{checksum:06o}\0 ");
        write_tar_field(&mut header[148..156], checksum_field.as_bytes());

        let mut tar = Vec::new();
        tar.extend_from_slice(&header);
        tar.extend_from_slice(contents);
        let padding = (512 - (contents.len() % 512)) % 512;
        tar.extend(vec![0_u8; padding]);
        tar.extend(vec![0_u8; 1024]);

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn extract_and_strip_archive_rejects_parent_traversal() {
        let tarball = build_raw_tar_gz_single_file("repo-abc/../escape.txt", b"bad");
        let out = TempDir::new().unwrap();

        let err = extract_and_strip_archive(GzDecoder::new(&tarball[..]), out.path()).unwrap_err();
        assert!(matches!(err, MarsError::InvalidRequest { .. }));
        assert!(!out.path().join("escape.txt").exists());
    }

    #[test]
    fn link_above_the_archive_brings_in_nothing() {
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("secret"), "outside").unwrap();
        let out = outside.path().join("out");
        let tar = tar_of(
            &[("a/file", "in")],
            &[("a/up", "../../secret"), ("a/dir", "../..")],
        );

        let left_out = extract_and_strip_archive(&tar[..], &out).unwrap();

        assert_eq!(files_in(&out), [("a/file".into(), "in".into())]);
        assert!(left_out.iter().all(|link| link.reason == Reason::Outside));
        assert_eq!(left_out.len(), 2);
    }

    #[test]
    fn absolute_link_brings_in_nothing() {
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("secret"), "outside").unwrap();
        let out = outside.path().join("out");
        let secret = outside.path().join("secret").display().to_string();
        let tar = tar_of(
            &[],
            &[
                ("posix", &secret),
                ("drive", "C:/secret"),
                ("unc", "\\\\host\\secret"),
            ],
        );

        let left_out = extract_and_strip_archive(&tar[..], &out).unwrap();

        assert!(files_in(&out).is_empty());
        assert!(left_out.iter().all(|link| link.reason == Reason::Absolute));
        assert_eq!(left_out.len(), 3);
    }

    #[test]
    fn chain_of_links_cannot_leave_the_archive() {
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("secret"), "outside").unwrap();
        let out = outside.path().join("out");
        // Each link stays inside; followed in turn, `..` from the real folder `deep` climbs out.
        let tar = tar_of(
            &[("deep/x/keep", "in")],
            &[("hop", "deep/x"), ("esc", "hop/../../../secret")],
        );

        let left_out = extract_and_strip_archive(&tar[..], &out).unwrap();

        assert_eq!(
            files_in(&out),
            [
                ("deep/x/keep".into(), "in".into()),
                ("hop/keep".into(), "in".into())
            ]
        );
        assert_eq!(
            left_out,
            [LeftOut {
                path: "esc".into(),
                reason: Reason::Outside
            }]
        );
    }

    #[test]
    fn entry_inside_a_link_is_refused() {
        let out = TempDir::new().unwrap();
        let tar = tar_of(&[("a/b", "through the link")], &[("a", "elsewhere")]);

        let err = extract_and_strip_archive(&tar[..], out.path()).unwrap_err();

        assert!(matches!(err, MarsError::InvalidRequest { .. }));
    }

    #[test]
    fn copy_never_replaces_a_file_of_the_archive() {
        let out = TempDir::new().unwrap();
        // On a case-insensitive disk `claude.md` and `CLAUDE.md` are one file.
        let tar = tar_of(&[("CLAUDE.md", "rules")], &[("claude.md", "CLAUDE.md")]);

        extract_and_strip_archive(&tar[..], out.path()).unwrap();

        assert_eq!(
            fs::read_to_string(out.path().join("CLAUDE.md")).unwrap(),
            "rules"
        );
        assert_eq!(
            fs::read_to_string(out.path().join("claude.md")).unwrap(),
            "rules"
        );
    }
}
