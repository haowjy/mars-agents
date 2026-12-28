//! Git source adapter: a commit's content directory.
//!
//! A public GitHub commit is downloaded as an archive (`github`); `git_cli` fetches the rest.

use crate::error::MarsError;
use crate::source::GlobalCache;
use crate::source::parse::extract_hostname;
use flate2::read::GzDecoder;
use std::path::PathBuf;

use super::archive;
use super::git_cli;
use super::github;

/// `host:path` with no user and a dotless host (`bitbucket:owner/repo`) is git's SSH form, but
/// reads like an alias Mars doesn't have; when SSH fails, say so.
pub(crate) fn with_alias_hint(url: &str, error: MarsError) -> MarsError {
    let MarsError::GitCli { command, message } = error else {
        return error;
    };
    let dotless_host = !url.contains('@')
        && mars_schema::git_url::is_ssh_shorthand(url)
        && extract_hostname(url).is_some_and(|host| !host.contains('.'));
    let message = if dotless_host {
        format!(
            "{message}\nhint: `{url}` is read as SSH to host `{}`; for a GitHub or GitLab repository use `github:owner/repo`, `gitlab:owner/repo` or `owner/repo`",
            extract_hostname(url).unwrap_or_default()
        )
    } else {
        message
    };
    MarsError::GitCli { command, message }
}

/// The content directory of `commit` (see `git_cli::fetch_git_content`). `tag` is the tag the
/// commit was listed under, which git fetches by name; any other commit is fetched by hash. A
/// commit the repository does not have is `CommitUnreachable`; every other error says
/// nothing about the commit.
pub fn fetch_content(
    url: &str,
    commit: &str,
    tag: Option<&str>,
    cache: &GlobalCache,
) -> Result<PathBuf, MarsError> {
    let content_path = cache.content_dir(url, commit)?;
    if content_path.exists() {
        return Ok(content_path);
    }
    if let Some(repo) = github::repo(url)
        && let Some(bytes) = repo.archive(commit)?
    {
        return archive::publish_archive_entry(&content_path, |staging| {
            archive::extract_and_strip_archive(
                GzDecoder::new(&bytes[..]),
                staging,
                archive::Symlinks::Drop,
            )
        });
    }
    git_cli::fetch_git_content(url, tag, tag.is_none(), commit, cache)
}
