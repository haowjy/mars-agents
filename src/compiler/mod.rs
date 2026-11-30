/// Selective native agent emission via `settings.meridian.agent_copy`.
pub mod agent_copy;
/// Compiler stage — target building, diff, plan, apply, lock finalization.
///
/// `compile()` is the second half of the sync pipeline. It consumes a
/// [`crate::model::ReaderIr`] (all source-level facts) and produces a
/// [`crate::sync::SyncReport`] by assigning dest paths, computing diffs,
/// writing files, syncing managed targets, and persisting the lock.
/// Agent-profile schema parser, routing prepass, and per-target lowering.
pub mod agents;
pub mod config_entries;
pub(crate) mod effective_tools;
/// Typed native harness descriptor table shared by compiler lowering lanes.
pub mod hooks;
/// Hook compiler lane: native event discovery, validation, and ordering.
pub(crate) mod lossiness;
pub(crate) mod lossiness_preview;
pub(crate) mod lowering;
/// MCP server compiler lane: discovery, env-ref validation, collision detection.
pub mod mcp;
pub(crate) mod native_agent_manifest;
mod native_agents;
/// Skill frontmatter compiler lane: universal schema parsing and native lowering.
pub mod skills;
pub(crate) mod tool_notices;
/// Skill variant layout validation, indexing, and projection helpers.
pub mod variants;

/// Say that an item's `visibility` is not `local` or `exported`; it is read as `local`.
pub(crate) fn warn_unknown_visibility(
    unknown: &str,
    item_kind: &str,
    item_name: &str,
    source_name: &str,
    diag: &mut DiagnosticCollector,
) {
    diag.warn_advisory(
        "unknown-visibility",
        format!(
            "{item_kind} `{item_name}` from source `{source_name}` has unknown \
             visibility `{unknown}`; treating it as `local`",
            source_name = crate::layer::source_label(source_name),
        ),
    );
}

pub use native_agent_manifest::persist_lock_then_native_agent_manifest;
pub use native_agents::native_agent_orphan_preserve_paths;
pub(crate) use native_agents::{
    NativeRemovals, ToolConfig, effective_native_profile, installed_agent_tools,
};

use crate::config::AgentEmission;
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::model::ReaderIr;
use crate::sync::{
    SyncReport, SyncRequest,
    apply::{ActionOutcome, ActionTaken},
    apply_plan, build_target, check_frozen_gate, create_plan, finalize, sync_targets,
};
use crate::types::MarsContext;

/// Run the compiler stage: `ReaderIr` → target state → plan → apply → `SyncReport`.
pub fn compile(
    ctx: &MarsContext,
    ir: ReaderIr,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
) -> Result<SyncReport, MarsError> {
    compile_inner(ctx, ir, request, diag, true)
}

pub(crate) fn compile_reporting(
    ctx: &MarsContext,
    ir: ReaderIr,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
) -> Result<SyncReport, MarsError> {
    compile_inner(ctx, ir, request, diag, false)
}

