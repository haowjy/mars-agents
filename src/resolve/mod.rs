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

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use indexmap::IndexMap;
use mars_schema::resolve::{
    Bounds, Dependency, Diagnostic as Note, Failed, Level, Mode, Outcome, Request, Resolved, Spec,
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
use crate::lock::{RecordRef, Versions};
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

    /// Resolve and select a graph, applying `prefix` (`_user-` or `_provided-`) after selection
    /// when joining an extra layer into the project's graph.
    pub(crate) fn resolve(
        &mut self,
        config: &EffectiveConfig,
        locked: Option<&Versions>,
        options: &ResolveOptions,
        prefix: Option<&str>,
        diag: &mut DiagnosticCollector,
    ) -> Result<ResolvedGraph, MarsError> {
        let resolved = self
            .versions(config, locked, options)
            .map_err(|failed| failed.report(prefix, diag))?;
        self.finish(config, options, resolved, prefix, diag)
    }

    /// The first half of [`Self::resolve`]: which version of which source, with nothing said yet.
    /// [`Self::finish`] is the other half.
    pub(crate) fn versions(
        &mut self,
        config: &EffectiveConfig,
        locked: Option<&Versions>,
        options: &ResolveOptions,
    ) -> Result<Resolved, Unresolved> {
        let failed = match self.settle(&request(config, locked, options)) {
            Ok(Ok(resolved)) => return Ok(resolved),
            Ok(Err(failed)) => failed,
            Err(error) => {
                return Err(Unresolved {
                    error,
                    notes: Vec::new(),
                    frozen: false,
                });
            }
        };
        Err(Unresolved {
            error: mars_error(failed.failure, &self.answers),
            notes: failed.diagnostics,
            frozen: matches!(options.mode, ResolveMode::Frozen),
        })
    }

    /// [`Self::versions`] for an answer the caller can do without: it asks the user for no password,
    /// and a lookup that failed is made again by whoever needs it next.
    pub(crate) fn try_versions(
        &mut self,
        config: &EffectiveConfig,
        locked: Option<&Versions>,
        options: &ResolveOptions,
    ) -> Result<Resolved, Unresolved> {
        self.answers.ask_for_passwords(false);
        let resolved = self.versions(config, locked, options);
        self.answers.ask_for_passwords(true);
        if resolved.is_err() {
            self.answers.forget_failures();
        }
        resolved
    }

    /// Select what the packages of `resolved` install, and say what resolving and reading them
    /// found.
    pub(crate) fn finish(
        &self,
        config: &EffectiveConfig,
        options: &ResolveOptions,
        resolved: Resolved,
        prefix: Option<&str>,
        diag: &mut DiagnosticCollector,
    ) -> Result<ResolvedGraph, MarsError> {
        finish(config, options, resolved, &self.answers, prefix, diag)
    }

    /// The dependencies a plain sync of `config` would keep at the commit `locked` records: none
    /// when that sync would fail. The error that fails it stays with the answers, because another
    /// graph that needs the same one has to report it.
    pub(crate) fn kept_by_sync(
        &mut self,
        config: &EffectiveConfig,
        locked: &Versions,
        options: &ResolveOptions,
    ) -> BTreeSet<SourceName> {
        let options = ResolveOptions {
            mode: ResolveMode::Sync,
            ..options.clone()
        };
        let Ok(Ok(resolved)) = self.settle(&request(config, Some(locked), &options)) else {
            return BTreeSet::new();
        };
        resolved
            .nodes
            .values()
            .map(|node| (SourceName::from(node.name.as_str()), &node.resolved.commit))
            .filter(|(name, commit)| locked.get(name).is_some_and(|row| row.commit == **commit))
            .map(|(name, _)| name)
            .collect()
    }

    /// Run the core, fetching what it asks for, until it resolves or fails.
    fn settle(&mut self, request: &Request) -> Result<Result<Resolved, Failed>, MarsError> {
        let settled = self.answer_needs(request);
        self.answers.stop_early();
        settled
    }

    fn answer_needs(&mut self, request: &Request) -> Result<Result<Resolved, Failed>, MarsError> {
        let mut first = true;
        loop {
            self.answers.forget_read_errors();
            match mars_schema::resolve::resolve(request, &self.answers) {
                Outcome::Needs(needs) => {
                    if std::mem::take(&mut first) {
                        self.answers.start_early(request, &needs);
                    }
                    if !self.answers.fulfill_needs(&needs) {
                        return Err(MarsError::Internal(format!(
                            "resolution asked for answers that were already fulfilled: {needs:?}"
                        )));
                    }
                }
                Outcome::Failed(failed) => return Ok(Err(failed)),
                Outcome::Resolved(resolved) => return Ok(Ok(resolved)),
            }
        }
    }
}

/// A resolution that failed, and what it noted on the way.
pub(crate) struct Unresolved {
    pub(crate) error: MarsError,
    notes: Vec<Note>,
    frozen: bool,
}

