//! Dependency resolution: which version of which source, for the whole graph.
//!
//! The rules live in `mars_schema::resolve`, which Meridian Flow drives too. This module builds
//! its request from the configuration, answers its lookups with git and the disk
//! ([`CliAnswers`]), and then does what the core leaves to the binary on the graph it returns:
//! reports each package's files, finds its hooks and items, and selects what the graph installs.

mod answers;
mod provider;
mod publish;
mod requires;
mod select;
mod types;

use std::collections::BTreeMap;
use std::sync::Arc;

use indexmap::IndexMap;
use mars_schema::resolve::{
    Bounds, Dependency, Diagnostic as Note, Level, Mode, Outcome, Request, Resolved, Spec,
};

#[cfg(all(test, unix))]
pub(crate) use answers::apply_subpath;
use answers::{CliAnswers, mars_error};
pub(crate) use provider::RealSourceProvider;
pub use provider::SourceProvider;
pub use publish::PublishLens;
pub(crate) use publish::resolve_publish_graph_from_config;
pub(crate) use requires::check_consumer_package_requirements;
pub(crate) use select::portable_facts;
#[cfg(test)]
pub(crate) use select::select_for_test;
pub(crate) use select::slashed;
pub use types::*;

use crate::config::{EffectiveConfig, SourceSpec};
use crate::diagnostic::DiagnosticCollector;
use crate::discover;
use crate::error::MarsError;
use crate::lock::{LockFile, RecordRef};
use crate::types::{CommitHash, SourceId, SourceName, SourceUrl};
use mars_schema::item::ItemKind;
use mars_schema::names::ItemName;

/// A resolved package with the items discovery found in its files.
#[derive(Debug, Clone)]
pub(crate) struct RegisteredPackage {
    pub(crate) node: ResolvedNode,
    pub(crate) items: IndexMap<(ItemKind, ItemName), discover::DiscoveredItem>,
}

impl RegisteredPackage {
    pub(crate) fn items(&self) -> impl Iterator<Item = &discover::DiscoveredItem> {
        self.items.values()
    }
}

/// Shares fetched tags, refs, checkouts and trees across separate graph resolutions (a project's
/// own graph, the user level's, and any host bundle).
pub(crate) struct Resolver<'a> {
    answers: CliAnswers<'a>,
}

impl<'a> Resolver<'a> {
    pub(crate) fn new(
        provider: &'a dyn SourceProvider,
        progress: Option<&'a dyn crate::progress::ProgressSink>,
    ) -> Self {
        Self {
            answers: CliAnswers::new(provider, progress),
        }
    }

    pub(crate) fn resolve(
        &mut self,
        config: &EffectiveConfig,
        locked: Option<&LockFile>,
        options: &ResolveOptions,
        diag: &mut DiagnosticCollector,
    ) -> Result<ResolvedGraph, MarsError> {
        self.resolve_part(config, locked, options, None, diag)
    }

    /// Resolve and select a layer (`_user-` or `_provided-`) in its own graph, then apply `prefix`
    /// to every name so it can join the project's graph without colliding.
    pub(crate) fn resolve_layer(
        &mut self,
        config: &EffectiveConfig,
        locked: Option<&LockFile>,
        options: &ResolveOptions,
        prefix: &str,
        diag: &mut DiagnosticCollector,
    ) -> Result<ResolvedGraph, MarsError> {
        self.resolve_part(config, locked, options, Some(prefix), diag)
    }

    fn resolve_part(
        &mut self,
        config: &EffectiveConfig,
        locked: Option<&LockFile>,
        options: &ResolveOptions,
        prefix: Option<&str>,
        diag: &mut DiagnosticCollector,
    ) -> Result<ResolvedGraph, MarsError> {
        let request = request(config, locked, options);
        let resolved = loop {
            match mars_schema::resolve::resolve(&request, &self.answers) {
                Outcome::Needs(needs) => {
                    if !self.answers.fulfill_needs(&needs) {
                        return Err(MarsError::Internal(format!(
                            "resolution asked for answers that were already fulfilled: {needs:?}"
                        )));
                    }
                }
                Outcome::Failed(failed) => {
                    for note in &failed.diagnostics {
                        replay(note, diag);
                    }
                    return Err(match mars_error(failed.failure, &self.answers) {
                        // Only `--frozen` reads a commit from the lock and stops at the first one
                        // gone; a plain sync re-resolves, so this is the one place the lock is the
                        // cause.
                        MarsError::CommitUnreachable { commit, url }
                            if prefix.is_none() && matches!(options.mode, ResolveMode::Frozen) =>
                        {
                            MarsError::FrozenViolation {
                                message: format!(
                                    "locked commit {commit} is no longer reachable in {url} (the tag may have been force-pushed); run `{}` without --frozen to re-resolve it, or `{}` to move to the newest version",
                                    crate::layout::root_cmd("sync"),
                                    crate::layout::root_cmd("upgrade"),
                                ),
                            }
                        }
                        error => error,
                    });
                }
                Outcome::Resolved(resolved) => break resolved,
            }
        };
        finish(config, options, resolved, &self.answers, prefix, diag)
    }
}

