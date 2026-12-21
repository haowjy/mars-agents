use mars_schema::resolve::LockedDependency;
use mars_schema::version::Constraint;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use indexmap::IndexMap;

use crate::config::{EffectiveDependency, Manifest};
use crate::source::ResolvedRef;
use crate::types::{SourceId, SourceName, SourceUrl};

#[derive(Debug, Clone)]
pub struct ResolvedGraph {
    pub nodes: IndexMap<SourceName, ResolvedNode>,
    /// Alphabetical, for the order sync walks the packages in. The order skill refs resolve in is
    /// not this one; `selection` computes it.
    pub order: Vec<SourceName>,
    pub selection: mars_schema::selection::SelectionResult,
    pub version_constraints: HashMap<SourceName, Vec<(String, Constraint)>>,
    /// This is classified during staging and consumed only by the recovery halt
    /// gate at the reader/compiler boundary.
    pub unreadable_hook_surfaces:
        std::collections::BTreeMap<SourceName, std::collections::BTreeSet<String>>,
}

impl ResolvedGraph {
    pub(crate) fn dependency_depths(
        &self,
        dependencies: &IndexMap<SourceName, EffectiveDependency>,
    ) -> HashMap<SourceName, usize> {
        let mut depths = HashMap::new();
        let mut queue = VecDeque::new();
        for name in dependencies.keys() {
            if self.nodes.contains_key(name) && !depths.contains_key(name) {
                depths.insert(name.clone(), 1);
                queue.push_back(name.clone());
            }
        }

        while let Some(current) = queue.pop_front() {
            let current_depth = depths[&current];
            if let Some(node) = self.nodes.get(&current) {
                for dep in node.deps() {
                    if !self.nodes.contains_key(&dep) {
                        continue;
                    }
                    let candidate = current_depth + 1;
                    if depths.get(&dep).is_none_or(|depth| candidate < *depth) {
                        queue.push_back(dep.clone());
                        depths.insert(dep, candidate);
                    }
                }
            }
        }

        depths
    }

