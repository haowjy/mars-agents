pub mod apply;
pub mod diff;
pub(crate) mod exclude;
mod finalize;
mod halt;
pub(crate) mod kept_hooks;
pub(crate) mod layers;
mod left_out;
mod local_items;
pub(crate) mod machine_local;
pub mod mutation;
mod package_agents;
pub(crate) mod package_dir;
mod package_tools;
mod path_rows;
pub mod plan;
pub(crate) mod recovery;
pub mod rewrite;
pub(crate) mod shared;
pub mod target;
pub mod types;
pub(crate) mod upgrades;
pub(crate) mod v3;
pub(crate) mod validate;

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::config::{Config, EffectiveConfig, LocalConfig, Settings};
use crate::diagnostic::{Diagnostic, DiagnosticCollector, ItemGroup, LossinessMode};
use crate::error::MarsError;
use crate::fs::FileLock;
use crate::layout::RootKind;
use crate::lock::{InstalledRecords, LockFile, Versions};
use crate::resolve::{ResolveOptions, ResolvedGraph};
use crate::source::GlobalCache;
use crate::sync::apply::ApplyResult;
pub use crate::sync::apply::SyncOptions;
use crate::sync::target::TargetState;
use crate::types::{MarsContext, SourceName};
use mars_schema::names::ItemName;

pub(crate) use crate::sync::finalize::finalize;
use crate::sync::halt::build_recovery_halt;
pub(crate) use crate::sync::halt::persist_pending_config_mutation;
pub use crate::sync::halt::{RecoveryBlocker, RecoveryHalt};
pub use crate::sync::mutation::{ConfigMutation, DependencyUpsertChange, LinkOnAdd};

#[derive(Debug)]
pub struct SyncReport {
    pub applied: ApplyResult,
    pub diagnostics: Vec<Diagnostic>,
    pub dependency_changes: Vec<DependencyUpsertChange>,
    /// Dependencies this run moved to another version or commit.
    pub dependency_moves: Vec<upgrades::VersionStep>,
    /// The files about what is installed that this run changed (in a dry run, would change), which a
    /// sync can do without installing anything: the lock files, `.mars/native-agents.json`,
    /// `.mars/ignore-rules.json`, `.mars/.gitignore` and git's `info/exclude`. Relative to the root.
    pub records_changed: Vec<String>,
    pub target_outcomes: Vec<crate::target_sync::TargetSyncOutcome>,
    pub dry_run: bool,
    /// The targets no config file names, whose Mars-installed content this run removed (in a
    /// dry run, would remove), and the `(target_root, dest_path)` of each output in them. Config
    /// entries and the canonical-store copies of per-target items are not listed.
    pub dropped_targets: Vec<String>,
    /// Dropped targets Mars could not finish removing: it keeps their records and retries.
    pub pending_targets: Vec<String>,
    pub dropped_outputs: Vec<(String, String)>,
    /// Native harness agent files written this run (in a dry run, to be written), as
    /// `(target_root, dest_path)`. Surfaced so native emission is not silent in the summary.
    pub native_emitted: Vec<(String, String, crate::lock::NativeOutputChange)>,
    /// Native harness agent outputs removed this run, as `(target_root, dest_path)`.
    /// Surfaced so prunes (withheld or no longer qualifying agents) are not reported as "up to date".
    pub native_removed: Vec<(String, String)>,
    /// Hook files this run wrote (or, in a dry run, would): generated files
    /// (`mars-<name>.hooks.ts`, a native hook written to a file target) and merged ones
    /// (`.codex/hooks.json`), also when only stale entries went, as `(target_root, dest_path)`.
    /// Surfaced because a sync that rewrites only these is not "already up to date".
    pub hook_files_rewritten: Vec<(String, String)>,
    /// Config files of keyed entries (`.mcp.json`, `.codex/config.toml`,
    /// `.agents/plugins.json`, ...) this run wrote or deleted, as `(target_root, file path,
    /// the kind of entry it holds)`. Surfaced for the same reason as `hook_files_rewritten`.
    pub config_files_changed: Vec<(String, String, crate::target::KeyedKind)>,
    /// Present when a recovery command persisted intent but stopped before
    /// materialization because at least one hook surface was unreadable.
    pub recovery_halt: Option<RecoveryHalt>,
    /// What this run wrote to `mars.toml` or `mars.local.toml` before it installed anything. A
    /// failed write leaves it there. A recovery halt lists its own (`RecoveryHalt::persisted`).
    pub config_saved: Vec<String>,
    pub engine_fallbacks: Vec<crate::resolve::EngineFallback>,
    /// The installed name of each package's `[package.primary] agent`. A package whose agent is
    /// filtered out, or whose name another package's has, is not listed.
    pub primary_agents: BTreeMap<SourceName, ItemName>,
    /// Targets this sync newly added to `mars.toml` (for `mars add`).
    pub links_added: Vec<String>,
    /// True when `links_added` came from app folders found in the project root rather than `--link`.
    pub links_found: bool,
    /// The sync was the user level's, which projects pick up on their own next sync.
    pub user_level: bool,
}

impl SyncReport {
    /// Whether the sync failed, as the command's exit code: 2 for a recovery halt, 3 for a write
    /// or removal that failed. JSON `ok` is this being 0, and a command prints what it did only
    /// then.
    pub fn exit_code(&self) -> i32 {
        if self.recovery_halt.is_some() {
            2
        } else {
            crate::diagnostic::exit_code(&self.diagnostics)
        }
    }

    /// Whether this run changed anything (in a dry run, would). An edited copy left in place is
    /// not a change.
    pub fn has_changes(&self) -> bool {
        !self.records_changed.is_empty() || self.changes_beyond_records()
    }