/// The name `name` takes in the joined graph when brought in under `prefix`.
pub(crate) fn layer_name(prefix: Option<&str>, name: &str) -> String {
    match prefix {
        Some(prefix) if !name.starts_with(prefix) => format!("{prefix}{name}"),
        _ => name.to_string(),
    }
}

/// Resolve `config`'s dependencies: the core walks the graph, asking `provider` through
/// [`CliAnswers`] for tags, refs and trees as it needs them.
pub fn resolve(
    config: &EffectiveConfig,
    provider: &dyn SourceProvider,
    locked: Option<&LockFile>,
    options: &ResolveOptions,
    diag: &mut DiagnosticCollector,
) -> Result<ResolvedGraph, MarsError> {
    Resolver::new(provider, options.progress.as_deref()).resolve(config, locked, options, diag)
}

fn request(
    config: &EffectiveConfig,
    locked: Option<&LockFile>,
    options: &ResolveOptions,
) -> Request {
    let root = config
        .dependencies
        .iter()
        .map(|(name, dependency)| {
            let spec = match &dependency.spec {
                SourceSpec::Git(git) => Spec::Git {
                    url: git.url.to_string(),
                    version: git.version.clone(),
                },
                SourceSpec::Path(path) => Spec::Path(path.to_string_lossy().into_owned()),
            };
            // A local override replaces the source; the declared one only names the identity.
            let declared = match (&dependency.declared_source_id, &dependency.source_id) {
                (declared, actual) if declared == actual => spec.clone(),
                (SourceId::Git { url, .. }, _) => Spec::Git {
                    url: url.to_string(),
                    version: None,
                },
                (SourceId::Path { canonical, .. }, _) => {
                    Spec::Path(canonical.to_string_lossy().into_owned())
                }
            };
            Dependency {
                name: name.to_string(),
                constraint: options.direct_constraint_for(name, spec.constraint()),
                declared,
                spec,
                subpath: dependency.subpath.clone(),
                plugin: dependency.source_id.plugin().map(str::to_owned),
                required_by: "mars.toml".to_string(),
                declared_in: None,
                dialect: dependency.dialect,
            }
        })
        .collect();
    Request {
        root,
        supplied: options
            .prepared_sources
            .iter()
            .map(|(name, prepared)| (name.to_string(), Arc::clone(prepared)))
            .collect(),
        overrides: options
            .source_overrides
            .iter()
            .map(|(name, path)| (name.to_string(), path.to_string_lossy().into_owned()))
            .collect(),
        locked: locked
            .into_iter()
            .flat_map(|lock| &lock.dependencies)
            .map(|(name, source)| (name.to_string(), source.clone()))
            .collect(),
        mode: match &options.mode {
            ResolveMode::Sync => Mode::Sync,
            ResolveMode::Frozen => Mode::Frozen,
            ResolveMode::Upgrade { targets, .. } => Mode::Upgrade {
                targets: targets.iter().map(ToString::to_string).collect(),
            },
        },
        engine: requires::engine(options),
        bounds: Bounds::default(),
    }
}

fn replay(note: &Note, diag: &mut DiagnosticCollector) {
    let Note::Note {
        level,
        code,
        message,
        once,
    } = note
    else {
        return;
    };
    match (level, once) {
        (Level::Warning, true) => diag.warn_once(code.clone(), message.clone()),
        (Level::Warning, false) => diag.warn(code.clone(), message.clone()),
        (Level::Advisory, _) => diag.warn_advisory(code.clone(), message.clone()),
        (Level::Info, _) => diag.info(code.clone(), message.clone()),
    }
}

