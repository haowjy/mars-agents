//! The lookups an upgrade will make further down the graph, found from the lock.
//!
//! The core learns of a dependency only from the manifest of the package that declares it, so its
//! lookups take one round trip per level of the graph. The locked graph is nearly always the one
//! an upgrade ends at, and its manifests are in the cache, so its sources are asked in the first
//! round. An answer nobody asks for is never read, its error included.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mars_schema::names::SourceSubpath;
use mars_schema::resolve::{Mode, Need, Request, Spec};
use mars_schema::tree::TreeSource;
use mars_schema::version::Constraint;

use super::SourceProvider;
use super::answers::apply_subpath;
use crate::package_prepare::DiskTreeSource;
use crate::types::SourceUrl;

/// The lookups for each upgrade target in the locked graph. A sync that replays its lock makes no
/// request, so it has none.
///
/// The walk goes through the cached manifests, not the lock's rows, because a row's URL has lost
/// its scheme and user: asking an SSH repository over HTTPS could stop at a password prompt. A
/// package whose files are not cached, or a marketplace plugin, ends its branch; the core asks for
/// what is below it in a later round.
pub(super) fn lookups(request: &Request, provider: &dyn SourceProvider) -> Vec<Need> {
    let Mode::Upgrade { targets } = &request.mode else {
        return Vec::new();
    };
    let mut needs = Vec::new();
    let mut walked = BTreeSet::new();
    let mut open: Vec<Edge> = request
        .root
        .iter()
        .filter(|dep| !dep.items_only)
        .map(|dep| Edge {
            name: dep.name.clone(),
            spec: dep.spec.clone(),
            constraint: dep.constraint.clone(),
            subpath: dep.subpath.clone(),
            plugin: dep.plugin.is_some(),
        })
        .collect();
    while let Some(edge) = open.pop() {
        let row = request.locked.get(&edge.name);
        if let Spec::Git { url, .. } = &edge.spec
            && (targets.is_empty() || targets.contains(&edge.name))
        {
            let reference = |name: &str| Need::Ref {
                url: url.clone(),
                name: name.to_string(),
            };
            match &edge.constraint {
                Constraint::RefPin(name) => needs.push(reference(name)),
                Constraint::Semver(_) | Constraint::Latest => {
                    needs.push(Need::Tags { url: url.clone() });
                    // Locked with no version: the repository had no version tags.
                    if row.is_some_and(|row| row.version.is_none()) {
                        needs.push(reference("HEAD"));
                    }
                }
            }
        }
        if edge.plugin || !walked.insert(edge.name.clone()) {
            continue;
        }
        let dir = match &edge.spec {
            Spec::Git { url, .. } => row
                .and_then(|row| row.commit.as_deref())
                .and_then(|commit| provider.cached_content(&SourceUrl::from(url.as_str()), commit)),
            Spec::Path(path) => provider.fetch_path(Path::new(path), &edge.name).ok(),
        };
        if let Some(dir) = dir {
            open.extend(declared(request, dir, edge.subpath.as_ref()));
        }
    }
    needs
}

struct Edge {
    name: String,
    spec: Spec,
    constraint: Constraint,
    subpath: Option<SourceSubpath>,
    plugin: bool,
}

/// What the package at `dir` depends on. One it declares by path is left to the core, which knows
/// whose disk the path is on.
fn declared(request: &Request, dir: PathBuf, subpath: Option<&SourceSubpath>) -> Vec<Edge> {
    let Some(manifest) = apply_subpath("", &dir, subpath)
        .and_then(|root| DiskTreeSource::new_clean_export(&root, ""))
        .ok()
        .and_then(|tree| tree.read("mars.toml"))
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Vec::new();
    };
    mars_schema::manifest::read(&manifest)
        .dependencies
        .dependencies
        .into_iter()
        .filter_map(|(name, entry)| {
            let spec = match (request.overrides.get(&name), Spec::of(&entry)) {
                (Some(path), _) => Spec::Path(path.clone()),
                (None, Spec::Path(_)) => return None,
                (None, git) => git,
            };
            Some(Edge {
                name,
                constraint: spec.constraint(),
                spec,
                subpath: entry.subpath,
                plugin: entry.plugin.is_some(),
            })
        })
        .collect()
}
