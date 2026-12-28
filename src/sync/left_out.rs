//! The links a package's items are installed without (`source::links`).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use crate::config::EffectiveConfig;
use crate::diagnostic::{Diagnostic, DiagnosticCategory, DiagnosticCollector, Owner};
use crate::error::MarsError;
use crate::lock::RecordRef;
use crate::resolve::{ResolvedGraph, ResolvedNode};
use crate::source::links::{LeftOut, Reason, is_at_or_below};
use crate::sync::target::{TargetItem, TargetState};
use mars_schema::filter::FilterMode;
use mars_schema::item::ItemKind;

/// Warn once for each link left out of a package at or below an item this sync installs, held on
/// the records of the items it is in (a hook's or MCP server's copies for each target are one
/// cause). A link that is itself an item, or a folder of items, warns on the source's records,
/// unless the consumer's filter would not have taken it. Any other link installs nothing, so it
/// says nothing.
pub(crate) fn report(
    target: &TargetState,
    graph: &ResolvedGraph,
    effective: &EffectiveConfig,
    cache: &crate::source::GlobalCache,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    for (source_name, node) in &graph.nodes {
        let Some((left_out, root)) = package_left_out(node, cache)? else {
            continue;
        };
        if left_out.is_empty() {
            continue;
        }
        let authored = authored_paths(node);
        // By link: the item it is in and the records it concerns.
        let mut inside: BTreeMap<&str, (String, Vec<RecordRef>)> = BTreeMap::new();
        for item in target
            .items
            .values()
            .filter(|item| &item.source_name == source_name)
        {
            let Some(path) = authored.get(&item.source_path).cloned().or_else(|| {
                let relative = item.source_path.strip_prefix(&node.rooted_ref.package_root);
                relative.ok().map(crate::fs::ignore::slash_relative)
            }) else {
                continue;
            };
            for link in left_out
                .iter()
                .filter(|link| is_at_or_below(&link.path, &path))
            {
                inside
                    .entry(&link.path)
                    .or_insert_with(|| (item_label(item), Vec::new()))
                    .1
                    .push(RecordRef::Item(crate::lock::item_key(&item.id)));
            }
        }
        let say = |records: Vec<RecordRef>, text: String, diag: &mut DiagnosticCollector| {
            diag.hold_any(
                records,
                Diagnostic {
                    category: Some(DiagnosticCategory::Advisory),
                    ..Diagnostic::warning("link-left-out", text)
                },
            );
        };
        let source = crate::layer::source_label(source_name.as_str());
        let remedy = remedy(graph.owner(source_name));
        let filter = effective
            .dependencies
            .get(source_name)
            .map(|dep| &dep.filter);
        for link in &left_out {
            let why = link.reason.describe(root);
            let path = &link.path;
            if let Some((item, records)) = inside.remove(path.as_str()) {
                say(
                    records,
                    format!(
                        "{item} from `{source}` is installed without `{path}`: it {why}; {remedy}"
                    ),
                    diag,
                );
            } else if let Some((what, are)) = filter.and_then(|filter| items_lost(path, filter)) {
                say(
                    vec![
                        RecordRef::Source(source_name.to_string()),
                        RecordRef::Dependency(source_name.to_string()),
                    ],
                    format!(
                        "{what} from `{source}` {are} not installed: its link `{path}` {why}; {remedy}"
                    ),
                    diag,
                );
            }
        }
    }
    Ok(())
}

fn remedy(owner: Owner<'_>) -> String {
    match owner {
        Owner::Dependency(source) => format!(
            "its author has to fix the link, and {} takes a newer release",
            crate::diagnostic::newer_release(source)
        ),
        Owner::Own { dir } | Owner::Path { dir, .. } => format!("fix it in {}", dir.display()),
    }
}