/// What the core leaves to the binary, package by package in the order the core registered them:
/// find each package's hooks and items, select on the unprefixed graph, then apply any layer
/// prefix and report what preparing the files found.
fn finish(
    config: &EffectiveConfig,
    options: &ResolveOptions,
    resolved: Resolved,
    answers: &CliAnswers<'_>,
    prefix: Option<&str>,
    diag: &mut DiagnosticCollector,
) -> Result<ResolvedGraph, MarsError> {
    let mut registry: IndexMap<SourceName, RegisteredPackage> = IndexMap::new();
    for note in &resolved.diagnostics {
        let Note::Registered { package } = note else {
            replay(note, diag);
            continue;
        };
        let core = &resolved.nodes[package];
        let node = node(core, answers)?;
        let items = discover::package_items(
            &node.rooted_ref.authored_root,
            Some(node.source_name.as_ref()),
            &node.prepared,
            None,
            diag,
        )?
        .into_iter()
        .map(|item| ((item.id.kind, item.id.name.clone()), item))
        .collect::<IndexMap<_, _>>();
        registry.insert(node.source_name.clone(), RegisteredPackage { node, items });
    }

    // Selection places the skills an Agent names and never judges a ref: sync judges against
    // what it installs (`sync::validate`), `mars check` against the package (`mars_schema::check`).
    let view = select::registry_view(config, &registry);
    let mut selection = mars_schema::selection::select(&view);
    if prefix.is_none() {
        // A package that only names other packages or ships `[models]` has no items by design.
        // Only the root being synced names a source with a `subpath` to fix.
        for (name, package) in &registry {
            if package.items.is_empty() && !package.node.contributes_beyond_items() {
                diag.hold_warning(
                    RecordRef::Dependency(name.to_string()),
                    "source.empty",
                    format!(
                        "`{name}` has no agents, skills, hooks or MCP servers at its root, so nothing is installed from it; Mars reads `agents/` and `skills/` inside a package root, so a `subpath` must name the folder that contains them",
                    ),
                );
            }
        }
        // The lock records no filter, so a change of only names that select nothing is not news
        // (`AGENTS.md`).
        for unmatched in mars_schema::selection::unmatched_names(&view) {
            // A new release of either package can cause the loss: the one that lists the item or
            // the one that no longer ships it.
            let mut records = vec![
                RecordRef::Dependency(unmatched.package.clone()),
                RecordRef::Source(unmatched.package.clone()),
            ];
            records.extend(unmatched.listed_by.clone().map(RecordRef::Dependency));
            diag.hold_any(
                records,
                crate::diagnostic::Diagnostic {
                    category: Some(crate::diagnostic::DiagnosticCategory::Advisory),
                    ..crate::diagnostic::Diagnostic::warning(
                        mars_schema::selection::ITEM_MISSING,
                        mars_schema::selection::unmatched_name_message(&unmatched),
                    )
                },
            );
        }
    }

    let mut nodes: IndexMap<SourceName, ResolvedNode> = IndexMap::with_capacity(registry.len());
    let mut unreadable_hook_surfaces = BTreeMap::new();
    for (raw_name, package) in registry {
        let mut node = package.node;
        let name = SourceName::from(layer_name(prefix, raw_name.as_str()));
        node.source_name = name.clone();
        node.resolved_ref.source_name = name.clone();
        if !options.prepared_sources.contains_key(&name) {
            crate::package_prepare::report_dependency(
                node.owner(),
                &name,
                node.resolved_ref.version.as_ref(),
                options.is_upgrade_target(&name),
                &node.prepared,
                &resolved.nodes[raw_name.as_str()].normalized,
                diag,
            );
        }
        // The user can neither upgrade nor remove a host's staged hooks, so one in a retired
        // schema is kept as the last sync installed it and never halts (`kept_hooks::settle`).
        if prefix != Some(crate::layer::HOST_PREFIX)
            && let crate::staging::HookSurfaceState::Unreadable { hook_names } =
                crate::staging::detect_unreadable_hook_surface(
                    &node.rooted_ref.authored_root,
                    diag,
                )?
        {
            unreadable_hook_surfaces.insert(name.clone(), hook_names);
        }
        nodes.insert(name, node);
    }

    if let Some(prefix) = prefix {
        prefix_selection(&mut selection, prefix);
    }
    let mut order: Vec<SourceName> = nodes.keys().cloned().collect();
    order.sort();
    for fallback in &resolved.engine_fallbacks {
        let mut fallback = engine_fallback(fallback);
        fallback.source = layer_name(prefix, &fallback.source);
        diag.record_engine_fallback(fallback);
    }
    Ok(ResolvedGraph {
        nodes,
        order,
        selection,
        version_constraints: resolved
            .constraints
            .into_iter()
            .map(|(name, constraints)| {
                let constraints = constraints
                    .into_iter()
                    .map(|(requester, constraint)| {
                        let requester = if requester == "mars.toml" {
                            requester
                        } else {
                            layer_name(prefix, &requester)
                        };
                        (requester, constraint)
                    })
                    .collect();
                (SourceName::from(layer_name(prefix, &name)), constraints)
            })
            .collect(),
        unreadable_hook_surfaces,
    })
}