    /// Whether [`Self::has_changes`] is about more than [`Self::records_changed`].
    pub(crate) fn changes_beyond_records(&self) -> bool {
        self.applied.outcomes.iter().any(|outcome| {
            matches!(
                outcome.action,
                apply::ActionTaken::Installed
                    | apply::ActionTaken::Updated
                    | apply::ActionTaken::Repaired
                    | apply::ActionTaken::Removed
            )
        }) || self
            .target_outcomes
            .iter()
            .any(|target| target.items_synced > 0 || target.items_removed > 0)
            || !self.dropped_targets.is_empty()
            || !self.pending_targets.is_empty()
            || !self.native_emitted.is_empty()
            || !self.native_removed.is_empty()
            || !self.hook_files_rewritten.is_empty()
            || !self.config_files_changed.is_empty()
            || !self.dependency_moves.is_empty()
            || halt::has_version_changes(&self.dependency_changes)
    }
}

#[derive(Debug, Clone)]
pub struct SyncRequest {
    pub resolution: ResolutionMode,
    pub mutation: Option<ConfigMutation>,
    pub options: SyncOptions,
    /// Whether a recovery command may persist intent and halt when resolution
    /// finds a hook surface the compiler cannot read.
    pub recovery: RecoveryPolicy,
    pub lossiness_mode: LossinessMode,
}

/// Schema handling policy for content encountered during sync resolution.
///
/// Strict is the safe default: only commands whose purpose is to recover a
/// locked-out graph may opt into deferring materialization.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RecoveryPolicy {
    #[default]
    Strict,
    DeferOnUnreadable,
    /// Defer on unreadable sources and rebuild a corrupt lock in memory.
    ///
    /// The corrupt file remains untouched unless the full pipeline reaches
    /// finalization and replaces it with a rebuilt lock.
    Repair,
}

impl RecoveryPolicy {
    fn defers_on_unreadable(self) -> bool {
        matches!(self, Self::DeferOnUnreadable | Self::Repair)
    }
}

#[derive(Debug, Clone)]
pub enum ResolutionMode {
    Normal,
    Maximize {
        targets: HashSet<SourceName>,
        bump: bool,
    },
}

pub(crate) struct LoadedConfig {
    pub config: Config,
    pub local: LocalConfig,
    /// The mutation changed `mars.local.toml`, so persisting it writes that file too.
    pub local_changed: bool,
    pub effective: EffectiveConfig,
    pub old_lock: LockFile,
    /// The records that serve a target the config names but this sync does not manage (a retired
    /// one), merged back on write.
    pub carried: InstalledRecords,
    /// The records that serve a target no config file names: the sync removes what they record.
    pub dropped: InstalledRecords,
    pub shared: shared::Shared,
    /// What the lock records on each host dependency's row, by provider.
    pub hosts: BTreeMap<String, crate::provided::HostRecord>,
    /// The skills a host makes available here, which the skill-ref judge counts.
    pub host_skills: layers::HostSkills,
    /// Layers (`_user-`, `_provided-`) to resolve and select separately, then join after selection.
    pub extra_layers: Vec<layers::LayerGraph>,
    pub dependency_changes: Vec<DependencyUpsertChange>,
    /// Targets this mutation newly added to `mars.toml` (for `mars add`).
    pub links_added: Vec<String>,
    /// True when `links_added` came from app folders found in the project root rather than `--link`.
    pub links_found: bool,
    /// Covering ancestor `.gitignore` rules and shipped file lists loaded once from
    /// `.mars/ignore-rules.json` for this sync run.
    pub ignore_rules: crate::fs::ignore::InstalledIgnoreRules,
    /// The store's `.gitignore`, when it was missing: without it git shows all of `.mars/`.
    pub store_gitignore_missing: Option<std::path::PathBuf>,
    /// Intentional keepalive — holds the sync file lock for the duration of the pipeline. Dropping this field releases the lock. A dry run holds it only when `.mars/sync.lock` already exists, and never creates it: it mutates nothing the lock guards.
    #[allow(dead_code)]
    pub sync_lock: Option<FileLock>,
}

pub(crate) struct ResolvedState {
    pub loaded: LoadedConfig,
    pub graph: ResolvedGraph,
    /// The rows of `mars.lock` once this sync is done.
    pub versions: Versions,
    /// What `mars upgrade` reports as moved. Empty for any other command, which moves a
    /// dependency only because its own change asked for it.
    pub dependency_moves: Vec<upgrades::VersionStep>,
    /// Owns the ephemeral staging directory holding normalized package trees
    /// for this sync run. Dropping it removes the directory automatically.
    pub preparation: tempfile::TempDir,
}

pub(crate) struct TargetedState {
    pub resolved: ResolvedState,
    pub target: TargetState,
    /// What git and the exclude block said about this sync's paths, for `native_agents` listing checks.
    pub facts: machine_local::Facts,
}

pub(crate) struct PlannedState {
    pub targeted: TargetedState,
    pub plan: plan::SyncPlan,
}

pub(crate) struct AppliedState {
    pub planned: PlannedState,
    pub applied: ApplyResult,
    /// `.mars/` as the plan leaves it.
    pub store: apply::AppliedStore,
    /// The record of unfinished target writes, which every later removal and write adds to.
    pub pending: crate::target_sync::pending_targets::PendingTargets,
    /// Post-apply in-memory ignore rules carried into `target_sync` and published once in
    /// `finalize` alongside the lock.
    pub ignore_rules: crate::fs::ignore::InstalledIgnoreRules,
}

pub(crate) struct SyncedState {
    pub applied: AppliedState,
    pub target_outcomes: Vec<crate::target_sync::TargetSyncOutcome>,
    pub config_entries: BTreeMap<String, BTreeMap<String, crate::lock::ConfigEntryRecord>>,
    pub config_entry_outputs: Vec<crate::lock::CompiledNativeOutput>,
    pub rewritten_hook_files: Vec<(String, String)>,
    /// Keyed config files written or deleted this run, as `(target_root, file path, what it holds)`.
    pub config_files_changed: Vec<(String, String, crate::target::KeyedKind)>,
    pub removed_config_entry_outputs: Vec<(String, String)>,
    /// The managed targets' config files that are Mars's after this run.
    pub created_files: crate::lock::CreatedFiles,
    pub native: crate::compiler::NativeCompilation,
    pub native_removals: crate::compiler::NativeRemovals,
}