fn compile_inner(
    ctx: &MarsContext,
    ir: ReaderIr,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
    enforce_diagnostic_gate: bool,
) -> Result<SyncReport, MarsError> {
    let refresh = crate::models::resolve_models_refresh_control(
        request.options.refresh_models,
        request.options.no_refresh_models,
    )?;
    let mut targeted = build_target(ctx, ir.resolved, ir.local_items, request, diag)?;

    if enforce_diagnostic_gate {
        diag.fail_on_errors()?;
    }
    // Hook schemas and native allowlists are resolved before any mutation.
    let rendered_hooks = config_entries::render::preflight_config_entries(ctx, &targeted, diag)?;

    if enforce_diagnostic_gate {
        diag.fail_on_errors()?;
    }
    // What this machine's content may write is decided here, before the plan: a withheld entry's
    // item is not planned either.
    let exclude = {
        let loaded = &targeted.resolved.loaded;
        crate::sync::machine_local::decide(
            &ctx.layout,
            &targeted.facts,
            &mut targeted.target,
            &rendered_hooks,
            &crate::config::targets::managed_targets(&loaded.effective.settings),
            &crate::config::targets::project_targets(&loaded.config),
            targeted
                .resolved
                .graph
                .nodes
                .keys()
                .map(|source| source.as_str()),
            &loaded.old_lock,
            diag,
        )
    };
    let planned = create_plan(ctx, targeted, request, diag)?;

    // Frozen gate: no pending changes allowed.
    if request.options.frozen {
        check_frozen_gate(&planned)?;
    }

    if !request.options.dry_run {
        crate::sync::exclude::protect(&ctx.layout, exclude)?;
    }
    let mut applied = apply_plan(ctx, planned, request)?;
    if !request.options.dry_run {
        let pending = applied
            .planned
            .targeted
            .resolved
            .preparation
            .path()
            .to_path_buf();
        let published = ctx.layout.store().join("staging");
        crate::platform::fs::publish_staging_generation(&pending, ctx.layout.store())?;
        applied
            .planned
            .targeted
            .target
            .rebase_source_root(&pending, &published);
        for node in applied.planned.targeted.resolved.graph.nodes.values_mut() {
            if let Ok(relative) = node.rooted_ref.package_root.strip_prefix(&pending) {
                node.rooted_ref.package_root = published.join(relative);
            }
        }
    }

    // Scan native agent surfaces once; reconcile and compile after target sync.
    let effective_settings = &applied.planned.targeted.resolved.loaded.effective.settings;
    let agent_copy_spec = agent_copy::build_agent_copy_spec(
        effective_settings,
        &crate::config::targets::managed_targets(effective_settings),
        diag,
    );
    let agent_surface_policy = agent_surface_policy(
        effective_settings.agent_emission.as_ref(),
        agent_copy_spec.as_ref(),
        ctx.meridian.as_ref(),
    );
    let configured_emit_harnesses =
        crate::config::targets::configured_emit_harnesses(effective_settings);
    let mars_dir = ctx.layout.store();
    let catalog_providers = effective_settings
        .catalog_providers
        .clone()
        .unwrap_or_else(crate::models::default_catalog_providers);
    // The catalog is settled here, before any model or effort is resolved against it: a refresh
    // after the agents are written would leave them lowered against the catalog it replaced.
    let models_cache = if request.options.dry_run {
        crate::models::read_cache(mars_dir, &catalog_providers).unwrap_or_default()
    } else {
        refreshed_models_cache(
            mars_dir,
            effective_settings.models_cache_ttl_hours(),
            refresh.catalog_mode,
            &catalog_providers,
            diag,
        )
    };
    let model_aliases =
        native_agents::merged_model_aliases_for_native_agents(&applied.planned.targeted.resolved);
    let effective = &applied.planned.targeted.resolved.loaded.effective;
    let mut native_model_router = native_agents::NativeModelRoutingRuntime::collect(
        &model_aliases,
        &models_cache,
        crate::config::EffectiveProjectConfig::for_native(
            effective.settings.clone(),
            effective.list_sources.clone(),
            effective.agents.clone(),
            effective.agent_lists.clone(),
        ),
    );
    let mars_agent_scan = native_agents::scan_mars_agents(mars_dir, diag);
    let agent_lists = agent_lists(&mars_agent_scan, &effective.agents, &native_model_router);
    warn_aliases_outside_catalog_providers(
        effective_settings,
        &applied
            .planned
            .targeted
            .resolved
            .loaded
            .effective
            .list_sources,
        &agent_lists,
        &model_aliases,
        &models_cache,
        diag,
    );
    warn_unknown_model_names(&agent_lists, &model_aliases, &models_cache, diag);
    warn_lists_left_without_default(&agent_lists, diag);
    // Nothing is lost: the stale-cache line already says the catalog is refreshing, so this
    // is not repeated beside it.
    if mars_agent_scan.has_agents()
        && models_cache.reasoning_data_missing()
        && !diag.has_code("models-cache-refresh")
    {
        diag.info(
            "models-reasoning-missing",
            "the models catalog has no reasoning data yet, so Agent efforts are written as given, \
             without checking the model; it fills in at the next successful refresh",
        );
    }

    // Install canonical content before emitting config that refers to it.
    let mut synced = sync_targets(ctx, applied, request, agent_surface_policy.clone(), diag);
    let old_lock = &synced.applied.planned.targeted.resolved.loaded.old_lock;
    let outcomes = &synced.applied.applied.outcomes;
    let mut ownership_lock = crate::lock::ownership_lock_for_native_emission(
        old_lock,
        outcomes,
        &synced.target_outcomes,
    );

    // Post-target-sync MCP and hook config-entry compilation. Merge-mode hook
    // bindings are emitted only after their directories are installed.
    let config_entry_compilation = config_entries::compile_config_entries(
        ctx,
        &synced.applied,
        &mut ownership_lock,
        &synced.target_outcomes,
        &rendered_hooks,
        request.options.dry_run,
        request.options.force,
        request.options.preview_warnings,
        diag,
    );
    synced.config_entries = config_entry_compilation.records;
    synced.config_entry_outputs = config_entry_compilation.emitted_outputs;
    synced.rewritten_hook_files = config_entry_compilation.rewritten_outputs;
    synced.config_files_changed = config_entry_compilation.config_files_changed;
    synced.removed_config_entry_outputs = config_entry_compilation.removed_outputs;

    let loaded = &synced.applied.planned.targeted.resolved.loaded;
    let native_ownership_lock = if request.options.dry_run {
        old_lock
    } else {
        &ownership_lock
    };
    let native_reconcile_ctx = native_agents::NativeAgentReconcileCtx {
        layout: &ctx.layout,
        old_lock,
        dry_run: request.options.dry_run,
    };
    let native_compile_ctx = native_agents::NativeAgentCompileCtx {
        layout: &ctx.layout,
        old_lock: native_ownership_lock,
        configured_emit_harnesses: &configured_emit_harnesses,
        options: native_agents::NativeAgentSurfaceCompileOptions {
            force: request.options.force,
            dry_run: request.options.dry_run,
            preview_warnings: request.options.preview_warnings,
        },
    };
    (synced.compiled_native_outputs, synced.native_removals) =
        native_agents::run_native_agent_post_sync_lifecycle(
            &native_reconcile_ctx,
            &agent_surface_policy,
            &mars_agent_scan,
            native_agents::ToolConfig {
                agent_overlays: &loaded.effective.agents,
                project_tools: &loaded.effective.settings.tools,
            },
            &native_compile_ctx,
            &mut native_model_router,
            diag,
        );

    finalize(ctx, synced, request, diag)
}

