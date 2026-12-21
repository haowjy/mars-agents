//! Builds the view of a settled graph that `mars_schema::selection::select` reads, and answers
//! for the parts only the binary knows: the bootstrap documents and hooks found in each
//! package's tree, and the `\` an exclude entry may spell on Windows.

use std::collections::HashMap;

use indexmap::IndexMap;
use mars_schema::filter::FilterMode;
use mars_schema::item::ItemKind;
use mars_schema::prepare::Prepared;
use mars_schema::selection::{GraphView, Item, PackageView, Request, SelectionFacts};

use crate::discover::DiscoveredItem;
use crate::types::SourceName;

/// The view selection reads of the registry the resolver settled and the consumer's own entries.
pub(super) fn registry_view(
    config: &crate::config::EffectiveConfig,
    registry: &IndexMap<SourceName, super::RegisteredPackage>,
) -> GraphView {
    let packages = registry
        .iter()
        .map(|(name, package)| (name, &package.node, extra_items(package.items())))
        .collect();
    graph_view(consumer_requests(config), packages)
}

/// Selection for a hand-built graph, whose bootstrap documents and hooks are found on disk.
#[cfg(test)]
pub(crate) fn select_for_test(
    config: &crate::config::EffectiveConfig,
    nodes: &IndexMap<SourceName, super::ResolvedNode>,
) -> mars_schema::selection::SelectionResult {
    let packages = nodes
        .iter()
        .map(|(name, node)| {
            let items = crate::discover::package_items(
                &node.rooted_ref.package_root,
                Some(name.as_str()),
                &node.prepared,
                None,
                &mut crate::diagnostic::DiagnosticCollector::new(),
            )
            .expect("test tree");
            (name, node, extra_items(items.iter()))
        })
        .collect();
    mars_schema::selection::select(&graph_view(consumer_requests(config), packages))
}

fn graph_view(
    requests: Vec<Request>,
    packages: Vec<(&SourceName, &super::ResolvedNode, Vec<Item>)>,
) -> GraphView {
    let packages: HashMap<_, _> = packages
        .into_iter()
        .map(|(name, node, extras)| {
            let mut facts = node.prepared.selection.clone();
            facts.edges = node.edges.clone();
            (name.to_string(), package_view(facts, extras))
        })
        .collect();
    GraphView {
        requests,
        root: None,
        packages,
    }
}

fn consumer_requests(config: &crate::config::EffectiveConfig) -> Vec<Request> {
    config
        .dependencies
        .iter()
        .map(|(name, dependency)| Request {
            name: name.to_string(),
            filter: portable_filter(&dependency.filter),
        })
        .collect()
}

/// What selection reads of `prepared`, with its filters spelled as selection compares them.
pub(crate) fn portable_facts(prepared: &Prepared) -> SelectionFacts {
    package_view(prepared.selection.clone(), Vec::new()).facts
}

fn package_view(mut facts: SelectionFacts, extra_items: Vec<Item>) -> PackageView {
    for edge in &mut facts.edges {
        edge.filter = portable_filter(&edge.filter);
    }
    PackageView { facts, extra_items }
}

/// The items preparation does not read: everything but Agents and skills.
fn extra_items<'a>(items: impl Iterator<Item = &'a DiscoveredItem>) -> Vec<Item> {
    items
        .filter(|item| !matches!(item.id.kind, ItemKind::Agent | ItemKind::Skill))
        .map(|item| Item {
            kind: item.id.kind,
            slug: item.id.name.to_string(),
            path: slashed(&item.source_path.to_string_lossy()),
        })
        .collect()
}

/// Selection compares paths as written with `/`; on Windows a path-style exclude may spell it `\`.
fn portable_filter(filter: &FilterMode) -> FilterMode {
    match filter {
        FilterMode::Exclude(names) if cfg!(windows) => FilterMode::Exclude(
            names
                .iter()
                .map(|name| slashed(name.as_str()).into())
                .collect(),
        ),
        other => other.clone(),
    }
}

pub(crate) fn slashed(path: &str) -> String {
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_string()
    }
}