pub fn execute(ctx: &MarsContext, request: &SyncRequest) -> Result<SyncReport, MarsError> {
    validate_request(request)?;
    let mut diag = DiagnosticCollector::with_lossiness_mode(request.lossiness_mode);
    let ir = crate::reader::read(ctx, request, &mut diag, true)?;
    let unreadable_hook_surfaces = &ir.resolved.graph.unreadable_hook_surfaces;
    if request.recovery.defers_on_unreadable() && !unreadable_hook_surfaces.is_empty() {
        persist_pending_config_mutation(ctx, &ir.resolved.loaded, request)?;
        let recovery_halt = build_recovery_halt(&ir.resolved, unreadable_hook_surfaces, request);
        return Ok(SyncReport {
            applied: ApplyResult {
                outcomes: Vec::new(),
            },
            diagnostics: diag.drain(),
            dependency_changes: ir.resolved.loaded.dependency_changes,
            dependency_moves: Vec::new(),
            records_changed: Vec::new(),
            target_outcomes: Vec::new(),
            dry_run: request.options.dry_run,
            dropped_targets: Vec::new(),
            pending_targets: Vec::new(),
            dropped_outputs: Vec::new(),
            native_emitted: Vec::new(),
            native_removed: Vec::new(),
            hook_files_rewritten: Vec::new(),
            config_files_changed: Vec::new(),
            config_saved: Vec::new(),
            recovery_halt: Some(recovery_halt),
            engine_fallbacks: diag.take_engine_fallbacks(),
            primary_agents: BTreeMap::new(),
            links_added: ir.resolved.loaded.links_added,
            links_found: ir.resolved.loaded.links_found,
            user_level: ctx.layout.kind() == crate::layout::RootKind::User,
        });
    }
    crate::compiler::compile(ctx, ir, request, &mut diag)
}

/// Run the same preparation/compiler path while returning schema errors as
/// report data. Validation is dry-run only, so it never authorizes mutations.
pub(crate) fn execute_validation(
    ctx: &MarsContext,
    request: &SyncRequest,
) -> Result<SyncReport, MarsError> {
    validate_request(request)?;
    debug_assert!(request.options.dry_run);
    let mut diag = DiagnosticCollector::with_lossiness_mode(request.lossiness_mode).listing_held();
    let ir = crate::reader::read(ctx, request, &mut diag, false)?;
    crate::compiler::compile_reporting(ctx, ir, request, &mut diag)
}