impl Unresolved {
    /// Says the notes and returns the error.
    pub(crate) fn report(self, prefix: Option<&str>, diag: &mut DiagnosticCollector) -> MarsError {
        for note in &self.notes {
            replay(note, prefix, diag);
        }
        match self.error {
            // Only `--frozen` reads a commit from the lock and stops at the first one gone; a plain
            // sync re-resolves, so this is the one place the lock is the cause.
            MarsError::CommitUnreachable { commit, url } if prefix.is_none() && self.frozen => {
                MarsError::FrozenViolation {
                    message: format!(
                        "locked commit {commit} is no longer reachable in {url} (the tag may have been force-pushed); run `{}` without --frozen to re-resolve it, or `{}` to move to the newest version",
                        crate::layout::root_cmd("sync"),
                        crate::layout::root_cmd("upgrade"),
                    ),
                }
            }
            error => error,
        }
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
    locked: Option<&Versions>,
    options: &ResolveOptions,
    diag: &mut DiagnosticCollector,
) -> Result<ResolvedGraph, MarsError> {
    Resolver::new(provider, options.progress.as_deref())
        .resolve(config, locked, options, None, diag)
}

fn request(
    config: &EffectiveConfig,
    locked: Option<&Versions>,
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
                items_only: dependency.items_only,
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
            .flatten()
            .map(|(name, source)| (name.to_string(), source.clone()))
            .collect(),
        stand_ins: options
            .stand_ins
            .iter()
            .map(|(name, source)| (name.to_string(), source.clone()))
            .collect(),
        for_everyone: options.for_everyone,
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

fn replay(note: &Note, prefix: Option<&str>, diag: &mut DiagnosticCollector) {
    let Note::Note {
        level,
        code,
        message,
        once,
    } = note
    else {
        return;
    };
    let message = match prefix {
        Some(crate::layer::USER_PREFIX) => format!("user level: {message}"),
        Some(crate::layer::HOST_PREFIX) => format!("host bundle: {message}"),
        _ => message.clone(),
    };
    match (level, once) {
        (Level::Warning, true) => diag.warn_once(code.clone(), message),
        (Level::Warning, false) => diag.warn(code.clone(), message),
        (Level::Advisory, _) => diag.warn_advisory(code.clone(), message),
        (Level::Info, _) => diag.info(code.clone(), message),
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
            replay(note, prefix, diag);
            continue;
        };
        let core = &resolved.nodes[package];
        let node = node(core, answers)?;
        let items = discover::package_items(
            &node.rooted_ref.authored_root,
            Some(node.source_name.as_ref()),
            &node.prepared,
            None,
            node.fetch_url.is_some(),
            diag,
        )?
        .into_iter()
        .map(|item| ((item.id.kind, item.id.name.clone()), item))
        .collect::<IndexMap<_, _>>();
        registry.insert(node.source_name.clone(), RegisteredPackage { node, items });
    }

    // Selection places the skills an Agent names and never judges a ref: sync judges against
    // what it installs (`sync::validate`), `mars check` against the package (`mars_schema::check`).
    let view = select::registry_view(config, &registry, options.own_package.clone());
    let mut selection = mars_schema::selection::select(&view);
    if prefix.is_none() {
        // Warn when a dependency points at a folder with nothing Mars recognizes (`source.empty`).
        // Unlike `mars check`, local hooks still count as recognized content so `subpath` isn't
        // blamed for a hook's visibility.
        for (name, package) in &registry {
            if !package.items.is_empty() {
                continue;
            }
            let contents = discover::consumer_contents(
                &package.node.rooted_ref.authored_root,
                name.as_str(),
                &package.node.prepared,
                package
                    .node
                    .manifest
                    .as_ref()
                    .map_or(0, |manifest| manifest.models.len()),
                package.node.deps().count(),
                package.node.fetch_url.is_some(),
                &mut DiagnosticCollector::new(),
            );
            if contents.is_empty() && contents.hooks.is_empty() && contents.errors.is_empty() {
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
        for missing in &selection.missing_agents {
            // The project's own is said until it is fixed; a package's is news with its release.
            let records = missing.package.iter().flat_map(|by| {
                [
                    RecordRef::Dependency(by.clone()),
                    RecordRef::Source(by.clone()),
                ]
            });
            let of = missing
                .package
                .as_ref()
                .map_or_else(String::new, |by| format!(" of `{by}`"));
            let agent = &missing.agent;
            diag.hold_any(
                records.collect(),
                crate::diagnostic::Diagnostic::warning(
                    "package-agent.missing",
                    format!(
                        "`[package.agents.{agent}]`{of} changes nothing: no package here has an agent `{agent}`"
                    ),
                ),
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
                    name.as_str(),
                    diag,
                )?
        {
            unreadable_hook_surfaces.insert(name.clone(), hook_names);
        }
        nodes.insert(name, node);
    }

    if prefix.is_some() {
        let named = selection
            .items
            .iter_mut()
            .filter_map(|item| item.renamed.as_mut());
        for rename in selection.renames.iter_mut().chain(named) {
            rename.package = layer_name(prefix, &rename.package);
            rename.by = rename.by.take().map(|by| layer_name(prefix, &by));
        }
        for item in &mut selection.items {
            if let Some(package) = &mut item.package {
                *package = layer_name(prefix, package);
            }
            for requester in &mut item.required_by {
                if let mars_schema::selection::Requester::Package { package }
                | mars_schema::selection::Requester::Item { package, .. } = requester
                {
                    *package = layer_name(prefix, package);
                }
            }
        }
        for agent in &mut selection.extended_agents {
            let authors = agent.skills.iter_mut().map(|layer| &mut layer.by);
            for package in authors.chain([&mut agent.package]).flatten() {
                *package = layer_name(prefix, package);
            }
        }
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
            .map(|(name, constraints)| (SourceName::from(name), constraints))
            .collect(),
        unreadable_hook_surfaces,
    })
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
    let broken_links = match core.rooted.checkout {
        mars_schema::resolve::Origin::Git { .. } => None,
        mars_schema::resolve::Origin::Path { .. } => Some(answers.broken_links(&authored_root)),
    };
    Ok(ResolvedNode {
        broken_links,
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