fn prefix_selection(selection: &mut mars_schema::selection::SelectionResult, prefix: &str) {
    let p = |name: &str| layer_name(Some(prefix), name);
    for item in &mut selection.items {
        if let Some(package) = &mut item.package {
            *package = p(package);
        }
        for requester in &mut item.required_by {
            match requester {
                mars_schema::selection::Requester::Consumer => {}
                mars_schema::selection::Requester::Package { package }
                | mars_schema::selection::Requester::Item { package, .. } => {
                    *package = p(package);
                }
            }
        }
    }
    for missing in &mut selection.missing_skills {
        if let Some(package) = &mut missing.package {
            *package = p(package);
        }
        for package in &mut missing.searched {
            *package = p(package);
        }
    }
}

fn engine_fallback(fallback: &mars_schema::resolve::EngineFallback) -> EngineFallback {
    let mut engines: Vec<String> = Vec::new();
    let skipped = fallback
        .skipped
        .iter()
        .map(|skipped| EngineFallbackSkippedVersion {
            version: skipped.version.clone(),
            requirements: skipped
                .failures
                .iter()
                .map(|failure| {
                    let engine = failure.engine.to_string();
                    if !engines.contains(&engine) {
                        engines.push(engine.clone());
                    }
                    EngineFallbackRequirement {
                        engine,
                        requirement: failure.requirement.clone(),
                    }
                })
                .collect(),
        })
        .collect();
    EngineFallback {
        source: fallback.source.clone(),
        skipped,
        selected_version: fallback.selected_version.clone(),
        engines,
    }
}

/// The graph node for a package the core resolved: the directories its files are in, and the
/// manifest read as the rest of the binary reads one.
fn node(
    core: &mars_schema::resolve::Node,
    answers: &CliAnswers<'_>,
) -> Result<ResolvedNode, MarsError> {
    let authored_root = answers.rooted_dir(&core.rooted);
    let manifest = core
        .prepared
        .manifest
        .as_ref()
        .and_then(|manifest| {
            std::str::from_utf8(&manifest.normalized_bytes)
                .ok()
                .map(|content| (manifest, content))
        })
        .map(|(manifest, content)| {
            crate::config::parse_prepared_manifest(
                content,
                &authored_root.join("mars.toml"),
                &manifest.reading,
            )
        })
        .transpose()?
        .flatten();
    let name = SourceName::from(core.name.as_str());
    Ok(ResolvedNode {
        source_name: name.clone(),
        source_id: SourceId::from(&core.id),
        fetch_url: core.fetch_url.as_deref().map(SourceUrl::from),
        rooted_ref: RootedSourceRef {
            checkout_root: answers.checkout_dir(&core.rooted.checkout),
            authored_root: authored_root.clone(),
            package_root: authored_root,
            plugin: core.plugin.clone(),
        },
        prepared: Arc::clone(&core.prepared),
        resolved_ref: crate::source::ResolvedRef {
            source_name: name,
            version: core.resolved.version.clone(),
            version_tag: core.resolved.tag.clone(),
            commit: core.resolved.commit.as_deref().map(CommitHash::from),
            tree_path: answers.checkout_dir(&core.resolved.origin),
        },
        manifest,
    })
}

#[cfg(test)]
mod tests;