    pub(crate) fn dependency_decl_orders(
        &self,
        dependencies: &IndexMap<SourceName, EffectiveDependency>,
    ) -> HashMap<SourceName, usize> {
        let mut orders = HashMap::new();
        let mut queue = VecDeque::new();

        for (idx, source_name) in dependencies.keys().enumerate() {
            if self.nodes.contains_key(source_name) {
                orders.insert(source_name.clone(), idx + 1);
                queue.push_back(source_name.clone());
            }
        }

        while let Some(current) = queue.pop_front() {
            let current_order = orders[&current];
            let Some(node) = self.nodes.get(&current) else {
                continue;
            };

            for dep in node.deps() {
                if !self.nodes.contains_key(&dep) {
                    continue;
                }
                match orders.get_mut(&dep) {
                    Some(existing) if current_order < *existing => {
                        *existing = current_order;
                        queue.push_back(dep.clone());
                    }
                    Some(_) => {}
                    None => {
                        orders.insert(dep.clone(), current_order);
                        queue.push_back(dep.clone());
                    }
                }
            }
        }

        orders
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EngineFallbackSkippedVersion {
    pub version: String,
    pub requirements: Vec<EngineFallbackRequirement>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EngineFallbackRequirement {
    pub engine: String,
    pub requirement: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EngineFallback {
    pub source: String,
    pub skipped: Vec<EngineFallbackSkippedVersion>,
    pub selected_version: String,
    pub engines: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedNode {
    pub source_name: SourceName,
    /// Canonical identity: compare it, never fetch with it (scheme and user are stripped).
    pub source_id: SourceId,
    /// The URL the resolver fetched this git source with, as the entry spelled it. The only locator
    /// for any git call after resolve (version listing, upgrade check, HEAD lookup). `None` for
    /// a path source.
    pub fetch_url: Option<SourceUrl>,
    pub rooted_ref: RootedSourceRef,
    pub prepared: std::sync::Arc<mars_schema::prepare::Prepared>,
    /// Its manifest entries, by the names their packages have in the graph. `prepared` has the
    /// names its author wrote, which differ for a user-level package (`_user-<name>`).
    pub edges: Vec<mars_schema::selection::Request>,
    pub resolved_ref: ResolvedRef,
    pub manifest: Option<Manifest>,
}

impl ResolvedGraph {
    /// Who can change the items of `source` (`diagnostic::Owner`): a source read from a folder is
    /// the user's to edit there, unless a host wrote it.
    pub(crate) fn owner<'a>(&'a self, source: &'a SourceName) -> crate::diagnostic::Owner<'a> {
        self.nodes.get(source).map_or_else(
            || crate::diagnostic::Owner::of(source.as_str(), None),
            ResolvedNode::owner,
        )
    }
}

impl ResolvedNode {
    /// The package's `[package] uses-providers`: `None` when its author wrote no `[package]`
    /// table, though preparation generates one for a manifest-free tree (the user level's
    /// `.mars-src`, a foreign plugin), which declares nothing.
    pub(crate) fn declared(&self) -> Option<&[String]> {
        self.prepared
            .manifest
            .as_ref()
            .filter(|manifest| manifest.source_path.is_some())?;
        self.manifest
            .as_ref()
            .map(|manifest| manifest.package.uses_providers.as_slice())
    }

    /// Who can change this package's files: the one rule, for every report about them.
    pub(crate) fn owner(&self) -> crate::diagnostic::Owner<'_> {
        let dir = self
            .fetch_url
            .is_none()
            .then_some(self.rooted_ref.authored_root.as_path());
        crate::diagnostic::Owner::of(self.source_name.as_str(), dir)
    }

    /// The graph names of the packages this depends on, in declaration order.
    pub fn deps(&self) -> impl Iterator<Item = SourceName> + '_ {
        self.edges
            .iter()
            .map(|edge| SourceName::from(edge.name.as_str()))
    }

    /// Whether the package gives a consumer something other than items: other packages to
    /// install or `[models]` aliases.
    pub fn contributes_beyond_items(&self) -> bool {
        self.deps().next().is_some()
            || self
                .manifest
                .as_ref()
                .is_some_and(|manifest| !manifest.models.is_empty())
    }
}

#[derive(Debug, Clone)]
pub struct RootedSourceRef {
    /// The checkout the package's files came from: the marketplace's for a local plugin, the
    /// plugin's own repository for a remote one.
    pub checkout_root: PathBuf,
    /// Immutable package origin after applying `subpath` (or the plugin's root).
    pub authored_root: PathBuf,
    /// Current materialized content view. Relative dependencies must never use this.
    pub package_root: PathBuf,
    pub plugin: Option<PluginRoot>,
}

pub use mars_schema::resolve::PluginRoot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveMode {
    /// Normal sync: replay compatible lock entries, otherwise pick newest compatible.
    Sync,
    /// Frozen sync: require the lock to replay exactly.
    Frozen,
    /// Upgrade: bypass lock replay for targets, leave non-targets lock-preferred.
    Upgrade {
        /// Empty means every source is an upgrade target.
        targets: HashSet<SourceName>,
        /// Treat direct target constraints as unconstrained so the manifest can be bumped.
        bump_direct_constraints: bool,
    },
}

#[derive(Debug, Clone)]
pub struct ResolveOptions {
    pub mode: ResolveMode,
    pub mars_version: Option<semver::Version>,
    pub meridian_version: Option<semver::Version>,
    pub ignore_requires_mars: bool,
    pub ignore_requires_meridian: bool,
    pub(crate) source_overrides: indexmap::IndexMap<SourceName, std::path::PathBuf>,
    pub(crate) prepared_sources:
        indexmap::IndexMap<SourceName, std::sync::Arc<mars_schema::prepare::Prepared>>,
    /// The user level's part of the graph. See [`Self::with_user_layer`].
    pub(crate) user_layer: UserLayer,
    /// Optional progress sink for transient terminal status updates.
    pub progress: Option<crate::progress::SharedProgress>,
}

/// What `sync::layers` injected for the user level into a project's graph.
#[derive(Debug, Clone, Default)]
pub(crate) struct UserLayer {
    /// The root dependencies the injection added (`_user-<name>`). Each is namespaced
    /// (`mars_schema::resolve::Dependency::namespace`): what its packages declare is named
    /// `_user-*` too and replays [`Self::pins`] exactly.
    pub roots: HashSet<SourceName>,
    /// The user level's lock rows, as `_user-<name>`: the only pins its sources replay.
    pub pins: indexmap::IndexMap<SourceName, LockedDependency>,
}

impl Default for ResolveOptions {
    fn default() -> Self {
        Self {
            mode: ResolveMode::Sync,
            mars_version: None,
            meridian_version: None,
            ignore_requires_mars: false,
            ignore_requires_meridian: false,
            source_overrides: indexmap::IndexMap::new(),
            prepared_sources: indexmap::IndexMap::new(),
            user_layer: UserLayer::default(),
            progress: None,
        }
    }
}

impl ResolveOptions {
    pub fn sync() -> Self {
        Self::default()
    }

    pub fn frozen() -> Self {
        Self {
            mode: ResolveMode::Frozen,
            ..Self::default()
        }
    }

    pub fn upgrade(targets: HashSet<SourceName>, bump_direct_constraints: bool) -> Self {
        Self {
            mode: ResolveMode::Upgrade {
                targets,
                bump_direct_constraints,
            },
            ..Self::default()
        }
    }

    pub(crate) fn with_source_overrides(
        mut self,
        source_overrides: indexmap::IndexMap<SourceName, std::path::PathBuf>,
    ) -> Self {
        self.source_overrides = source_overrides;
        self
    }

    /// Pin the user level's sources to its own lock: a project sync replays them and never
    /// resolves them again (`mars --user sync` does), whatever the project's lock says.
    pub(crate) fn with_user_layer(mut self, user_layer: UserLayer) -> Self {
        self.user_layer = user_layer;
        self
    }

    pub(crate) fn with_prepared_source(
        mut self,
        source_name: SourceName,
        prepared: std::sync::Arc<mars_schema::prepare::Prepared>,
    ) -> Self {
        self.prepared_sources.insert(source_name, prepared);
        self
    }

    pub(crate) fn direct_constraint_for(
        &self,
        source_name: &SourceName,
        declared: Constraint,
    ) -> Constraint {
        if matches!(
            &self.mode,
            ResolveMode::Upgrade {
                bump_direct_constraints: true,
                ..
            }
        ) && self.is_upgrade_target(source_name)
        {
            Constraint::Latest
        } else {
            declared
        }
    }

    pub(crate) fn is_upgrade_target(&self, source_name: &SourceName) -> bool {
        match &self.mode {
            ResolveMode::Upgrade { targets, .. } => {
                targets.is_empty() || targets.contains(source_name)
            }
            ResolveMode::Sync | ResolveMode::Frozen => false,
        }
    }
}

#[cfg(test)]
pub(crate) fn prepared_with_deps(deps: &[&str]) -> std::sync::Arc<mars_schema::prepare::Prepared> {
    let manifest = (!deps.is_empty()).then(|| {
        let mut text = String::from("[package]\nschema = 1\nname = \"p\"\nversion = \"1.0.0\"\n");
        for dep in deps {
            text.push_str(&format!("\n[dependencies.{dep}]\npath = \"/{dep}\"\n"));
        }
        mars_schema::prepare::PreparedManifest {
            source_path: Some("mars.toml".to_string()),
            output_path: "mars.toml".to_string(),
            reading: mars_schema::manifest::read(&text),
            normalized_bytes: text.into_bytes(),
            change: mars_schema::prepare::ChangeRecord::None,
        }
    });
    std::sync::Arc::new(mars_schema::prepare::Prepared {
        classification: mars_schema::prepare::Classification::Empty,
        selection: mars_schema::selection::SelectionFacts {
            edges: deps
                .iter()
                .map(|dep| mars_schema::selection::Request {
                    name: (*dep).to_string(),
                    filter: mars_schema::filter::FilterMode::All,
                })
                .collect(),
            ..Default::default()
        },
        manifest,
        definitions: Vec::new(),
        payload: Vec::new(),
        mcp_servers: Vec::new(),
        diagnostics: Default::default(),
        changes: Default::default(),
    })
}
