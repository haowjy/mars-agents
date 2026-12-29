//! How `mars.lock` version 4 names a package at a local path: from the project's root, by what the
//! manifests declare. Nothing about this machine is in it, so two checkouts write the same text.
//!
//! A path inside another path package is relative to that package's folder, so its row is the way
//! there from the root: `pkgs/a` declaring `../common` gives `pkgs/a/../common`. The `..` stays as
//! written, because `pkgs/a` can be a link, and dropping both would name another folder. An
//! absolute path stays absolute. A package fetched with git can't declare a path package
//! (`mars_schema::resolve`), so no row can name a folder of the cache.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use mars_schema::dependency::{RawEntry, Source};
use mars_schema::resolve::{
    LockedDependency, Node, Origin, Resolved, SourceId as CoreId, locked_dependency,
};

use crate::config::Config;
use crate::error::MarsError;
use crate::lock::Versions;
use crate::resolve::slashed;
use crate::types::{SourceId, SourceName};

/// The rows of `mars.lock` for `resolved`, which `config` alone asked for.
pub(super) fn versions(config: &Config, resolved: &Resolved) -> Result<Versions, MarsError> {
    let places = places(config, resolved);
    (resolved.nodes.iter())
        .map(|(name, node)| {
            let mut row = row(node);
            if matches!(node.id, CoreId::Path { .. }) {
                let place = places.get(name.as_str()).ok_or_else(|| {
                    MarsError::Internal(format!("no manifest declares the path of `{name}`"))
                })?;
                row.path = Some(place.clone());
            }
            Ok((SourceName::from(name.as_str()), row))
        })
        .collect()
}

/// The row of `node`, with a path as this machine finds it.
pub(super) fn row(node: &Node) -> LockedDependency {
    locked_dependency(
        &node.id,
        node.resolved.tag.as_deref(),
        node.resolved.commit.as_deref(),
        node.plugin.as_ref(),
    )
}

/// `rows` with each path as this machine finds it, which is how the resolver names a package.
pub(super) fn located(rows: &Versions, root: &Path) -> Versions {
    let mut rows = rows.clone();
    for row in rows.values_mut() {
        if let Some(path) = &mut row.path
            && let Ok(SourceId::Path { canonical, .. }) =
                SourceId::path_with_subpath(root, Path::new(path.as_str()), None)
        {
            *path = canonical.to_string_lossy().into_owned();
        }
    }
    rows
}

/// Where each path package is, from the project's root. Two manifests can name one package, each in
/// its own way: the one nearest the root counts, in declaration order.
fn places<'a>(config: &'a Config, resolved: &'a Resolved) -> HashMap<&'a str, String> {
    let direct = config.dependencies.iter().chain(&config.local_dependencies);
    let mut open: VecDeque<(&str, String)> = direct
        .filter_map(|(name, RawEntry { path, .. })| {
            Some((name.as_str(), place("", &path.as_ref()?.to_string_lossy())))
        })
        .collect();
    let mut places = HashMap::new();
    while let Some((name, at)) = open.pop_front() {
        if places.contains_key(name) {
            continue;
        }
        if let Some(node) = resolved.nodes.get(name)
            && matches!(node.rooted.checkout, Origin::Path { .. })
            && let Some(manifest) = &node.prepared.manifest
        {
            let folder = match &node.rooted.subpath {
                Some(subpath) => place(&at, subpath),
                None => at.clone(),
            };
            for (name, entry) in &manifest.reading.dependencies.dependencies {
                if let Source::Path { path } = &entry.source {
                    open.push_back((name, place(&folder, &path.to_string_lossy())));
                }
            }
        }
        places.insert(name, at);
    }
    places
}

/// `path` as declared in the folder `base`.
pub(super) fn place(base: &str, path: &str) -> String {
    let path = slashed(path);
    if Path::new(&path).is_absolute() {
        return path;
    }
    let steps = path.split('/').filter(|step| !matches!(*step, "" | "."));
    let base = Some(base).filter(|base| !base.is_empty() && *base != ".");
    let joined = base.into_iter().chain(steps).collect::<Vec<_>>().join("/");
    if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}