/// What happens to agent artifacts on target surfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSurfacePolicy {
    /// What applies to canonical agent copies and to the native agents of harnesses whose
    /// agents Meridian delivers ([`Self::delivered_by_meridian`]).
    pub delivered: AgentSurfaceMode,
    /// `agent_emission = "never"` is set. It withholds the native agents of delivered harnesses
    /// only: any other harness is run by hand and has no other source for its agents, so it
    /// always gets them.
    pub emission_never: bool,
    /// Harnesses Meridian does not launch but delivers agents for (`MERIDIAN_DELIVERS_AGENTS`).
    delivers_unlaunched: Vec<mars_schema::HarnessId>,
}

impl AgentSurfacePolicy {
    /// Whether Meridian gives `harness` its agents, so `delivered` decides its native agent
    /// files: a harness Meridian launches, or one it named in `MERIDIAN_DELIVERS_AGENTS`.
    /// Only agent emission asks this; what a target takes from a host and routing still go by
    /// `launched_by_meridian`.
    pub fn delivered_by_meridian(&self, harness: mars_schema::HarnessId) -> bool {
        crate::harness::registry::launched_by_meridian(harness)
            || self.delivers_unlaunched.contains(&harness)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentSurfaceMode {
    /// Emit lowered native agents and copy canonical agents to managed targets.
    EmitAll,
    /// Emit only agents whose model resolves to configured harnesses.
    EmitSelective(agent_copy::AgentCopySpec),
    /// Suppress all agent artifacts on target surfaces.
    SuppressAll,
}

pub fn agent_surface_policy(
    agent_emission: Option<&AgentEmission>,
    agent_copy: Option<&agent_copy::AgentCopySpec>,
    meridian: Option<&crate::types::MeridianManaged>,
) -> AgentSurfacePolicy {
    let under_meridian = || match agent_copy {
        Some(spec) if !spec.harnesses.is_empty() => AgentSurfaceMode::EmitSelective(spec.clone()),
        _ => AgentSurfaceMode::SuppressAll,
    };
    let emission = agent_emission.unwrap_or(&AgentEmission::Auto);
    let delivered = match emission {
        AgentEmission::Always => AgentSurfaceMode::EmitAll,
        AgentEmission::Auto if meridian.is_none() => AgentSurfaceMode::EmitAll,
        AgentEmission::Auto | AgentEmission::Never => under_meridian(),
    };
    AgentSurfacePolicy {
        delivered,
        emission_never: *emission == AgentEmission::Never,
        delivers_unlaunched: meridian
            .map(|meridian| meridian.delivers_agents.clone())
            .unwrap_or_default(),
    }
}

/// Convert agent outcomes into removals so target sync removes canonical agent
/// surfaces under `SuppressAll`.
pub fn suppress_agent_outcomes(outcomes: &[ActionOutcome]) -> Vec<ActionOutcome> {
    outcomes
        .iter()
        .cloned()
        .map(|mut outcome| {
            if outcome.item_id.kind == mars_schema::item::ItemKind::Agent {
                outcome.action = ActionTaken::Removed;
            }
            outcome
        })
        .collect()
}

/// Drop agent outcomes from target sync under `EmitSelective`.
///
/// Native agent surfaces are owned by reconcile + selective compile, not target
/// sync. Skipped outcomes are unsafe here because target sync may copy canonical
/// agents when the destination is missing.
pub fn omit_agent_outcomes(outcomes: &[ActionOutcome]) -> Vec<ActionOutcome> {
    outcomes
        .iter()
        .filter(|outcome| outcome.item_id.kind != mars_schema::item::ItemKind::Agent)
        .cloned()
        .collect()
}

/// Target-sync `targets` from `outcomes` under `policy`: the one place that decides which
/// outcomes target sync sees and which lock-recorded files its orphan pass must leave alone
/// (hook-generated files, native agents that reconcile owns). Sync and `link` both call it.
///
/// A host's provided skills join `outcomes` here, after the policy filter, so sync and `link`
/// project them the same way; they come back for the caller to record in the lock.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_targets_under_policy(
    layout: &crate::layout::Layout,
    targets: &[String],
    outcomes: &[ActionOutcome],
    provided: &crate::provided::ProvidedNames,
    policy: &AgentSurfacePolicy,
    old_lock: &crate::lock::LockFile,
    force: bool,
    diag: &mut DiagnosticCollector,
) -> (
    Vec<crate::target_sync::TargetSyncOutcome>,
    Vec<ActionOutcome>,
) {
    // A package or the project holding a provided skill's name wins it: one key, one outcome.
    let taken = outcomes
        .iter()
        .filter(|outcome| outcome.item_id.kind == mars_schema::item::ItemKind::Skill)
        .map(|outcome| outcome.item_id.name.to_string())
        .collect();
    let provided_skills =
        crate::provided::skill_outcomes(provided, layout.store(), &taken, targets, diag);
    let mut preserve = config_entries::file_hooks::file_hook_output_preserve_paths(old_lock);
    for (target, paths) in native_agent_orphan_preserve_paths(old_lock, targets) {
        preserve.entry(target).or_default().extend(paths);
    }
    let ctx = crate::target_sync::TargetSyncContext {
        old_lock,
        force,
        orphan_preserve_paths: (!preserve.is_empty()).then_some(&preserve),
    };
    let target_outcomes = targets
        .iter()
        .flat_map(|target| {
            let mut outcomes = agent_outcomes_for_target(policy, target, outcomes);
            outcomes.extend(provided_skills.iter().cloned());
            crate::target_sync::sync_managed_targets(
                layout,
                std::slice::from_ref(target),
                &outcomes,
                &ctx,
                diag,
            )
        })
        .collect();
    (target_outcomes, provided_skills)
}

/// The outcomes target sync sees for `target`. Native agent files of a harness that policy
/// emits for belong to native compile, so a removal planned here would be rewritten by it on
/// every sync.
fn agent_outcomes_for_target(
    policy: &AgentSurfacePolicy,
    target: &str,
    outcomes: &[ActionOutcome],
) -> Vec<ActionOutcome> {
    let native_emits = crate::harness::registry::harness_for_target(target)
        .is_some_and(|harness| !policy.delivered_by_meridian(harness));
    match &policy.delivered {
        AgentSurfaceMode::SuppressAll if !native_emits => suppress_agent_outcomes(outcomes),
        AgentSurfaceMode::SuppressAll | AgentSurfaceMode::EmitSelective(_) => {
            omit_agent_outcomes(outcomes)
        }
        AgentSurfaceMode::EmitAll => outcomes.to_vec(),
    }
}

/// Each agent's list of models, as native emission builds it: the scan holds the profiles, and
/// the configured `[agents.<name>]` overlays are applied here.
fn agent_lists<'a>(
    scan: &'a native_agents::MarsAgentScan,
    overlays: &indexmap::IndexMap<String, crate::config::AgentOverlay>,
    router: &native_agents::NativeModelRoutingRuntime<'_>,
) -> Vec<(&'a str, crate::build::policy::ModelList)> {
    scan.agents()
        .iter()
        .map(|agent| {
            let list = router.model_list(native_agents::AgentRef {
                name: &agent.agent_name,
                profile: &agent.profile,
                overlay: overlays.get(&agent.agent_name),
            });
            (agent.agent_name.as_str(), list)
        })
        .collect()
}

