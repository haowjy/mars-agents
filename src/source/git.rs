//! Git source adapter: the repository's tags and refs, and a commit's content directory.
//!
//! Delegates to `git_cli` for git CLI operations and `archive` for GitHub archive
//! download/extraction.

use mars_schema::resolve::Tag;

use crate::error::MarsError;
use crate::source::GlobalCache;
use crate::source::parse::extract_hostname;
use std::path::PathBuf;

use super::archive;
use super::git_cli;

pub fn is_github_host(url: &str) -> bool {
    extract_hostname(url)
        .map(|host| host.eq_ignore_ascii_case("github.com"))
        .unwrap_or(false)
}

fn should_use_github_archive(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.starts_with("git@") || trimmed.starts_with("ssh://") {
        return false;
    }

    trimmed.starts_with("https://") && is_github_host(trimmed)
}

pub fn ls_remote_ref(url: &str, reference: &str) -> Result<String, MarsError> {
    git_cli::ls_remote_ref(url, reference)
}

pub fn ls_remote_tags(url: &str) -> Result<Vec<Tag>, MarsError> {
    git_cli::ls_remote_tags(url).map_err(|error| with_alias_hint(url, error))
}

/// `host:path` with no user and a dotless host (`bitbucket:owner/repo`) is git's SSH form, but
/// reads like an alias Mars doesn't have; when SSH fails, say so.
fn with_alias_hint(url: &str, error: MarsError) -> MarsError {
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
    fetch_content_with(
        url,
        commit,
        tag,
        cache,
        archive::fetch_archive,
        git_cli::fetch_git_content,
    )
}

fn fetch_content_with(
    url: &str,
    commit: &str,
    tag: Option<&str>,
    cache: &GlobalCache,
    fetch_archive: impl FnOnce(&str, &str, &GlobalCache) -> Result<PathBuf, MarsError>,
    fetch_git: impl FnOnce(&str, Option<&str>, bool, &str, &GlobalCache) -> Result<PathBuf, MarsError>,
) -> Result<PathBuf, MarsError> {
    if should_use_github_archive(url) {
        match fetch_archive(url, commit, cache) {
            Ok(path) => return Ok(path),
            Err(MarsError::Http {
                status: 401 | 403 | 404,
                ..
            }) => {
                // Unauthenticated GitHub tarball GETs return 404 for private repos (and 401/403
                // when auth is required). Fall back to `git_cli`, which uses the user's git
                // credentials and confirms whether the commit truly doesn't exist before returning
                // `CommitUnreachable`.
            }
            Err(err) => return Err(err),
        }
    }
    fetch_git(url, tag, tag.is_none(), commit, cache)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use tempfile::TempDir;

    #[test]
    fn github_archive_auth_or_404_falls_back_to_git_cli() {
        let dir = TempDir::new().unwrap();
        let cache = GlobalCache {
            root: dir.path().to_path_buf(),
        };
        let expected = dir.path().join("exported");

        for status in [401_u16, 403, 404] {
            let git_called = Cell::new(false);
            let result = fetch_content_with(
                "https://github.com/owner/private-repo",
                "abcdef123456",
                Some("v1.0.0"),
                &cache,
                |url, _commit, _cache| {
                    Err(MarsError::Http {
                        url: url.to_string(),
                        status,
                        message: format!("HTTP {status}"),
                    })
                },
                |_url, tag, pinned, commit, _cache| {
                    git_called.set(true);
                    assert_eq!(tag, Some("v1.0.0"));
                    assert!(!pinned);
                    assert_eq!(commit, "abcdef123456");
                    Ok(expected.clone())
                },
            );
            assert!(
                git_called.get(),
                "status {status} should fall back to git_cli"
            );
            assert_eq!(result.unwrap(), expected);
        }
    }

    #[test]
    fn github_archive_500_does_not_fall_back_to_git_cli() {
        let dir = TempDir::new().unwrap();
        let cache = GlobalCache {
            root: dir.path().to_path_buf(),
        };
        let git_called = Cell::new(false);

        let err = fetch_content_with(
            "https://github.com/owner/repo",
            "abcdef123456",
            None,
            &cache,
            |url, _commit, _cache| {
                Err(MarsError::Http {
                    url: url.to_string(),
                    status: 500,
                    message: "server error".to_string(),
                })
            },
            |_url, _tag, _pinned, _commit, _cache| {
                git_called.set(true);
                Ok(PathBuf::new())
            },
        )
        .unwrap_err();

        assert!(!git_called.get());
        assert!(matches!(err, MarsError::Http { status: 500, .. }));
    }
}
