//! The tags and refs of a remote repository, from `git ls-remote`.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Child;
use std::sync::Mutex;

use mars_schema::resolve::{Need, Tag};

use super::git_cli::not_an_option;
use crate::error::MarsError;
use crate::platform::process::{BackgroundGroup, display_command, run_git, spawn_background_git};

/// Asks a remote for its tags and refs, using a lookup started early when there is one.
///
/// An early lookup is a guess that costs nothing when it is wrong: it never prompts, its failure
/// is never seen (the lookup runs again, prompts included), and only a caller that asks for the
/// same thing waits for it. [`Self::stop_early`], a drop and the end of this process kill the
/// rest.
#[derive(Default)]
pub(crate) struct LsRemote {
    early: Mutex<Option<Early>>,
}

struct Early {
    /// `None` once dropped, which kills `running`.
    group: Option<BackgroundGroup>,
    running: BTreeMap<Vec<String>, Child>,
}

impl Drop for Early {
    fn drop(&mut self) {
        self.group = None;
        for child in self.running.values_mut() {
            let _ = child.wait();
        }
    }
}

impl LsRemote {
    /// Start `lookups` in the background. One that cannot start is left to be asked for.
    pub(crate) fn start_early(&self, lookups: &[Need]) {
        let args: Vec<_> = lookups
            .iter()
            .filter_map(|need| match need {
                Need::Tags { url } => tags_args(url).ok(),
                Need::Ref { url, name } => ref_args(url, name).ok(),
                Need::Tree { .. } => None,
            })
            .collect();
        if args.is_empty() {
            return;
        }
        let Ok(mut group) = BackgroundGroup::new() else {
            return;
        };
        let running = args
            .into_iter()
            .filter_map(|args| {
                let child = spawn_background_git(&strs(&args), &mut group).ok()?;
                Some((args, child))
            })
            .collect();
        *self.lock() = Some(Early {
            group: Some(group),
            running,
        });
    }

    pub(crate) fn stop_early(&self) {
        *self.lock() = None;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Early>> {
        self.early.lock().expect("early lookups mutex poisoned")
    }

    fn run(&self, args: &[String], context: &str) -> Result<String, MarsError> {
        let early = self
            .lock()
            .as_mut()
            .and_then(|early| early.running.remove(args));
        if let Some(output) = early.and_then(|child| child.wait_with_output().ok())
            && output.status.success()
        {
            return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
        }
        run_git(&strs(args), Path::new("."), context)
    }

    /// The commit a ref names: a ref to an annotated tag is peeled, as the tag listing does, so a
    /// new pin records the commit and not the tag object.
    pub(crate) fn reference(&self, url: &str, reference: &str) -> Result<String, MarsError> {
        let output = self.run(&ref_args(url, reference)?, "resolve remote git reference")?;

        // Git lists every ref that ends in `reference`, some before the one it names:
        // `changeset-release/main` for `main`. An annotated tag's commit is on its own `<ref>^{}`
        // line.
        let lines: Vec<(&str, &str)> = output
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(sha, name)| (sha.trim(), name))
            .filter(|(sha, _)| !sha.is_empty())
            .collect();
        let named = ["", "refs/heads/", "refs/tags/"].iter().find_map(|prefix| {
            lines
                .iter()
                .find(|(_, name)| name.strip_prefix(prefix) == Some(reference))
        });
        if let Some((sha, name)) =
            named.or_else(|| lines.iter().find(|(_, name)| !name.ends_with("^{}")))
        {
            let peeled = lines
                .iter()
                .find(|(_, other)| other.strip_suffix("^{}") == Some(name));
            return Ok(peeled.map_or(*sha, |(commit, _)| *commit).to_string());
        }

        Err(MarsError::GitCli {
            command: display_command(&["ls-remote", "--", url, reference]),
            message: format!("reference `{reference}` not found"),
        })
    }

    /// Every tag of the repository and the commit it points at: an annotated tag's own line names
    /// the tag object, and its peeled `^{}` line the commit, which is the one that is recorded.
    pub(crate) fn tags(&self, url: &str) -> Result<Vec<Tag>, MarsError> {
        let output = self.run(&tags_args(url)?, "list remote git tags")?;
        let mut tags: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
        for line in output.lines() {
            let Some((sha, reference)) = line.split_once('\t') else {
                continue;
            };
            let Some(tag) = reference.strip_prefix("refs/tags/") else {
                continue;
            };
            let sha = sha.trim().to_string();
            match tag.strip_suffix("^{}") {
                Some(tag) => tags.entry(tag.to_string()).or_default().1 = Some(sha),
                None => tags.entry(tag.to_string()).or_default().0 = sha,
            }
        }
        Ok(tags
            .into_iter()
            .map(|(tag, (object, peeled))| Tag {
                tag,
                commit: peeled.unwrap_or(object),
            })
            .collect())
    }
}

fn tags_args(url: &str) -> Result<Vec<String>, MarsError> {
    not_an_option("URL", url)?;
    Ok(["ls-remote", "--tags", "--", url]
        .map(str::to_string)
        .into())
}

fn ref_args(url: &str, reference: &str) -> Result<Vec<String>, MarsError> {
    not_an_option("URL", url)?;
    not_an_option("ref", reference)?;
    let peeled = format!("{reference}^{{}}");
    Ok(["ls-remote", "--", url, reference, &peeled]
        .map(str::to_string)
        .into())
}

fn strs(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}