/// Warns once per alias that an agent's list names and a set `catalog_providers` leaves out.
fn warn_aliases_outside_catalog_providers(
    settings: &crate::config::Settings,
    list_sources: &crate::config::ListSources,
    lists: &[(&str, crate::build::policy::ModelList)],
    aliases: &indexmap::IndexMap<String, crate::models::ModelAlias>,
    cache: &crate::models::ModelsCache,
    diag: &mut DiagnosticCollector,
) {
    let limits = crate::build::policy::Limits::new(settings, list_sources);
    for (alias, outside, agent) in limits.aliases_outside(
        lists.iter().map(|(name, list)| (*name, list)),
        aliases,
        cache,
    ) {
        diag.warn(
            "alias-outside-catalog-providers",
            format!(
                "model alias `{alias}` is on {}, which {} leaves out; agent `{agent}` lists it, so it is passed over when chosen for you; it runs when asked for, or when nothing else can",
                outside.outside.as_deref().unwrap_or_default(),
                match &outside.file {
                    Some(file) => format!("catalog_providers ({file})"),
                    None => "catalog_providers".to_string(),
                }
            ),
        );
    }
}

/// Warns once per name that an agent's list holds and that is neither an alias nor a model the
/// catalog lists: a typo that the walk would otherwise pass over without a word.
fn warn_unknown_model_names(
    lists: &[(&str, crate::build::policy::ModelList)],
    aliases: &indexmap::IndexMap<String, crate::models::ModelAlias>,
    cache: &crate::models::ModelsCache,
    diag: &mut DiagnosticCollector,
) {
    let mut warned = std::collections::HashSet::new();
    for (agent, list) in lists {
        for entry in list.entries() {
            if crate::models::names_no_model(&entry.token, aliases, cache)
                && warned.insert((*agent, entry.token.as_str()))
            {
                diag.warn(
                    "unknown-model",
                    format!(
                        "agent `{agent}` lists `{}`: {}",
                        entry.token,
                        crate::models::no_such_model(&entry.token)
                    ),
                );
            }
        }
    }
}

