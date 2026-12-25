//! `.mars-provenance.json`: which package, repository and commit each shipped item came from.
//!
//! It sits inside each tree, not beside them like the sentinel, because a harness installs only
//! its own tree.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use crate::error::MarsError;
use crate::resolve::ResolvedNode;
use crate::types::SourceName;
use mars_schema::claude::manifest::repository_url;
use mars_schema::git_url::web_url;

use super::resolved_dependency;
use super::tree::{TreeInput, write_pretty_json};

pub(super) const PROVENANCE_FILE: &str = ".mars-provenance.json";
const SCHEMA_VERSION: u32 = 1;

#[derive(Serialize)]
struct Provenance<'a> {
    schema_version: u32,
    /// The package the plugin was built from, a key of `packages`.
    package: &'a str,
    packages: BTreeMap<&'a str, Package>,
    items: BTreeMap<String, &'a str>,
}

#[derive(Serialize)]
struct Package {
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
}

/// `items` maps each shipped `<kind folder>/<name>` to the source that provided it.
pub(super) fn write(
    root: &Path,
    input: &TreeInput<'_>,
    items: BTreeMap<String, &str>,
) -> Result<(), MarsError> {
    let root_package = input.root_source.as_str();
    let mut packages = BTreeMap::from([(
        root_package,
        Package {
            version: Some(input.metadata.version.clone()).filter(|version| !version.is_empty()),
            repository: input.metadata.repository.as_deref().and_then(declared_url),
            // A build runs before its release commit exists.
            commit: None,
        },
    )]);
    for &source in items.values() {
        packages
            .entry(source)
            .or_insert_with(|| dependency(&input.graph.nodes[&SourceName::from(source)]));
    }
    write_pretty_json(
        &root.join(PROVENANCE_FILE),
        &Provenance {
            schema_version: SCHEMA_VERSION,
            package: root_package,
            packages,
            items,
        },
        "plugin provenance",
    )
}

/// A fetched dependency's repository is the one it was fetched from, since `commit` is only sure
/// to exist there. One read from a folder has only what its manifest declares.
fn dependency(node: &ResolvedNode) -> Package {
    let repository = match &node.fetch_url {
        Some(url) => web_url(url.as_ref()),
        None => node
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.package.repository.as_ref())
            .and_then(toml::Value::as_str)
            .and_then(declared_url),
    };
    let resolved = resolved_dependency(node);
    Package {
        version: resolved.version,
        repository,
        commit: resolved.commit,
    }
}

fn declared_url(repository: &str) -> Option<String> {
    web_url(&repository_url(repository))
}
