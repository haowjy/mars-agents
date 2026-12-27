//! Builds the view of a settled graph that `mars_schema::selection::select` reads, and answers
//! for the parts only the binary knows: the bootstrap documents, hooks and MCP servers found in
//! each package's tree, and the `\` an exclude entry may spell on Windows.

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
    own_package: Option<SelectionFacts>,
) -> GraphView {
    let packages = registry
        .iter()
        .map(|(name, package)| {
            (
                name,
                &package.node,
                extra_items(package.items(), &package.node),
            )
        })
        .collect();
    graph_view(consumer_requests(config), own_package, packages)
}

/// Selection for a hand-built graph, whose bootstrap documents, hooks and MCP servers are found
/// on disk.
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
                true,
                &mut crate::diagnostic::DiagnosticCollector::new(),
            )
            .expect("test tree");
            (name, node, extra_items(items.iter(), node))
        })
        .collect();
    mars_schema::selection::select(&graph_view(consumer_requests(config), None, packages))
}

/// With an `own_package`, the consumer's entries are that package's edges, so its
/// `[package.agents]` names what they bring as any package's does.
fn graph_view(
    requests: Vec<Request>,
    own_package: Option<SelectionFacts>,
    packages: Vec<(&SourceName, &super::ResolvedNode, Vec<Item>)>,
) -> GraphView {
    let packages: HashMap<_, _> = packages
        .into_iter()
        .map(|(name, node, extras)| {
            (
                name.to_string(),
                package_view(node.prepared.selection.clone(), extras),
            )
        })
        .collect();
    let (requests, root) = match own_package {
        Some(facts) => {
            let facts = SelectionFacts {
                edges: requests,
                ..facts
            };
            (Vec::new(), Some(package_view(facts, Vec::new())))
        }
        None => (requests, None),
    };
    GraphView {
        requests,
        root,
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
            rename: dependency.rename.clone(),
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
fn extra_items<'a>(
    items: impl Iterator<Item = &'a DiscoveredItem>,
    node: &super::ResolvedNode,
) -> Vec<Item> {
    items
        .filter(|item| !matches!(item.id.kind, ItemKind::Agent | ItemKind::Skill))
        .map(|item| Item {
            kind: item.id.kind,
            slug: item.id.name.to_string(),
            path: slashed(&item.source_path.to_string_lossy()),
        })
        .chain(mcp_servers(node))
        .collect()
}

/// The MCP servers a package ships: the ones translated from a foreign plugin, and the authored
/// `mcp/` directories. What can't be read is for target building to report, once.
fn mcp_servers(node: &super::ResolvedNode) -> Vec<Item> {
    let item = |slug: String, dir: &str| Item {
        kind: ItemKind::McpServer,
        slug,
        path: format!("mcp/{dir}"),
    };
    let translated = node
        .prepared
        .mcp_servers
        .iter()
        .map(|server| item(server.name.clone(), &server.name));
    let authored = crate::compiler::mcp::authored_server_names(
        &node.rooted_ref.package_root,
        node.source_name.as_str(),
    );
    translated
        .chain(authored.into_iter().map(|(dir, name)| item(name, &dir)))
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
