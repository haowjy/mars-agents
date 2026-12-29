//! The tags and refs of a remote repository, from GitHub itself or from `git ls-remote`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use mars_schema::resolve::{Need, Tag};

use super::git_cli::not_an_option;
use super::{RemoteRef, github};
use crate::error::{MarsError, SilentRemote};
use crate::platform::process::{BackgroundGroup, display_command};
use crate::platform::remote_git::{Login, run_background_remote_git};

/// Asks a remote for its tags and refs, each at most once.
///
/// An early lookup is a guess that costs nothing when it is wrong: it never prompts, its failure
/// is never seen (the lookup runs again, prompts included), and only a caller that asks for the
/// same thing waits for it. [`Self::stop_early`], a drop and the end of this process stop the
/// rest.
#[derive(Default)]
pub(crate) struct LsRemote {
    listings: Arc<Listings>,
    early: Mutex<Arc<EarlyGit>>,
}

impl Drop for LsRemote {
    fn drop(&mut self) {
        self.stop_early();
    }
}

impl LsRemote {
    /// Start `lookups` in the background. One that cannot start is left to be asked for.
    pub(crate) fn start_early(&self, lookups: &[Need]) {
        if lookups.is_empty() {
            return;
        }
        self.stop_early();
        let git = Arc::new(EarlyGit::default());
        *lock(&self.early) = Arc::clone(&git);
        for need in lookups {
            let (url, reference) = match need.clone() {
                Need::Tags { url } => (url, None),
                Need::Ref { url, name } => (url, Some(name)),
                Need::Tree { .. } => continue,
            };
            let (listings, git) = (Arc::clone(&self.listings), Arc::clone(&git));
            // Never joined: nobody may wait for a guess, and the thread ends with the process.
            let _ = std::thread::Builder::new()
                .name("mars-early-lookup".to_string())
                .spawn(move || {
                    listings.list(&url, reference.as_deref(), |args| git.run(args, &url))
                });
        }
    }

    pub(crate) fn stop_early(&self) {
        lock(&self.early).stop();
    }

    /// Ask a remote that stayed silent again when it is next needed: a lookup Mars could do without
    /// waits less long than one it needs.
    pub(crate) fn forget_silent(&self) {
        self.listings.git.retain(|answer| answer.is_ok());
    }

    /// The commit a ref names: a ref to an annotated tag is peeled, as the tag listing does, so a
    /// new pin records the commit and not the tag object.
    pub(crate) fn reference(
        &self,
        url: &str,
        reference: &str,
        login: Login,
    ) -> Result<String, MarsError> {
        let refs = self.listings.list(url, Some(reference), |args| {
            login.run(args, Path::new("."), url, "resolve remote git reference")
        })?;
        named(&refs, reference)
            .or(refs.first())
            .map(|found| found.commit.clone())
            .ok_or_else(|| MarsError::GitCli {
                command: display_command(&["ls-remote", "--", url, reference]),
                message: format!("reference `{reference}` not found"),
            })
    }

    /// Every tag of the repository and the commit it points at.
    pub(crate) fn tags(&self, url: &str, login: Login) -> Result<Vec<Tag>, MarsError> {
        let refs = self.listings.list(url, None, |args| {
            login.run(args, Path::new("."), url, "list remote git tags")
        })?;
        Ok(refs
            .into_iter()
            .filter_map(|found| {
                Some(Tag {
                    tag: found.name.strip_prefix("refs/tags/")?.to_string(),
                    commit: found.commit,
                })
            })
            .collect())
    }
}

/// What remotes have answered so far.
#[derive(Default)]
struct Listings {
    /// `HEAD`, branches and tags by URL; `None` where only `git` can answer. Kept as a `Result`
    /// so a failing direct request is shared instead of waiting through its timeout twice.
    github: AskOnce<Result<Option<Vec<RemoteRef>>, github::HttpError>>,
    /// By command. A silent remote is an answer, for the same reason.
    git: AskOnce<Result<Vec<RemoteRef>, SilentRemote>>,
}

