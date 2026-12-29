//! Git CLI operations — clone, fetch, checkout.

use std::path::{Path, PathBuf};

use crate::error::MarsError;
use crate::platform::cache::git_cache_component;
use crate::platform::process::{git_has_commit, run_git};
use crate::platform::remote_git::Login;
use crate::source::GlobalCache;

fn entry_lock_path(entry_path: &Path) -> PathBuf {
    let mut name = entry_path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    entry_path.with_file_name(name)
}

/// Dependency data (a URL, a tag or branch, a locked commit) reaches git as an argument, and one
/// starting with `-` would be an option: `--upload-pack=<cmd>` runs `<cmd>`. Every function here and
/// in `ls_remote` refuses such a value before spawning git, and puts `--` before the repository where git has one.
pub(super) fn not_an_option(what: &str, value: &str) -> Result<(), MarsError> {
    if value.starts_with('-') {
        return Err(MarsError::Source {
            source_name: value.to_string(),
            message: format!("{what} `{value}` starts with `-`, which git would read as an option"),
        });
    }
    Ok(())
}

/// Bring `commit` of `url` into the cache and return its content directory, `archives/<url>@<commit>/tree`:
/// the commit's files and nothing else, shared by every dependency on that commit and never
/// rewritten once published.
///
/// The clone under `git/` is one per URL and only holds objects; no one reads its working tree,
/// because the next fetch of another commit would change it under a reader. `tag` and `pinned`
/// shape the git commands: a tag is cloned or fetched by name, and a pinned commit (a lock replay,
/// or a ref with no tag) is also fetched by hash. `commit` is the hash the lock records.
pub(crate) fn fetch_git_content(
    url: &str,
    tag: Option<&str>,
    pinned: bool,
    commit: &str,
    login: Login,
    cache: &GlobalCache,
) -> Result<PathBuf, MarsError> {
    not_an_option("URL", url)?;
    tag.map(|tag| not_an_option("tag", tag)).transpose()?;
    not_an_option("commit", commit)?;
    let content_path = cache.content_dir(url, commit)?;
    if content_path.exists() {
        return Ok(content_path);
    }
    let sha = pinned.then_some(commit);
    let cache_name = git_cache_component(url)?;
    let cache_path = cache.git_dir().join(cache_name);
    std::fs::create_dir_all(cache.git_dir())?;

    // Serialize fetches per repo cache entry by appending `.lock` to the full entry name (never
    // `with_extension`, which would truncate `github.com_owner_repo_<hash>` to `github.lock`).
    // Held through fetch + export, released when _lock drops at function return.
    let lock_path = entry_lock_path(&cache_path);
    let _lock = crate::fs::FileLock::acquire(&lock_path)?;
    if content_path.exists() {
        return Ok(content_path);
    }

    let cache_path_display = cache_path.to_string_lossy().to_string();
    let was_cached = cache_path.exists();

    if !was_cached {
        // No checkout: the files come from `export_commit`.
        let mut args = vec!["clone", "--no-checkout"];
        if sha.is_none() {
            args.push("--depth");
            args.push("1");
        }
        if let Some(tag_name) = tag {
            // `--branch <tag>` implies `--single-branch`, which pins the refspec to that one tag:
            // once upstream deletes it, every later `fetch --prune-tags` fails.
            args.push("--no-single-branch");
            args.push("--branch");
            args.push(tag_name);
        }
        args.push("--");
        args.push(url);
        args.push(&cache_path_display);

        login
            .run(&args, &cache.git_dir(), url, "clone git source into cache")
            .inspect_err(|_| {
                // Git removes a clone it failed to finish, unless it was killed.
                let _ = std::fs::remove_dir_all(&cache_path);
            })?;
    } else if !git_has_commit(&cache_path, commit)? {
        // `--force`: the cache is a mirror of what the remote says now, so a tag the remote moved
        // is taken, not rejected. A lock that wants the old commit is kept by the resolver.
        login.run(
            &[
                "fetch",
                "--depth",
                "1",
                "--force",
                "--tags",
                "--prune-tags",
                "origin",
            ],
            &cache_path,
            url,
            "fetch cached git source",
        )?;
    }

    // Cold and warm caches reach a pinned commit the same way: a commit no advertised ref reaches
    // is still asked of the remote by hash before it is called missing.
    if let Some(sha) = sha
        && !git_has_commit(&cache_path, sha)?
    {
        fetch_commit(&cache_path, url, sha, login)?;
    }

    // A pinned commit that survived the fetches above and is still not in the clone is gone from
    // the repository. Whatever else fails exporting a commit that is there (a smudge filter, a
    // full disk) says nothing about the commit and keeps its own error.
    if pinned && !git_has_commit(&cache_path, commit)? {
        return Err(MarsError::CommitUnreachable {
            commit: commit.to_string(),
            url: url.to_string(),
        });
    }
    export_commit(&cache_path, commit, &content_path)?;
    Ok(content_path)
}