/// The links left out of `node`'s package, by path from its root, and what their targets may not
/// leave. A checkout in the cache stored its list when it was fetched; a folder the user points at
/// is read live, where `PackageRoot` refuses a link that leaves it, and only a link that reaches
/// nothing is left out silently.
fn package_left_out(
    node: &ResolvedNode,
    cache: &crate::source::GlobalCache,
) -> Result<Option<(Vec<LeftOut>, &'static str)>, MarsError> {
    let checkout = &node.rooted_ref.checkout_root;
    if node.fetch_url.is_none() && !checkout.starts_with(cache.archives_dir()) {
        let root = &node.rooted_ref.authored_root;
        let tree = crate::source::package_tree::disk_tree(
            root,
            &crate::fs::TreeIgnoreFilter::for_package(root),
        )?;
        let left_out = tree.copies().left_out.into_iter();
        let reaches_nothing =
            |link: &LeftOut| matches!(link.reason, Reason::Missing | Reason::Loop);
        return Ok(Some((
            left_out.filter(reaches_nothing).collect(),
            "the package folder",
        )));
    }
    if !checkout.starts_with(cache.archives_dir()) {
        return Ok(None);
    }
    let package = node
        .rooted_ref
        .authored_root
        .strip_prefix(checkout)
        .map(crate::fs::ignore::slash_relative)
        .unwrap_or_default();
    let left_out = crate::source::archive::left_out(checkout)?
        .into_iter()
        .filter(|link| is_at_or_below(&link.path, &package))
        .map(|link| LeftOut {
            path: match package.as_str() {
                "" => link.path,
                package => link.path[package.len() + 1..].to_owned(),
            },
            reason: link.reason,
        })
        .collect();
    Ok(Some((left_out, "the package's repository")))
}

/// What a left-out link at `path` would have installed when it is itself an item or a folder of
/// items, if `filter` takes it, with its verb. Only a direct dependency has
/// a filter: a package reached through another is installed for what is asked of it, and an item
/// asked of it that is missing is reported as missing.
fn items_lost(path: &str, filter: &FilterMode) -> Option<(String, &'static str)> {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    let container = parent.rsplit('/').next().unwrap_or(parent);
    let (kind, item) = match (container, name) {
        ("agents", name) if name.ends_with(".md") => {
            (ItemKind::Agent, Some(&name[..name.len() - 3]))
        }
        ("skills", name) => (ItemKind::Skill, Some(name)),
        ("hooks", name) => (ItemKind::Hook, Some(name)),
        ("mcp", name) => (ItemKind::McpServer, Some(name)),
        (_, "agents") => (ItemKind::Agent, None),
        (_, "skills") => (ItemKind::Skill, None),
        (_, "hooks") => (ItemKind::Hook, None),
        (_, "mcp") => (ItemKind::McpServer, None),
        _ => return None,
    };
    let listed = |names: &[mars_schema::names::ItemName], item: Option<&str>| match item {
        Some(item) => names.iter().any(|name| name.as_str() == item),
        None => !names.is_empty(),
    };
    let taken = match filter {
        FilterMode::All => true,
        FilterMode::Include { agents, skills } => match kind {
            ItemKind::Agent => listed(agents, item),
            ItemKind::Skill => listed(skills, item),
            _ => false,
        },
        FilterMode::Exclude(names) => item.is_none_or(|item| !listed(names, Some(item))),
        FilterMode::OnlySkills => kind == ItemKind::Skill,
        FilterMode::OnlyAgents => kind == ItemKind::Agent,
    };
    let noun = kind_noun(kind);
    taken.then(|| match item {
        Some(item) => (format!("{noun} `{item}`"), "is"),
        None => (format!("the {noun}s in `{path}`"), "are"),
    })
}

/// Where each of `node`'s Agents and skills is staged, and the path it was read from in the
/// package. Hooks, MCP servers and bootstrap docs are staged at the path they were read from.
fn authored_paths(node: &ResolvedNode) -> HashMap<PathBuf, String> {
    node.prepared
        .definitions
        .iter()
        .map(|definition| {
            let item = |path: &str| crate::discover::definition_item(definition, path).source_path;
            let staged = node
                .rooted_ref
                .package_root
                .join(item(&definition.output_path));
            let authored = crate::fs::ignore::slash_relative(&item(&definition.source_path));
            (staged, authored)
        })
        .collect()
}

fn kind_noun(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Agent => "agent",
        ItemKind::Skill => "skill",
        ItemKind::Hook => "hook",
        ItemKind::McpServer => "MCP server",
        ItemKind::BootstrapDoc => "bootstrap doc",
    }
}

fn item_label(item: &TargetItem) -> String {
    let name = item.id.name.as_str();
    // A hook's or MCP server's copy for each target is named `guard@claude`.
    let name = match item.id.kind {
        ItemKind::Hook | ItemKind::McpServer => name.split_once('@').map_or(name, |(name, _)| name),
        _ => name,
    };
    format!("{} `{name}`", kind_noun(item.id.kind))
}