pub(crate) fn load_config(
    ctx: &MarsContext,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
) -> Result<LoadedConfig, MarsError> {
    let layout = &ctx.layout;
    let mars_dir = layout.store();
    let store_gitignore_missing = layout.missing_store_gitignore();

    // A dry run is a preview: it must leave the project's files as it found
    // them. It never creates the lock file or runs cleanup sweeps. It still
    // takes the flock when a real sync already created it: recovery reads
    // `mars.lock` and the intent journal, and a publisher running between those
    // reads would show it a torn snapshot.
    let sync_lock = if request.options.dry_run {
        crate::fs::FileLock::acquire_existing(&mars_dir.join("sync.lock"))?
    } else {
        // The store's `.gitignore` (if missing), sync lock, and cleanup of
        // legacy staging or interrupted skill installs are the only project-state
        // touches allowed before preparation's diagnostic gate.
        let lock = layout.acquire_sync_lock()?;
        crate::platform::fs::cleanup_legacy_staging(mars_dir);
        if crate::platform::fs::recover_interrupted_skill_installs(mars_dir)? {
            diag.warn(
                "sync-recovered-skill-install",
                "reclaimed an interrupted skill install left staged under .mars/skills",
            );
        }
        Some(lock)
    };

    // The user level's folder is missing until its first write, and a relative
    // `../pkg` in the manifest this mutation writes resolves only through an existing folder.
    if request.mutation.is_some() && !request.options.dry_run {
        std::fs::create_dir_all(layout.root())
            .map_err(|error| MarsError::io("create directory", layout.root(), error))?;
    }
    let mut config = match crate::config::load(layout) {
        Ok(config) => config,
        Err(err) if mutation::is_config_not_found(&err) && request.mutation.is_some() => Config {
            settings: match layout.kind() {
                RootKind::Project => crate::config::new_project_settings(),
                RootKind::User => Settings::default(),
            },
            ..Config::default()
        },
        Err(err) => return Err(err),
    };
    let user = crate::config::load_user_config()?;
    let mut local = crate::config::load_local(layout)?;
    let local_before = local.clone();
    let resolved_links = match &request.mutation {
        Some(ConfigMutation::UpsertDependencies { link, .. }) => {
            mutation::resolve_add_links(link, &config, &local, layout)
        }
        _ => mutation::ResolvedAddLinks::default(),
    };
    let dependency_changes = if let Some(m) = &request.mutation {
        mutation::apply_mutation(&mut config, m, &resolved_links.directories)?
    } else {
        Vec::new()
    };
    if let Some(m) = &request.mutation {
        mutation::apply_local_mutation(
            &mut local,
            &config,
            &user,
            layout.root(),
            m,
            &resolved_links.directories,
        )?;
    }
    let local_changed = local != local_before;

    let (effective, config_diagnostics) =
        crate::config::merge_with_root(config.clone(), local.clone(), &user, layout.root())?;
    diag.extend(config_diagnostics);
    // The user level has no targets: what it installs reaches each project's apps at its sync.
    if let Some(ConfigMutation::UpsertDependencies { entries, .. }) = &request.mutation
        && layout.kind() == RootKind::Project
        && crate::config::targets::managed_targets(&effective.project.settings).is_empty()
    {
        mutation::hold_no_app(entries, diag);
    }
    diag.extend(
        crate::diagnostic::compatibility_preflight(
            effective.project.settings.min_mars_version.as_deref(),
        )
        .map_err(|message| crate::error::ConfigError::Invalid { message })?
        .into_iter()
        .collect(),
    );

    if request.options.ignore_requires_mars {
        diag.warn_advisory(
            "requires-mars-disabled",
            "`requires-mars` compatibility checks are disabled by --ignore-requires-mars",
        );
    }
    if request.options.ignore_requires_meridian {
        diag.warn_advisory(
            "requires-meridian-disabled",
            "`requires-meridian` compatibility checks are disabled by --ignore-requires-meridian",
        );
    }
    if let Some(package) = config.package.as_ref() {
        let options = to_resolve_options(&request.resolution, &request.options);
        crate::resolve::check_consumer_package_requirements(package, &options)?;
    }

    let on_corrupt = match request.recovery {
        RecoveryPolicy::Repair => crate::lock::OnCorrupt::Rebuild,
        RecoveryPolicy::Strict | RecoveryPolicy::DeferOnUnreadable => crate::lock::OnCorrupt::Fail,
    };
    let read = crate::lock::load_shared(layout, on_corrupt)?;
    let portable = shared::check(
        layout,
        &config,
        &read,
        request.options.force || request.recovery == RecoveryPolicy::Repair,
    )?;
    let mut old_lock = read.lock;
    diag.extend(read.diagnostics);
    let recovered = recovery::recover(layout, &mut old_lock.installed)?;
    if recovered > 0 && request.options.frozen {
        return Err(MarsError::FrozenViolation {
            message: "interrupted canonical writes require ownership recovery; run sync without --frozen first".into(),
        });
    }
    if recovered > 0 {
        diag.warn(
            "sync-recovered",
            format!(
                "recovered ownership of {recovered} canonical outputs from an interrupted sync"
            ),
        );
    }

    let managed = crate::config::targets::managed_targets(&effective.project.settings);
    // Loaded here, not in `merge_with_root`, which publish and the plugin build also call: the
    // user level's and a host's content belong to this machine's sync and to nothing it builds
    // or publishes.
    let layers = layers::load(
        layout,
        &old_lock.installed,
        request.options.host.as_ref(),
        diag,
    )?;
    let is_managed = |target: &str| managed.iter().any(|m| m == target);
    let named = crate::config::targets::named_targets(&config, &local);
    let is_named = |target: &str| named.contains(target);
    let (installed, unmanaged) = old_lock.installed.split_targets(is_managed);
    old_lock.installed = installed;
    let (carried, dropped) = unmanaged.split_targets(is_named);
    let shared = if portable {
        shared::Shared::Versions {
            written: read.versions_only,
        }
    } else {
        shared::Shared::Records(Box::new(v3::Shared::new(read.shared, is_managed, is_named)))
    };
    let host_skills =
        layers::HostSkills::new(layout, &old_lock.installed, request.options.host.as_ref());
    let ignore_rules = crate::fs::ignore::InstalledIgnoreRules::load(mars_dir);

    Ok(LoadedConfig {
        store_gitignore_missing,
        config,
        local,
        local_changed,
        effective,
        old_lock,
        carried,
        dropped,
        shared,
        hosts: layers.hosts,
        host_skills,
        extra_layers: layers.graphs,
        dependency_changes,
        links_added: resolved_links.added,
        links_found: resolved_links.found,
        ignore_rules,
        sync_lock,
    })
}

pub(crate) fn resolve_graph(
    ctx: &MarsContext,
    mut loaded: LoadedConfig,
    own_package: Option<mars_schema::selection::SelectionFacts>,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
) -> Result<ResolvedState, MarsError> {
    let cache = GlobalCache::new()?;
    let source_provider = crate::resolve::RealSourceProvider::new(&cache, ctx.layout.root());
    let source_overrides = loaded.local.source_overrides(ctx.layout.root());
    let preparation = crate::fs::temp_dir()?;
    let mut resolve_options = to_resolve_options(&request.resolution, &request.options)
        .with_source_overrides(source_overrides);
    resolve_options.own_package = own_package;
    let mut resolver =
        crate::resolve::Resolver::new(&source_provider, resolve_options.progress.as_deref());
    let shared::Project {
        mut graph,
        versions,
        basis,
    } = shared::resolve(
        &mut loaded,
        &mut resolver,
        &resolve_options,
        request,
        ctx.layout.root(),
        diag,
    )?;
    mutation::set_rename(&mut loaded, &mut graph, request)?;
    // Before the layers join: a sync moves the user level's packages as an upgrade does, so none
    // of them is kept. Resolving again costs nothing on the usual run, which moves nothing.
    let kept = match request.resolution {
        ResolutionMode::Maximize { .. } if request.options.dry_run => {
            let old = &loaded.old_lock.versions;
            let moves = upgrades::moved_dependencies(old, &versions, &basis.effective);
            Some(if moves.is_empty() {
                BTreeSet::new()
            } else {
                resolver.kept_by_sync(&basis.effective, &basis.locked, &basis.options)
            })
        }
        _ => None,
    };
    if let Some(ConfigMutation::SetOverride { source_name, .. }) = &request.mutation
        && !graph.nodes.contains_key(source_name)
    {
        return Err(MarsError::Source {
            source_name: source_name.to_string(),
            message: format!("dependency `{source_name}` not found in the resolved project graph"),
        });
    }
    for override_name in loaded.local.overrides.keys() {
        if !graph.nodes.contains_key(override_name) {
            diag.warn_advisory(
                "override-missing-dep",
                format!(
                    "override `{override_name}` references a dependency not in the resolved project graph"
                ),
            );
        }
    }

    for mut layer in std::mem::take(&mut loaded.extra_layers) {
        let layer_options = ResolveOptions {
            mode: layer.mode.clone(),
            source_overrides: std::mem::take(&mut layer.source_overrides),
            own_package: None,
            ..resolve_options.clone()
        };
        let layer_graph = resolver
            .resolve(
                &layer.effective,
                layer.lock.as_ref(),
                &layer_options,
                Some(layer.prefix),
                diag,
            )
            .map_err(|err| layer.frame_error(err))?;
        graph.join(layer_graph);
        for (name, dependency) in layer.effective.dependencies {
            let name = SourceName::from(crate::resolve::layer_name(
                Some(layer.prefix),
                name.as_str(),
            ));
            loaded.effective.dependencies.insert(name, dependency);
        }
    }

    let _ = crate::models::merged_model_aliases(&graph, &loaded.effective, diag);

    let mut dependency_moves = match request.resolution {
        ResolutionMode::Normal => Vec::new(),
        ResolutionMode::Maximize { .. } => {
            let old = &loaded.old_lock;
            let mut layers = crate::lock::dependency_rows(&graph, &loaded.hosts);
            layers.retain(|name, _| crate::layer::is_machine_local(name.as_ref()));
            let moved = |old, new| upgrades::moved_dependencies(old, new, &loaded.effective);
            let mut moves = moved(&old.versions, &versions);
            moves.extend(moved(&old.installed.layers, &layers));
            moves
        }
    };
    if let Some(kept) = kept {
        for step in &mut dependency_moves {
            step.optional = Some(kept.contains(&step.name));
        }
    }

    Ok(ResolvedState {
        loaded,
        graph,
        versions,
        dependency_moves,
        preparation,
    })
}

