//! What the resolver's answerer asks of git and the disk, and the real implementation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use mars_schema::resolve::{Need, Tag};

use crate::error::MarsError;
use crate::platform::remote_git::Login;
use crate::source::ls_remote::LsRemote;
use crate::source::{self, GlobalCache};
use crate::types::SourceUrl;

pub trait SourceProvider: Sync {
    /// Start `lookups` before anyone asks for them. `list_tags` and `resolve_ref` use the ones
    /// they are asked for; the rest cost nothing, fail unseen and end at `stop_early`.
    fn start_early(&self, _lookups: &[Need]) {}

    fn stop_early(&self) {}

    /// Whether the lookups from here on may ask the user for a password.
    fn ask_for_passwords(&self, _ask: bool) {}

    /// Make a lookup that failed again when it is next asked for.
    fn forget_failures(&self) {}

    /// Every tag of the repository, with the commit it points at (peeled for an annotated tag).
    fn list_tags(&self, url: &SourceUrl) -> Result<Vec<Tag>, MarsError>;

    /// The commit a branch, `HEAD` or commit-as-ref names.
    fn resolve_ref(&self, url: &SourceUrl, reference: &str) -> Result<String, MarsError>;

    /// The content directory of `commit` if it is on disk already, without a request.
    fn cached_content(&self, url: &SourceUrl, commit: &str) -> Option<PathBuf>;

    /// The content directory of `commit`. `tag` is the tag it was listed under, if it was.
    /// `CommitUnreachable` is a commit the repository does not have; any other error says
    /// nothing about the commit.
    fn fetch_content(
        &self,
        url: &SourceUrl,
        commit: &str,
        tag: Option<&str>,
    ) -> Result<PathBuf, MarsError>;

    /// The canonical directory a path dependency names.
    fn fetch_path(&self, path: &Path, source_name: &str) -> Result<PathBuf, MarsError>;
}

pub(crate) struct RealSourceProvider<'a> {
    pub cache: &'a GlobalCache,
    pub project_root: &'a Path,
    remote: LsRemote,
    asks: AtomicBool,
}

impl<'a> RealSourceProvider<'a> {
    pub(crate) fn new(cache: &'a GlobalCache, project_root: &'a Path) -> Self {
        Self {
            cache,
            project_root,
            remote: LsRemote::default(),
            asks: AtomicBool::new(true),
        }
    }

    fn login(&self) -> Login {
        if self.asks.load(Ordering::Relaxed) {
            Login::Ask
        } else {
            Login::Never
        }
    }
}

impl SourceProvider for RealSourceProvider<'_> {
    fn start_early(&self, lookups: &[Need]) {
        self.remote.start_early(lookups);
    }

    fn stop_early(&self) {
        self.remote.stop_early();
    }

    fn ask_for_passwords(&self, ask: bool) {
        self.asks.store(ask, Ordering::Relaxed);
    }

    fn forget_failures(&self) {
        self.remote.forget_silent();
    }

    fn list_tags(&self, url: &SourceUrl) -> Result<Vec<Tag>, MarsError> {
        self.remote
            .tags(url.as_ref(), self.login())
            .map_err(|error| source::git::with_alias_hint(url.as_ref(), error))
    }

    fn resolve_ref(&self, url: &SourceUrl, reference: &str) -> Result<String, MarsError> {
        self.remote.reference(url.as_ref(), reference, self.login())
    }

    fn cached_content(&self, url: &SourceUrl, commit: &str) -> Option<PathBuf> {
        let dir = self.cache.content_dir(url.as_ref(), commit).ok()?;
        dir.exists().then_some(dir)
    }

    fn fetch_content(
        &self,
        url: &SourceUrl,
        commit: &str,
        tag: Option<&str>,
    ) -> Result<PathBuf, MarsError> {
        source::git::fetch_content(url.as_ref(), commit, tag, self.login(), self.cache)
    }

    fn fetch_path(&self, path: &Path, source_name: &str) -> Result<PathBuf, MarsError> {
        source::path::fetch_path(path, self.project_root, source_name)
    }
}