/// Warns of an agent whose layers left every model of its list on request: it had a default and
/// now runs whatever its harness picks.
fn warn_lists_left_without_default(
    lists: &[(&str, crate::build::policy::ModelList)],
    diag: &mut DiagnosticCollector,
) {
    for (agent, list) in lists {
        if list.lost_default() {
            diag.warn(
                "models.no-default",
                format!(
                    "agent `{agent}`: every model in its list is on request (`no-fallback`), so it \
                     has no default and runs the harness's own model; make one a backup, or set \
                     `[agents.{agent}] model`"
                ),
            );
        }
    }
}

/// The models catalog, refreshed per `mode`, with the refresh's warning on `diag`.
fn refreshed_models_cache(
    mars_dir: &std::path::Path,
    ttl_hours: u32,
    mode: crate::models::RefreshMode,
    providers: &[String],
    diag: &mut DiagnosticCollector,
) -> crate::models::ModelsCache {
    match crate::models::ensure_fresh_with_catalog_providers(mars_dir, ttl_hours, mode, providers) {
        Ok((cache, outcome)) => {
            diag.extend(
                crate::models::refresh_diagnostic(&outcome)
                    .into_iter()
                    .collect(),
            );
            cache
        }
        Err(err) => {
            diag.warn_advisory(
                "models-cache-refresh",
                format!(
                    "failed to refresh models cache: {err}; Efforts are written as given, without checking the model."
                ),
            );
            crate::models::ModelsCache::default()
        }
    }
}