pub(crate) struct PreparedTarget {
    pub target: target::TargetState,
    pub rename_index: rewrite::RenameIndex,
    pub explicit_renames: Vec<target::ExplicitRename>,
}

/// One resolved target after selection, before renames apply.
///
/// A caller that prunes items (sync drops paths holding unmanaged content) must
/// do so before the rename pass, because renames rewrite references to the items
/// that survive.
pub(crate) struct BuiltTarget {
    pub target: target::TargetState,
    pub explicit_renames: Vec<target::ExplicitRename>,
}

/// Build one resolved graph target and settle everything that decides which
/// items survive.
///
/// `own` offers the items of a consumer whose own package is no graph node: sync's
/// project-local ones. A plugin build's root package is a node, so it offers none.
/// `local_source` names that own package, which wins every name.
///
/// A dependency hook whose `hook.toml` is invalid keeps what `old_lock` installed; a
/// build with no previous install passes `None` and keeps nothing.
pub(crate) fn build_target_state(
    graph: &crate::resolve::ResolvedGraph,
    effective: &EffectiveConfig,
    local_source: &SourceName,
    old_lock: Option<&crate::lock::InstalledRecords>,
    diag: &mut DiagnosticCollector,
    own: impl FnOnce(
        &mut target::Offered,
        &mut DiagnosticCollector,
    ) -> Result<
        Vec<(mars_schema::item::ItemKind, mars_schema::names::ItemName)>,
        MarsError,
    >,
) -> Result<BuiltTarget, MarsError> {
    let (mut target, explicit_renames, invalid_hooks) =
        target::build(graph, effective, local_source, diag, own)?;
    let managed_targets = crate::config::targets::managed_targets(&effective.project.settings);
    target.kept_hooks = kept_hooks::settle(
        graph,
        invalid_hooks,
        &target.items,
        old_lock,
        &managed_targets,
        diag,
    );
    Ok(BuiltTarget {
        target,
        explicit_renames,
    })
}

/// Skill refs are checked by each caller after this returns, with its own context: sync knows
/// what this machine installed and what the project's own package declares, a plugin build has
/// neither.
pub(crate) fn apply_target_renames(
    built: BuiltTarget,
    graph: &crate::resolve::ResolvedGraph,
    local_tools: &mars_schema::tool_rule_map::ToolRuleMap,
    diag: &mut DiagnosticCollector,
) -> Result<PreparedTarget, MarsError> {
    let BuiltTarget {
        mut target,
        explicit_renames,
    } = built;
    let rename_index = rewrite::RenameIndex::new(&explicit_renames, &target);
    rewrite::apply_renames(&mut target, &rename_index, diag)?;
    package_agents::fold(&mut target, graph, &rename_index);
    package_tools::fold(&mut target, graph, local_tools, diag);
    target.settle_copies(diag);

    Ok(PreparedTarget {
        target,
        rename_index,
        explicit_renames,
    })
}

