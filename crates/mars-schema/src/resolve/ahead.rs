//! The lookups an upgrade is likely to make, found from the lock.
//!
//! The walk learns of a dependency only from the manifest of the package that declares it, so its
//! lookups take one round trip per level of the graph. The locked graph is nearly always the one
//! an upgrade ends at, and its files are usually at hand, so an answerer can start its lookups
//! before the walk asks for them.

use std::collections::{BTreeSet, VecDeque};

use indexmap::IndexMap;

use super::package::{Run, Scope};
use super::{Answer, Answers, Dependency, Mode, Need, Origin, PathSource, Request, Rooted, Spec};
use crate::version::{Constraint, settle};

/// The tags or ref an upgrade of the locked graph asks for each target, nearest the root first:
/// a guess, which the walk may never ask for. Empty for any other mode.
///
/// Reads the locked graph's manifests through `answers`; a package whose files have no answer
/// yet, or a marketplace plugin, ends its branch. URLs come from the manifests because a lock
/// row's has lost its scheme and user.
pub fn lookups_ahead(request: &Request, answers: &dyn Answers) -> Vec<Need> {
    let Mode::Upgrade { targets } = &request.mode else {
        return Vec::new();
    };
    let run = Run::new(request, answers, Scope::Graph);
    let mut sources: IndexMap<String, (String, Vec<(String, Constraint)>)> = IndexMap::new();
    let mut walked = BTreeSet::new();
    let mut open: VecDeque<Dependency> = request.root.iter().cloned().collect();
    while let Some(dep) = open.pop_front() {
        if let Spec::Git { url, .. } = &dep.spec {
            sources
                .entry(dep.name.clone())
                .or_insert_with(|| (url.clone(), Vec::new()))
                .1
                .push((dep.required_by.clone(), dep.constraint.clone()));
        }
        if !dep.items_only && dep.plugin.is_none() && walked.insert(dep.name.clone()) {
            open.extend(run.locked_requests(&dep));
        }
    }
    sources
        .into_iter()
        .filter(|(name, _)| targets.is_empty() || targets.contains(name))
        .flat_map(|(name, (url, constraints))| {
            let requests: Vec<_> = constraints
                .iter()
                .map(|(by, constraint)| (by.as_str(), constraint))
                .collect();
            match settle(&requests) {
                Ok(Some(reference)) => vec![Need::Ref {
                    name: reference.to_string(),
                    url,
                }],
                Ok(None) => {
                    // Locked with no version: the repository had no version tags.
                    let untagged = request
                        .locked
                        .get(&name)
                        .is_some_and(|row| row.version.is_none());
                    let head = untagged.then(|| Need::Ref {
                        url: url.clone(),
                        name: "HEAD".to_string(),
                    });
                    std::iter::once(Need::Tags { url }).chain(head).collect()
                }
                Err(_) => Vec::new(),
            }
        })
        .collect()
}

impl Run<'_> {
    /// What `dep` depends on at the commit the lock records, when its files are at hand.
    fn locked_requests(&self, dep: &Dependency) -> Vec<Dependency> {
        let subpath = dep.subpath.as_ref().map(|subpath| subpath.as_str());
        let (checkout, answer) = match &dep.spec {
            Spec::Git { url, .. } => {
                let Some(commit) = self
                    .req
                    .locked
                    .get(&dep.name)
                    .and_then(|row| row.commit.clone())
                else {
                    return Vec::new();
                };
                let answer = self.answers.tree(url, &commit, subpath);
                let url = url.clone();
                (Origin::Git { url, commit }, answer)
            }
            Spec::Path(path) => {
                match self.path_answer(dep, path, subpath, dep.declared_in.as_ref()) {
                    Answer::Found(PathSource { canonical, tree }) => {
                        (Origin::Path { dir: canonical }, Some(Answer::Found(tree)))
                    }
                    Answer::Missing | Answer::Failed(_) => return Vec::new(),
                }
            }
        };
        let Some(manifest) = answer
            .and_then(|answer| match answer {
                Answer::Found(tree) => tree.read("mars.toml"),
                Answer::Missing | Answer::Failed(_) => None,
            })
            .and_then(|bytes| String::from_utf8(bytes).ok())
        else {
            return Vec::new();
        };
        let rooted = Rooted {
            checkout,
            subpath: subpath.map(str::to_string),
        };
        self.requests(dep, &rooted, &crate::manifest::read(&manifest).dependencies)
    }
}