impl Listings {
    /// The refs `reference` may mean, or every tag without one, in the order git lists them. `git`
    /// runs a `git` command and returns its output.
    fn list(
        &self,
        url: &str,
        reference: Option<&str>,
        git: impl FnOnce(&[&str]) -> Result<String, MarsError>,
    ) -> Result<Vec<RemoteRef>, MarsError> {
        not_an_option("URL", url)?;
        let peeled = reference.map(|reference| format!("{reference}^{{}}"));
        let args = match (reference, &peeled) {
            (Some(reference), Some(peeled)) => {
                not_an_option("ref", reference)?;
                vec!["ls-remote", "--", url, reference, peeled]
            }
            _ => vec!["ls-remote", "--tags", "--", url],
        };

        if let Some(repo) = github::repo(url) {
            let answer = self.github.get(url, || Ok(repo.refs()))?;
            match answer.as_ref() {
                Err(err) => return Err(err.clone().into()),
                Ok(Some(refs)) => {
                    let Some(reference) = reference else {
                        let tags = refs.iter().filter(|r| r.name.starts_with("refs/tags/"));
                        return Ok(tags.cloned().collect());
                    };
                    // Not here, it may still be a ref GitHub was not asked for, or a pattern.
                    if let Some(found) = named(refs, reference) {
                        return Ok(vec![found.clone()]);
                    }
                }
                Ok(None) => {}
            }
        }

        let answer = self.git.get(&display_command(&args), || match git(&args) {
            Ok(output) => Ok(Ok(parse_output(&output))),
            Err(MarsError::RemoteSilent(silent)) => Ok(Err(silent)),
            Err(error) => Err(error),
        })?;
        Ok(answer.as_ref().clone()?)
    }
}

/// The ref `reference` names: itself, a branch or a tag. Git also lists every ref that only ends in
/// it, some of them first: `changeset-release/main` for `main`.
fn named<'a>(refs: &'a [RemoteRef], reference: &str) -> Option<&'a RemoteRef> {
    ["", "refs/heads/", "refs/tags/"].iter().find_map(|prefix| {
        refs.iter()
            .find(|found| found.name.strip_prefix(prefix) == Some(reference))
    })
}

/// `<object>\t<name>` lines. An annotated tag's own line names the tag object, and the
/// `<name>^{}` line after it the commit, which is the one that is recorded.
fn parse_output(output: &str) -> Vec<RemoteRef> {
    let mut refs: Vec<RemoteRef> = Vec::new();
    for (object, name) in output.lines().filter_map(|line| line.split_once('\t')) {
        let commit = object.trim().to_string();
        match name.strip_suffix("^{}") {
            Some(name) => {
                if let Some(tag) = refs.last_mut().filter(|tag| tag.name == name) {
                    tag.commit = commit;
                }
            }
            None => refs.push(RemoteRef {
                name: name.to_string(),
                commit,
            }),
        }
    }
    refs
}

/// Answers by key. Callers with the same key take turns, so the second reads the first one's
/// answer instead of asking again; a failure is not kept, so the second then asks for itself.
struct AskOnce<T>(Mutex<BTreeMap<String, Slot<T>>>);

type Slot<T> = Arc<Mutex<Option<Arc<T>>>>;

impl<T> Default for AskOnce<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T> AskOnce<T> {
    /// Drop the answers `keep` refuses. One still being asked for stays.
    fn retain(&self, keep: impl Fn(&T) -> bool) {
        lock(&self.0).retain(|_, slot| {
            slot.try_lock()
                .map_or(true, |answer| answer.as_deref().is_none_or(&keep))
        });
    }

    fn get(
        &self,
        key: &str,
        ask: impl FnOnce() -> Result<T, MarsError>,
    ) -> Result<Arc<T>, MarsError> {
        let slot = Arc::clone(lock(&self.0).entry(key.to_string()).or_default());
        let mut answer = lock(&slot);
        if let Some(answer) = &*answer {
            return Ok(Arc::clone(answer));
        }
        Ok(Arc::clone(answer.insert(Arc::new(ask()?))))
    }
}

/// Runs `git` for early lookups, in a group that starts with the first one.
#[derive(Default)]
struct EarlyGit(Mutex<EarlyGroup>);

#[derive(Default)]
enum EarlyGroup {
    #[default]
    Unstarted,
    Running(BackgroundGroup),
    Stopped,
}

impl EarlyGit {
    fn run(&self, args: &[&str], url: &str) -> Result<String, MarsError> {
        run_background_remote_git(args, Path::new("."), url, "early lookup", |command| {
            let mut group = lock(&self.0);
            if matches!(*group, EarlyGroup::Unstarted) {
                *group = EarlyGroup::Running(BackgroundGroup::new()?);
            }
            match &mut *group {
                EarlyGroup::Running(group) => group.spawn(command),
                _ => Err(std::io::Error::other("early lookups stopped")),
            }
        })
    }

    /// Kill what runs and start nothing more.
    fn stop(&self) {
        *lock(&self.0) = EarlyGroup::Stopped;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("remote lookups mutex poisoned")
}