pub(crate) fn build_target(
    ctx: &MarsContext,
    resolved: ResolvedState,
    local_items: Vec<crate::local_source::LocalDiscoveredItem>,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
) -> Result<TargetedState, MarsError> {
    let mars_dir = ctx.layout.store();
    let local_source = crate::types::SourceOrigin::LocalPackage.to_string().into();
    let facts = machine_local::Facts::load(&ctx.layout);
    let mut built = build_target_state(
        &resolved.graph,
        &resolved.loaded.effective,
        &local_source,
        Some(&resolved.loaded.old_lock.installed),
        diag,
        |offered, diag| {
            local_items::offer_local_items(ctx, &resolved, &local_items, request, offered, diag)
        },
    )?;

    // Prevent managed installs from overwriting unmanaged files. This runs over
    // every item, hook and MCP directories included, and before renames rewrite
    // references, so a pruned item is neither referenced nor installed. A pruned skill still
    // exists on disk, and the collision says why it is not Mars's: an agent that names it is
    // not also reported as missing it.
    let old_lock_index = crate::lock::LockIndex::new(&resolved.loaded.old_lock.installed);
    let mut held_back_skills = HashSet::new();
    for collision in target::check_unmanaged_collisions(
        mars_dir,
        &old_lock_index,
        &built.target,
        &resolved.loaded.ignore_rules,
        request.options.force,
    ) {
        let inside = format!("{}/", collision.path);
        if resolved
            .loaded
            .old_lock
            .installed
            .canonical_flat_items()
            .iter()
            .any(|(recorded, _)| recorded.as_str().starts_with(&inside))
        {
            // An older lock's item is in that folder, and this sync moves it out.
            diag.warn(
                "install-next-sync",
                format!(
                    "`{}` of `{}` is left out of this sync, because an item that moves out of that folder is still in it. Run `{}` again to install it",
                    collision.path,
                    crate::layer::source_label(&collision.source_name),
                    crate::layout::root_cmd("sync"),
                ),
            );
        } else if let Some(item) = built.target.items.get(&collision.path) {
            report_unmanaged_collision(mars_dir, item, diag);
        } else {
            report_unmanaged_collision_path(&collision.source_name, &collision.path, true, diag);
        }
        if let Some(pruned) = built.target.prune_collision(&collision.path)
            && pruned.id.kind == mars_schema::item::ItemKind::Skill
        {
            held_back_skills.insert(pruned.id.name.to_string());
        }
    }

    // The project's own package ships its `.mars-src/` agents; a project with no `[package]`
    // ships none.
    let no_tools = mars_schema::tool_rule_map::ToolRuleMap::default();
    let local_tools = resolved
        .loaded
        .config
        .package
        .as_ref()
        .map_or(&no_tools, |package| &package.tools);
    let PreparedTarget {
        target: target_state,
        explicit_renames: renames,
        ..
    } = apply_target_renames(built, &resolved.graph, local_tools, diag)?;

    validate::validate_skill_refs(
        &target_state,
        &resolved.graph,
        Some(&resolved.loaded.host_skills),
        &validate::OwnSource::new(
            &ctx.layout,
            resolved
                .loaded
                .config
                .package
                .as_ref()
                .map(|package| package.uses_providers.as_slice()),
        ),
        &held_back_skills,
        &validate::ConfigSkills {
            dependencies: &resolved.loaded.effective.dependencies,
            overlay: &|item| {
                let overlay =
                    (resolved.loaded.effective.project.agents).get(item.id.name.as_str())?;
                Some(&overlay.skills)
            },
            file: &|agent, skill| validate::skill_config_file(&resolved.loaded, agent, skill),
        },
        diag,
    );

    validate::report_skill_graph(
        &target_state,
        &resolved.graph,
        &ctx.layout.local_source(),
        diag,
    );
    validate::report_skill_links(&target_state, &resolved.graph, &local_items, diag);
    left_out::report(
        &target_state,
        &resolved.graph,
        &resolved.loaded.effective,
        diag,
    )?;

    let managed =
        crate::config::targets::managed_targets(&resolved.loaded.effective.project.settings);
    let copies: Vec<(&str, Option<&str>)> = managed
        .iter()
        .filter_map(|target| {
            Some((
                crate::target_sync::skill::skill_variant_key(target)?,
                Some(target.as_str()),
            ))
        })
        .collect();
    validate::report_skill_variants(&target_state, &resolved.graph, &copies, diag)?;

    validate::warn_misapplied_config_names(&renames, &target_state, &resolved.loaded, diag);

    Ok(TargetedState {
        resolved,
        target: target_state,
        facts,
    })
}

fn report_unmanaged_collision(
    mars_dir: &std::path::Path,
    item: &target::TargetItem,
    diag: &mut DiagnosticCollector,
) {
    // `--force` cannot replace a wrong-shaped destination (a directory where an agent file
    // goes), so name it only where it works.
    let force_works = !matches!(
        item.id.kind,
        mars_schema::item::ItemKind::Agent | mars_schema::item::ItemKind::Skill
    ) || local_items::force_adoptable_self_destination(
        &item.dest_path.resolve(mars_dir),
        mars_dir,
        item.id.kind,
    );
    report_unmanaged_collision_path(
        item.source_name.as_str(),
        &item.dest_path,
        force_works,
        diag,
    );
}

fn report_unmanaged_collision_path(
    source_name: &str,
    path: &crate::types::DestPath,
    force_works: bool,
    diag: &mut DiagnosticCollector,
) {
    let item = if force_works {
        format!("`{path}`")
    } else {
        format!("`{path}` (`--force` cannot replace it; remove it by hand)")
    };
    diag.warn_each(
        ItemGroup {
            code: "unmanaged-collision",
            subject: source_name,
            describe: describe_unmanaged_collisions,
        },
        item,
    );
}

fn describe_unignored_additions(
    dest_path: &str,
    additions: &[crate::fs::ignore::UnignoredAddition],
    changed_shipped: &[String],
) -> String {
    let format_code_list = |items: &[&str]| -> String {
        match items {
            [] => String::new(),
            [one] => format!("`{one}`"),
            [a, b] => format!("`{a}` and `{b}`"),
            [a, b, c] => format!("`{a}`, `{b}`, and `{c}`"),
            [a, b, c, rest @ ..] => {
                format!("`{a}`, `{b}`, `{c}`, and {} more", rest.len())
            }
        }
    };
    let paths: Vec<&str> = additions.iter().map(|a| a.path.as_str()).collect();
    let mut lines: Vec<&str> = Vec::new();
    for addition in additions {
        if !lines.contains(&addition.ignore_line.as_str()) {
            lines.push(addition.ignore_line.as_str());
        }
    }
    if changed_shipped.is_empty() {
        format!(
            "{} appeared in `{dest_path}`; add {} to the package's `.gitignore` to stop this \
             warning. Local content is preserved; run `{}` or `{}` to reset",
            format_code_list(&paths),
            format_code_list(&lines),
            crate::layout::root_cmd("sync --force"),
            crate::layout::root_cmd("repair"),
        )
    } else {
        let changed: Vec<&str> = changed_shipped.iter().map(String::as_str).collect();
        format!(
            "{} changed and {} appeared in `{dest_path}`; add {} to the package's `.gitignore` \
             for the new files. Local content is preserved; run `{}` or `{}` to reset",
            format_code_list(&changed),
            format_code_list(&paths),
            format_code_list(&lines),
            crate::layout::root_cmd("sync --force"),
            crate::layout::root_cmd("repair"),
        )
    }
}

