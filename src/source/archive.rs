//! Archive extraction, and publishing a content directory into the cache.

use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use crate::error::MarsError;
use crate::platform::fs::{
    installed_mode_from, publish_cache_dir_if_absent, safe_remove, set_mode,
};
use tar::Archive;

pub(crate) fn publish_archive_entry<F>(cache_path: &Path, populate: F) -> Result<PathBuf, MarsError>
where
    F: FnOnce(&Path) -> Result<(), MarsError>,
{
    if cache_path.exists() {
        return Ok(cache_path.to_path_buf());
    }

    let archives_dir = cache_path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(archives_dir)
        .map_err(|error| MarsError::io("create directory", archives_dir, error))?;

    let temp_dir = tempfile::Builder::new()
        .prefix(".tmp-")
        .tempdir_in(archives_dir)
        .map_err(|error| MarsError::io("write", cache_path, crate::fs::without_temp_name(error)))?;

    populate(temp_dir.path()).map_err(|error| error.relocated(temp_dir.path(), cache_path))?;

    let temp_path = temp_dir.keep();
    if let Err(err) = publish_cache_dir_if_absent(&temp_path, cache_path) {
        let _ = safe_remove(&temp_path);
        return Err(err);
    }

    Ok(cache_path.to_path_buf())
}

/// A GitHub download drops a package's symlinks and a git source keeps them: see
/// <https://github.com/haowjy/mars-agents/issues/691>.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Symlinks {
    Drop,
    Keep,
}

/// Unpack a tar that `git archive` made, here or at GitHub, without its top directory. A kept link
/// is written as it is: whoever reads the package refuses one that leaves it.
pub(crate) fn extract_and_strip_archive(
    tar: impl Read,
    dest: &Path,
    symlinks: Symlinks,
) -> Result<(), MarsError> {
    let mut archive = Archive::new(tar);
    // Made last, so no file is written through one.
    let mut links = Vec::new();

    for entry in archive.entries()? {
        let mut entry = entry?;
        let entry_type = entry.header().entry_type();

        let entry_path = entry.path()?;
        if entry_path.is_absolute() {
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "archive entry contains absolute path: {}",
                    entry_path.display()
                ),
            });
        }

        let mut components = entry_path.components();
        components.next();

        let mut relative_path = PathBuf::new();
        for component in components {
            match component {
                Component::Normal(seg) => relative_path.push(seg),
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
                        message: format!(
                            "archive entry has invalid path: {}",
                            entry_path.display()
                        ),
                    });
                }
            }
        }

        if relative_path.as_os_str().is_empty() {
            continue;
        }

        let target_path = dest.join(&relative_path);

        if entry_type.is_dir() {
            fs::create_dir_all(&target_path)
                .map_err(|error| MarsError::io("create directory", &target_path, error))?;
            continue;
        }

        let kept_link = entry_type.is_symlink() && symlinks == Symlinks::Keep && cfg!(unix);
        if !entry_type.is_file() && !kept_link {
            continue;
        }

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| MarsError::io("create directory", parent, error))?;
        }

        if kept_link {
            if let Some(points_at) = entry.link_name()? {
                links.push((points_at.into_owned(), target_path));
            }
            continue;
        }

        fs::File::create(&target_path)
            .and_then(|mut output| io::copy(&mut entry, &mut output))
            .map_err(|error| MarsError::io("unpack", &target_path, error))?;
        set_mode(&target_path, installed_mode_from(entry.header().mode()?))?;
    }

    // Windows needs a privilege to make links, so there they are left out.
    #[cfg(unix)]
    for (points_at, link) in links {
        std::os::unix::fs::symlink(points_at, &link)
            .map_err(|error| MarsError::io("create symlink", &link, error))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::read::GzDecoder;
    use flate2::write::GzEncoder;
    use std::io::Cursor;
    use std::io::Write;
    use tar::Builder;
    use tempfile::TempDir;

    fn build_tar_gz_with_symlink() -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = Builder::new(encoder);

        let file_contents = b"safe\n";
        let mut file_header = tar::Header::new_gnu();
        file_header.set_mode(0o644);
        file_header.set_size(file_contents.len() as u64);
        file_header.set_cksum();
        builder
            .append_data(
                &mut file_header,
                "repo-abc/agents/coder.md",
                Cursor::new(file_contents),
            )
            .unwrap();

        let mut symlink_header = tar::Header::new_gnu();
        symlink_header.set_entry_type(tar::EntryType::Symlink);
        symlink_header.set_mode(0o777);
        symlink_header.set_size(0);
        symlink_header.set_cksum();
        builder
            .append_link(&mut symlink_header, "repo-abc/agents/link.md", "coder.md")
            .unwrap();

        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap()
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

        let err =
            extract_and_strip_archive(GzDecoder::new(&tarball[..]), out.path(), Symlinks::Drop)
                .unwrap_err();
        assert!(matches!(err, MarsError::InvalidRequest { .. }));
        assert!(!out.path().join("escape.txt").exists());
    }

    #[test]
    fn extract_and_strip_archive_skips_symlinks() {
        let tarball = build_tar_gz_with_symlink();
        let out = TempDir::new().unwrap();

        extract_and_strip_archive(GzDecoder::new(&tarball[..]), out.path(), Symlinks::Drop)
            .unwrap();

        assert!(out.path().join("agents/coder.md").exists());
        assert!(!out.path().join("agents/link.md").exists());
    }
}