/// Fetch `sha` by hash; a server that won't serve a bare hash gets a full fetch instead. An error
/// from every attempt is returned as it is: it says the remote could not be asked, not that the
/// commit is gone.
fn fetch_commit(cache_path: &Path, url: &str, sha: &str, login: Login) -> Result<(), MarsError> {
    let fetch = |args: &[&str], context| login.run(args, cache_path, url, context);
    fetch(
        &["fetch", "--depth", "1", "--", "origin", sha],
        "fetch cached git commit",
    )
    .or_else(|error| match error {
        // The next attempt would wait for it again.
        MarsError::RemoteSilent(_) => Err(error),
        _ => fetch(
            &["fetch", "--unshallow", "origin"],
            "unshallow cached git source for locked commit",
        ),
    })
    .or_else(|error| match error {
        MarsError::RemoteSilent(_) => Err(error),
        _ => fetch(
            &["fetch", "origin"],
            "fetch cached git source for locked commit",
        ),
    })
    .map(|_| ())
}

/// Write the files of `commit` into `content_path`, whole or not at all, via a unique staging
/// `TempDir` published atomically if absent. `git archive` is what GitHub makes its downloads with,
/// so both leave out what the commit's `.gitattributes` marks `export-ignore`. It reads nothing
/// from the clone's working tree, and the user's `core.autocrlf` doesn't change the files.
fn export_commit(clone: &Path, commit: &str, content_path: &Path) -> Result<(), MarsError> {
    super::archive::publish_archive_entry(content_path, |staging| {
        let dir = crate::fs::temp_dir()?;
        let tar = dir.path().join("commit.tar");
        let output = format!("--output={}", tar.display());
        run_git(
            &[
                "-c",
                "core.autocrlf=false",
                "archive",
                "--format=tar",
                "--prefix=commit/",
                &output,
                commit,
            ],
            clone,
            "export cached git commit",
        )?;
        let file = std::fs::File::open(&tar).map_err(|error| MarsError::io("open", &tar, error))?;
        super::archive::extract_and_strip_archive(std::io::BufReader::new(file), staging)
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_cache_lock_paths_do_not_collide_for_github_repos() {
        let git_dir = Path::new("/tmp/mars-cache/git");
        let name_a = git_cache_component("https://github.com/owner/repo-a").unwrap();
        let name_b = git_cache_component("https://github.com/owner/repo-b").unwrap();

        let lock_a = entry_lock_path(&git_dir.join(&name_a));
        let lock_b = entry_lock_path(&git_dir.join(&name_b));

        assert_ne!(lock_a, lock_b);
        assert_eq!(
            lock_a.file_name().unwrap(),
            format!("{name_a}.lock").as_str()
        );
        assert_eq!(
            lock_b.file_name().unwrap(),
            format!("{name_b}.lock").as_str()
        );
        assert_ne!(lock_a.file_name().unwrap(), "github.lock");
    }
}