fn describe_disk_divergence(_: &str, count: usize, names: &str) -> String {
    let plural = if count == 1 { "item" } else { "items" };
    format!(
        "{count} installed {plural} in `{}` diverged from what Mars installed: {names}. \
         Local content is preserved; run `{}` or `{}` to reset",
        crate::layout::store_label(),
        crate::layout::root_cmd("sync --force"),
        crate::layout::root_cmd("repair"),
    )
}

/// One line per source: the paths of a source that Mars did not install but found in `.mars/`.
/// They are the user's own copies, or files Mars wrote and lost track of (a lock that was
/// reset), and `--force` adopts the second kind.
fn describe_unmanaged_collisions(source: &str, count: usize, names: &str) -> String {
    let plural = if count == 1 { "path" } else { "paths" };
    let store = crate::layout::store_label();
    format!(
        "source `{source}` collides with {count} unmanaged {plural} in `{store}`: {names}. Existing \
         content is left untouched. If it is your own copy, move it out of `{store}` (what you \
         want to keep belongs in `.mars-src/`). If Mars wrote it and lost track of it, `{}` adopts \
         it, replacing every colliding path and local edits to managed items (saving the edits in \
         `{store}conflicts/`); preview with `{}`",
        crate::layout::root_cmd("sync --force"),
        crate::layout::root_cmd("sync --force --diff"),
    )
}

pub(crate) fn create_plan(
    ctx: &MarsContext,
    targeted: TargetedState,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
) -> Result<PlannedState, MarsError> {
    let mars_dir = ctx.layout.store();

    let sync_diff = diff::compute(
        mars_dir,
        &targeted.resolved.loaded.old_lock.installed,
        &targeted.target,
        &targeted.resolved.loaded.ignore_rules,
    )?;

    if !request.options.force {
        for entry in &sync_diff.items {
            if let diff::DiffEntry::LocalModified {
                target,
                additions,
                changed_shipped,
            } = entry
            {
                if !additions.is_empty() {
                    diag.warn(
                        "disk-lock-divergent",
                        describe_unignored_additions(
                            target.dest_path.as_str(),
                            additions,
                            changed_shipped,
                        ),
                    );
                } else {
                    diag.warn_each(
                        ItemGroup {
                            code: "disk-lock-divergent",
                            subject: ".mars",
                            describe: describe_disk_divergence,
                        },
                        format!("`{}`", target.dest_path),
                    );
                }
            }
        }
    }

    let sync_plan = plan::create(&sync_diff, &request.options);

    Ok(PlannedState {
        targeted,
        plan: sync_plan,
    })
}

pub(crate) fn check_frozen_gate(planned: &PlannedState) -> Result<(), MarsError> {
    let shared = &planned.targeted.resolved.loaded.shared;
    shared.check_frozen(planned)
}

pub(crate) fn apply_plan(
    ctx: &MarsContext,
    planned: PlannedState,
    request: &SyncRequest,
    saves: &crate::conflict_saves::ConflictSaves,
    diag: &mut DiagnosticCollector,
) -> Result<AppliedState, MarsError> {
    // Every edit this plan replaces or removes is saved before anything is written: a save that
    // fails stops the sync with the edit in place. A dry run only says so, when it previews.
    let saves_edits = !request.options.dry_run || request.options.preview_warnings;
    for action in planned.plan.actions.iter().filter(|_| saves_edits) {
        use crate::conflict_saves::Loss;
        let (dest_path, kind, loss) = match action {
            plan::PlannedAction::Overwrite {
                target,
                edited: true,
            } => (&target.dest_path, target.id.kind, Loss::Replaced),
            plan::PlannedAction::Remove {
                locked,
                edited: true,
            } => (&locked.dest_path, locked.kind, Loss::Removed),
            _ => continue,
        };
        let path = apply::installed_path(ctx.layout.store(), dest_path, kind);
        saves.save(
            crate::lock::CANONICAL_TARGET_ROOT,
            path.strip_prefix(ctx.layout.store()).unwrap_or(&path),
            &path,
            loss,
            diag,
        )?;
    }

    let store =
        apply::AppliedStore::new(ctx.layout.store(), &planned.plan, request.options.dry_run)?;
    let loaded = &planned.targeted.resolved.loaded;
    let mut pending = crate::target_sync::pending_targets::PendingTargets::load(&ctx.layout)?
        .for_run(request.options.dry_run);
    // What each target copy of a skill this plan replaces or removes was installed with,
    // recorded before `.mars` stops saying it.
    crate::target_sync::before_apply(
        &ctx.layout,
        &planned.plan,
        &[&loaded.old_lock.installed, &loaded.carried, &loaded.dropped],
        &loaded.ignore_rules,
        &mut pending,
    );
    pending.save(&ctx.layout)?;
    if !request.options.dry_run {
        recovery::prepare(
            &ctx.layout,
            &planned.plan,
            &planned.targeted.resolved.graph,
            &loaded.old_lock.installed,
        )?;
    }
    let applied = apply::execute(store.root(), &planned.plan)?;
    // Carry updated ignore rules in memory into `target_sync` (and dry-run previews); `finalize`
    // is the single writer to `.mars/ignore-rules.json` alongside `recovery::publish`.
    let mut ignore_rules = planned.targeted.resolved.loaded.ignore_rules.clone();
    for outcome in &applied.outcomes {
        let Some(incoming) = planned
            .targeted
            .target
            .items
            .get(&outcome.dest_path)
            .and_then(|item| item.ignore_meta.as_ref())
        else {
            continue;
        };
        let key = outcome.dest_path.as_str();
        match outcome.action {
            apply::ActionTaken::Installed
            | apply::ActionTaken::Updated
            | apply::ActionTaken::Repaired
            | apply::ActionTaken::Skipped => {
                ignore_rules.items.insert(key.to_owned(), incoming.clone());
            }
            apply::ActionTaken::Kept => {
                // Keep the recorded shipped-file manifest describing what sits on disk while
                // refreshing covering ancestor `.gitignore` layers from the current package.
                let updated = ignore_rules.get(key).map_or_else(
                    || incoming.clone(),
                    |old| old.with_refreshed_rules(incoming),
                );
                ignore_rules.items.insert(key.to_owned(), updated);
            }
            apply::ActionTaken::Removed => {}
        }
    }

    Ok(AppliedState {
        planned,
        applied,
        store,
        pending,
        ignore_rules,
    })
}

