pub(crate) mod archive;
pub mod git;
pub(crate) mod git_cli;
pub(crate) mod github;
pub(crate) mod links;
pub(crate) mod ls_remote;
pub(crate) mod package_tree;
pub mod parse;
pub mod path;

use std::path::PathBuf;

use crate::error::MarsError;
use crate::platform::cache::{archive_cache_component, global_cache_root};
use crate::types::{CommitHash, SourceName};

#[derive(Debug, Clone)]
pub struct GlobalCache {
    pub root: PathBuf,
}

impl GlobalCache {
    /// Locate the cache. Nothing is created here: the first fetch creates `git/` and `archives/`,
    /// so a run that fetches nothing works with a read-only cache root.
    pub fn new() -> Result<Self, MarsError> {
        let root = global_cache_root()?;

        Ok(Self { root })
    }

    /// One entry per `(url, commit)`: a GitHub tarball extracted, or any other git source exported
    /// from its clone, as `tree/` and the links left out of it (`archive::publish_archive_entry`).
    /// Entries are written whole and never changed; when what goes into one changes,
    /// `platform::cache::CONTENT_FORMAT` gives them all new names.
    pub fn archives_dir(&self) -> PathBuf {
        self.root.join("archives")
    }

    /// Where the files of `commit` of `url` are, once fetched: the entry's `tree/`.
    pub(crate) fn content_dir(&self, url: &str, commit: &str) -> Result<PathBuf, MarsError> {
        Ok(self
            .archives_dir()
            .join(archive_cache_component(url, commit)?)
            .join(archive::TREE_DIR))
    }

    pub fn git_dir(&self) -> PathBuf {
        self.root.join("git")
    }
}

/// A ref of a remote repository, by its full name (`HEAD`, `refs/heads/main`), and the commit it
/// points at: for an annotated tag, not the tag object.
#[derive(Debug, Clone)]
pub(crate) struct RemoteRef {
    pub name: String,
    pub commit: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedRef {
    pub source_name: SourceName,
    pub version: Option<semver::Version>,
    pub version_tag: Option<String>,
    pub commit: Option<CommitHash>,
    /// Where the files are: for a git source, its content directory in the cache, which holds
    /// exactly this commit (see `git_cli::fetch_git_content`).
    pub tree_path: PathBuf,
}