/// Lock is written regardless of target sync outcome.
pub(crate) fn sync_targets(
    ctx: &MarsContext,
    mut applied: AppliedState,
    request: &SyncRequest,
    native_agents_policy: crate::compiler::NativeAgentsPolicy,
    kept_loadable: &crate::compiler::skills::kept_loadable::KeptLoadable,
    saves: &crate::conflict_saves::ConflictSaves,
    diag: &mut DiagnosticCollector,
) -> SyncedState {
    // Only `--diff` and a real sync report on the files in the targets.
    let mut muted = DiagnosticCollector::new();
    let reports = !request.options.dry_run || request.options.preview_warnings;
    let diag = if reports { diag } else { &mut muted };
    let targets = crate::config::targets::managed_targets(
        &applied
            .planned
            .targeted
            .resolved
            .loaded
            .effective
            .project
            .settings,
    );
    let target_outcomes = crate::compiler::sync_targets_under_policy(
        &ctx.layout,
        &targets,
        &applied.applied.outcomes,
        &native_agents_policy,
        &applied.planned.targeted.resolved.loaded.old_lock.installed,
        &applied.store,
        &applied.ignore_rules,
        request.options.force,
        request.options.dry_run,
        saves,
        kept_loadable,
        &mut applied.pending,
        diag,
    );

    SyncedState {
        applied,
        target_outcomes,
        config_entries: BTreeMap::new(),
        config_entry_outputs: Vec::new(),
        rewritten_hook_files: Vec::new(),
        config_files_changed: Vec::new(),
        removed_config_entry_outputs: Vec::new(),
        created_files: Default::default(),
        native: Default::default(),
        native_removals: Default::default(),
    }
}

fn validate_request(request: &SyncRequest) -> Result<(), MarsError> {
    if request.options.frozen && matches!(request.resolution, ResolutionMode::Maximize { .. }) {
        return Err(MarsError::InvalidRequest {
            message:
                "cannot use --frozen with upgrade (frozen locks versions; upgrade maximizes them)"
                    .to_string(),
        });
    }

    if request.options.frozen && request.mutation.is_some() {
        return Err(MarsError::InvalidRequest {
            message:
                "cannot modify config in --frozen mode (config change would require lock update)"
                    .to_string(),
        });
    }

    Ok(())
}

/// An upgrade names any dependency in the resolved graph, direct or required by another one.
fn validate_targets(resolution: &ResolutionMode, versions: &Versions) -> Result<(), MarsError> {
    if let ResolutionMode::Maximize { targets, .. } = resolution {
        for name in targets {
            if !versions.contains_key(name) {
                return Err(mutation::dependency_not_found(
                    versions.keys(),
                    name,
                    "the resolved project graph",
                ));
            }
        }
    }

    Ok(())
}

fn to_resolve_options(mode: &ResolutionMode, options: &SyncOptions) -> ResolveOptions {
    let mut resolve_options = if options.frozen {
        ResolveOptions::frozen()
    } else {
        match mode {
            ResolutionMode::Normal => ResolveOptions::sync(),
            ResolutionMode::Maximize { targets, bump } => {
                ResolveOptions::upgrade(targets.clone(), *bump)
            }
        }
    };
    resolve_options.ignore_requires_mars = options.ignore_requires_mars;
    resolve_options.ignore_requires_meridian = options.ignore_requires_meridian;
    resolve_options.progress = options.progress.clone();
    resolve_options
}

/// `mars upgrade --bump`: write each version it moved to into `mars.toml`'s entry.
fn bump(
    loaded: &mut LoadedConfig,
    versions: &Versions,
    mode: &ResolutionMode,
) -> Result<(), MarsError> {
    let entries = planned_bump_entries(&loaded.config, versions, mode);
    if !entries.is_empty() {
        let changes = mutation::apply_mutation(
            &mut loaded.config,
            &ConfigMutation::UpsertDependencies {
                entries,
                link: LinkOnAdd::None,
            },
            &[],
        )?;
        loaded.dependency_changes.extend(changes);
    }
    Ok(())
}

fn planned_bump_entries(
    config: &Config,
    versions: &Versions,
    mode: &ResolutionMode,
) -> Vec<(SourceName, mars_schema::dependency::Entry)> {
    let ResolutionMode::Maximize {
        targets,
        bump: true,
    } = mode
    else {
        return Vec::new();
    };

    config
        .dependencies
        .iter()
        .filter_map(|(name, entry)| {
            if !targets.is_empty() && !targets.contains(name) {
                return None;
            }
            entry.url.as_ref()?;
            let resolved_tag = versions.get(name)?.version.as_ref()?;
            let resolved_version = mars_schema::version::parse_tag(resolved_tag)?;
            if !constraint_needs_bump(entry.version.as_deref(), &resolved_version) {
                return None;
            }
            if entry.version.as_deref() == Some(resolved_tag.as_str()) {
                return None;
            }
            let (mut bumped, _) = mars_schema::dependency::Entry::read(
                name.as_ref(),
                entry.clone(),
                mars_schema::dependency::Strictness::Consumer,
            )
            .ok()?;
            bumped.version = Some(resolved_tag.clone());
            Some((name.clone(), bumped))
        })
        .collect()
}

fn constraint_needs_bump(current: Option<&str>, resolved: &semver::Version) -> bool {
    let constraint = mars_schema::version::parse_constraint(current);
    !mars_schema::version::allows(&[("", &constraint)], resolved, &Default::default())
}

#[cfg(test)]
mod tests;
