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
pub(crate) mod native_agents;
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
pub(crate) use native_agents::{NativeRemovals, effective_native_profile, installed_agent_tools};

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
    if !request.options.dry_run {
        crate::provided::cleanup_legacy_provided(&ctx.layout, &ir.resolved.loaded.old_lock, diag)?;
    }
    let adopted_target_paths = ir.adopted_target_paths;
    let native_agents_policy = native_agents_policy(
        &ir.resolved.loaded.effective.project,
        ctx.meridian.as_ref(),
        diag,
    );

    let targeted = build_target(ctx, ir.resolved, ir.local_items, request, diag)?;

    if enforce_diagnostic_gate {
        diag.fail_on_errors()?;
    }
    // Hook schemas and native allowlists are resolved before any mutation.
    let rendered_hooks = config_entries::render::preflight_config_entries(ctx, &targeted, diag)?;

    if enforce_diagnostic_gate {
        diag.fail_on_errors()?;
    }
    let planned = create_plan(ctx, targeted, request, diag)?;

    // Frozen gate: no pending changes allowed.
    if request.options.frozen {
        check_frozen_gate(&planned)?;
    }

    let saves = crate::conflict_saves::ConflictSaves::new(&ctx.layout, request.options.dry_run);
    let applied = apply_plan(ctx, planned, request, &saves, diag)?;

    // Scan native agent surfaces once; reconcile and compile after target sync.
    let effective_project = &applied.planned.targeted.resolved.loaded.effective.project;
    let effective_settings = &effective_project.settings;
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
        if matches!(
            refresh.catalog_mode,
            crate::models::RefreshMode::Synchronous | crate::models::RefreshMode::Force
        ) && !crate::models::is_mars_offline()
            && let Some(progress) = &request.options.progress
        {
            progress.status("Refreshing model catalog...");
        }
        refreshed_models_cache(
            mars_dir,
            effective_settings.models_cache_ttl_hours(),
            refresh.catalog_mode,
            &catalog_providers,
            diag,
        )
    };
    let (model_aliases, dependency_model_aliases) =
        native_agents::model_aliases_for_native_agents(&applied.planned.targeted.resolved);
    let disabled = crate::models::disabled::DisabledModels::new(
        &effective_project.disabled_model_sources,
        &models_cache.catalog,
        &dependency_model_aliases,
    );
    for warning in disabled.unknown_entries() {
        diag.warn("disabled-models-unknown", warning);
    }
    let mut native_model_router = native_agents::NativeModelRoutingRuntime::collect(
        &model_aliases,
        &dependency_model_aliases,
        &models_cache,
        effective_project.clone(),
    );
    let mars_agent_scan = native_agents::scan_mars_agents(mars_dir, diag);
    // A harness whose one provider is disabled runs a disabled model whatever the file says.
    let mut configured_emit_harnesses =
        crate::config::targets::configured_emit_harnesses(effective_settings);
    configured_emit_harnesses.retain(|harness| {
        let by = disabled.of_route(*harness, None, "");
        let (every, routed) = native_agents_policy.partition_harnesses(&[*harness]);
        if !by.is_empty() && mars_agent_scan.has_agents() && every.len() + routed.len() > 0 {
            diag.warn(
                "native-agents-disabled",
                format!(
                    "no agents written to {}: {}",
                    harness.target_dir(),
                    crate::models::disabled::message(harness.display_name(), &by)
                ),
            );
        }
        by.is_empty()
    });
    let agent_lists = agent_lists(&mars_agent_scan, &native_model_router);
    for (agent, list) in &agent_lists {
        warn_unknown_models(agent, list, &model_aliases, &models_cache, "", diag);
    }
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

    // Plan native agent emissions once before target sync: both `KeptLoadable` and the
    // post-sync lifecycle read this plan, so each Agent is routed once per sync.
    let loaded = &applied.planned.targeted.resolved.loaded;
    let mut ownership_lock = loaded.old_lock.clone();
    crate::lock::apply_apply_outcomes_to_lock(
        &mut ownership_lock,
        &loaded.old_lock,
        &applied.applied.outcomes,
    );
    let planned_agents = native_agents::plan_agent_emissions(
        &mars_agent_scan,
        if request.options.dry_run {
            &loaded.old_lock
        } else {
            &ownership_lock
        },
        &native_agents_policy,
        &configured_emit_harnesses,
        effective_project,
        &mut native_model_router,
    );

    // Settled before any target is written: skills are installed before the native Agent files
    // that decide some of them.
    let kept_loadable = skills::kept_loadable::KeptLoadable::for_sync(
        &applied.planned.targeted.target,
        &adopted_target_paths,
        &configured_emit_harnesses,
        |item, content, profile| {
            native_agents::planned_harnesses(&planned_agents, item, content).unwrap_or_else(|| {
                native_agents::route_declared(
                    item,
                    profile,
                    &native_agents_policy,
                    &configured_emit_harnesses,
                    effective_project,
                    &mut native_model_router,
                )
            })
        },
    );
    kept_loadable.report(diag);

    // Install canonical content before emitting config that refers to it.
    if !request.options.dry_run
        && let Some(progress) = &request.options.progress
    {
        let target_count = crate::config::targets::managed_targets(effective_settings).len();
        if target_count > 0 {
            let noun = if target_count == 1 {
                "target"
            } else {
                "targets"
            };
            progress.status(&format!("Syncing {target_count} {noun}..."));
        }
    }
    let mut synced = sync_targets(
        ctx,
        applied,
        request,
        native_agents_policy.clone(),
        &kept_loadable,
        &saves,
        diag,
    );
    let old_lock = &synced.applied.planned.targeted.resolved.loaded.old_lock;
    let outcomes = &synced.applied.applied.outcomes;
    crate::lock::apply_target_sync_outputs(&mut ownership_lock, &synced.target_outcomes);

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
    let changed_canonical: std::collections::HashSet<String> = outcomes
        .iter()
        .filter(|outcome| {
            outcome.item_id.kind == mars_schema::item::ItemKind::Agent
                && crate::target_sync::classify::package_changed(&outcome.action)
        })
        .map(|outcome| outcome.dest_path.to_string())
        .collect();
    let native_compile_ctx = native_agents::NativeAgentCompileCtx {
        layout: &ctx.layout,
        old_lock: native_ownership_lock,
        changed_canonical: &changed_canonical,
        adopted_paths: &adopted_target_paths,
        facts: &synced.applied.planned.targeted.facts,
        saves: &saves,
        options: native_agents::NativeAgentSurfaceCompileOptions {
            force: request.options.force,
            dry_run: request.options.dry_run,
            preview_warnings: request.options.preview_warnings,
        },
    };
    let (compiled_native_outputs, native_removals) =
        native_agents::run_native_agent_post_sync_lifecycle(
            &native_reconcile_ctx,
            &mars_agent_scan,
            &planned_agents,
            &native_compile_ctx,
            &native_model_router,
            diag,
        );
    synced.compiled_native_outputs = compiled_native_outputs;
    synced.native_removals = native_removals;

    let report = finalize(ctx, synced, request, diag);
    if let Some(progress) = &request.options.progress {
        progress.clear();
    }
    report
}

/// What happens to agent artifacts on target surfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAgentsPolicy {
    /// Harnesses selected by `[settings.native_agents].harnesses` (or its default, or mapped
    /// from legacy keys), validated against `settings.targets`.
    pub selected: Vec<mars_schema::HarnessId>,
    /// When `true`, every agent (including `mode: primary` and `fanout`) is written to every
    /// harness in `selected`, and generic (non-harness) targets receive canonical agent copies.
    /// When `false`, `selected` receives only routing-qualified non-primary non-fanout agents,
    /// and generic targets withhold agent copies.
    pub every_agent: bool,
    /// `[settings.meridian.fanout].agents`: excluded from routing-filtered copies when
    /// `every_agent = false`.
    pub fanout: Vec<String>,
    /// Plugin-hosted harnesses Meridian delivers agents for (`MERIDIAN_DELIVERS_AGENTS`).
    /// Any other plugin-hosted harness always receives every agent, regardless of `selected` or
    /// `every_agent`.
    delivers_plugin_hosted: Vec<mars_schema::HarnessId>,
}

impl NativeAgentsPolicy {
    /// Whether `harness` is a plugin-hosted harness whose agents Meridian does not deliver, so
    /// Mars must always write every agent to its native directory.
    pub fn is_required(&self, harness: mars_schema::HarnessId) -> bool {
        crate::harness::registry::plugin_hosted(harness)
            && !self.delivers_plugin_hosted.contains(&harness)
    }

    /// Split `harnesses` into `(unconditional, selective)`:
    /// - `unconditional` receives every agent (`is_required` or `every_agent && selected`),
    /// - `selective` receives only routing-qualified non-primary, non-fanout agents.
    pub(crate) fn partition_harnesses(
        &self,
        harnesses: &[mars_schema::HarnessId],
    ) -> (Vec<mars_schema::HarnessId>, Vec<mars_schema::HarnessId>) {
        let mut unconditional = Vec::new();
        let mut selective = Vec::new();
        for &harness in harnesses {
            if self.is_required(harness) || (self.every_agent && self.selected.contains(&harness)) {
                unconditional.push(harness);
            } else if !self.every_agent && self.selected.contains(&harness) {
                selective.push(harness);
            }
        }
        (unconditional, selective)
    }
}

/// Build the effective native-agent policy from `[settings.native_agents]` or, when no config
/// layer sets it, from the merged legacy `agent_emission` / `meridian.agent_copy` keys.
pub fn native_agents_policy(
    effective: &crate::config::EffectiveProjectConfig,
    meridian: Option<&crate::types::MeridianManaged>,
    diag: &mut DiagnosticCollector,
) -> NativeAgentsPolicy {
    let settings = &effective.settings;
    let managed_targets = crate::config::targets::managed_targets(settings);
    let configured_harnesses = crate::config::targets::configured_emit_harnesses(settings);
    let under_meridian = meridian.is_some();
    let delivers_plugin_hosted = meridian
        .map(|meridian| meridian.delivers_agents.clone())
        .unwrap_or_default();
    let fanout = settings.meridian_fanout_agents().to_vec();

    let (selected, every_agent) = if let Some(native) = &settings.native_agents {
        for source in &effective.agent_emission_sources {
            let prefix = legacy_source_prefix(source);
            diag.warn_advisory(
                "agent-emission-deprecated",
                format!(
                    "{prefix}settings.agent_emission is deprecated (removed in Mars 0.53) and \
                     ignored because [settings.native_agents] is set; delete it."
                ),
            );
        }
        for source in &effective.agent_copy_sources {
            let prefix = legacy_source_prefix(source);
            diag.warn_advisory(
                "agent-copy-deprecated",
                format!(
                    "{prefix}settings.meridian.agent_copy is deprecated (removed in Mars 0.53) and \
                     ignored because [settings.native_agents] is set; delete it."
                ),
            );
        }
        let selected = match &native.harnesses {
            Some(raw) => validate_native_harnesses(
                "settings.native_agents.harnesses",
                raw,
                &managed_targets,
                diag,
            ),
            None if under_meridian => Vec::new(),
            None => configured_harnesses.clone(),
        };
        let every_agent = native.every_agent.unwrap_or(!under_meridian);
        let has_generic_target = managed_targets
            .iter()
            .any(|target| crate::harness::registry::harness_for_target(target).is_none());
        if native.every_agent == Some(true) && selected.is_empty() && !has_generic_target {
            let message = if native.harnesses.is_none() && under_meridian {
                "settings.native_agents.every_agent = true has no harnesses selected \
                 (harnesses defaults to [] under Meridian); set harnesses = [...] to write \
                 native agent files."
            } else {
                "settings.native_agents.every_agent = true has no harnesses selected; \
                 set harnesses = [...] to write native agent files."
            };
            diag.warn_advisory("native-agents-no-harnesses", message);
        }
        (selected, every_agent)
    } else {
        legacy_native_agents_policy(
            effective,
            &managed_targets,
            &configured_harnesses,
            under_meridian,
            diag,
        )
    };

    NativeAgentsPolicy {
        selected,
        every_agent,
        fanout,
        delivers_plugin_hosted,
    }
}

fn legacy_source_prefix(
    source: &(crate::config::ConfigFile, Option<std::path::PathBuf>),
) -> String {
    match source {
        (crate::config::ConfigFile::Project, _) => String::new(),
        (crate::config::ConfigFile::Local, _) => {
            format!("{}: ", crate::layout::LOCAL_CONFIG_FILE)
        }
        (crate::config::ConfigFile::User, Some(path)) => format!("{}: ", path.display()),
        (crate::config::ConfigFile::User, None) => "~/.mars/config.toml: ".to_string(),
    }
}

fn warn_shadowed_legacy_sources(
    sources: &[(crate::config::ConfigFile, Option<std::path::PathBuf>)],
    code: &'static str,
    key: &str,
    diag: &mut DiagnosticCollector,
) {
    for source in sources.iter().take(sources.len().saturating_sub(1)) {
        let prefix = legacy_source_prefix(source);
        diag.warn_advisory(
            code,
            format!("{prefix}{key} is deprecated and will be removed in Mars 0.53; delete it."),
        );
    }
}

fn format_toml_string_list(items: &[String]) -> String {
    let inner = items
        .iter()
        .map(|item| format!("\"{}\"", item.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
}

fn validate_native_harnesses(
    key_path: &str,
    raw: &[String],
    managed_targets: &[String],
    diag: &mut DiagnosticCollector,
) -> Vec<mars_schema::HarnessId> {
    let mut harnesses = Vec::new();
    for name in raw {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(kind) = mars_schema::harness::parse(trimmed) else {
            diag.warn_advisory(
                "native-agents-invalid-harness",
                format!(
                    "{key_path}: unknown harness '{trimmed}'; valid harnesses: {}",
                    mars_schema::harness::names()
                ),
            );
            continue;
        };
        let target = kind.target_dir();
        if !managed_targets.contains(&target) {
            diag.warn_advisory(
                "native-agents-harness-not-in-targets",
                format!(
                    "{key_path}: harness '{trimmed}' maps to target `{target}` which is not in \
                     settings.targets; add `{target}` to settings.targets to emit native agents \
                     there"
                ),
            );
            continue;
        }
        if !harnesses.contains(&kind) {
            harnesses.push(kind);
        }
    }
    harnesses
}

fn legacy_native_agents_policy(
    effective: &crate::config::EffectiveProjectConfig,
    managed_targets: &[String],
    configured_harnesses: &[mars_schema::HarnessId],
    under_meridian: bool,
    diag: &mut DiagnosticCollector,
) -> (Vec<mars_schema::HarnessId>, bool) {
    let settings = &effective.settings;
    let emission = settings.agent_emission.as_ref();
    let agent_copy = settings.meridian_agent_copy();

    warn_shadowed_legacy_sources(
        &effective.agent_emission_sources,
        "agent-emission-deprecated",
        "settings.agent_emission",
        diag,
    );
    warn_shadowed_legacy_sources(
        &effective.agent_copy_sources,
        "agent-copy-deprecated",
        "settings.meridian.agent_copy",
        diag,
    );

    let em_prefix = effective
        .agent_emission_sources
        .last()
        .map(legacy_source_prefix)
        .unwrap_or_default();
    let ac_prefix = effective
        .agent_copy_sources
        .last()
        .map(legacy_source_prefix)
        .unwrap_or_default();

    let default_pair = || {
        if under_meridian {
            (Vec::new(), false)
        } else {
            (configured_harnesses.to_vec(), true)
        }
    };

    match emission {
        Some(AgentEmission::Always) => {
            let configured_names: Vec<String> = configured_harnesses
                .iter()
                .map(|harness| harness.as_str().to_string())
                .collect();
            let list = format_toml_string_list(&configured_names);
            diag.warn_advisory(
                "agent-emission-deprecated",
                format!(
                    "{em_prefix}settings.agent_emission is deprecated and will be removed in \
                     Mars 0.53; replace it with [settings.native_agents] harnesses = {list} \
                     and every_agent = true."
                ),
            );
            if let Some(ac) = agent_copy {
                if !ac.harnesses.is_empty() {
                    let _ = validate_native_harnesses(
                        "settings.meridian.agent_copy.harnesses",
                        &ac.harnesses,
                        managed_targets,
                        diag,
                    );
                }
                diag.warn_advisory(
                    "agent-copy-deprecated",
                    format!(
                        "{ac_prefix}settings.meridian.agent_copy is deprecated and will be \
                         removed in Mars 0.53; delete it (ignored while \
                         agent_emission = \"always\")."
                    ),
                );
            }
            (configured_harnesses.to_vec(), true)
        }
        Some(AgentEmission::Never) => {
            if let Some(ac) = agent_copy
                && !ac.harnesses.is_empty()
            {
                let validated = validate_native_harnesses(
                    "settings.meridian.agent_copy.harnesses",
                    &ac.harnesses,
                    managed_targets,
                    diag,
                );
                let list = format_toml_string_list(&ac.harnesses);
                let subject = if em_prefix == ac_prefix {
                    format!("{em_prefix}settings.agent_emission and settings.meridian.agent_copy")
                } else {
                    format!(
                        "{em_prefix}settings.agent_emission and \
                         {ac_prefix}settings.meridian.agent_copy"
                    )
                };
                diag.warn_advisory(
                    "agent-emission-deprecated",
                    format!(
                        "{subject} are deprecated and will be removed in Mars 0.53; replace \
                         them with [settings.native_agents] harnesses = {list} and \
                         every_agent = false."
                    ),
                );
                (validated, false)
            } else {
                diag.warn_advisory(
                    "agent-emission-deprecated",
                    format!(
                        "{em_prefix}settings.agent_emission is deprecated and will be removed in \
                         Mars 0.53; replace it with [settings.native_agents] harnesses = [] and \
                         every_agent = false."
                    ),
                );
                if agent_copy.is_some() {
                    diag.warn_advisory(
                        "agent-copy-deprecated",
                        format!(
                            "{ac_prefix}settings.meridian.agent_copy is deprecated and will be \
                             removed in Mars 0.53; delete it; no native copies under Meridian is \
                             the default."
                        ),
                    );
                }
                (Vec::new(), false)
            }
        }
        Some(AgentEmission::Auto) | None => {
            if emission.is_some() {
                diag.warn_advisory(
                    "agent-emission-deprecated",
                    format!(
                        "{em_prefix}settings.agent_emission is deprecated and will be removed in \
                         Mars 0.53; delete it (\"auto\" is the default)."
                    ),
                );
            }
            match agent_copy {
                Some(ac) if ac.harnesses.is_empty() => {
                    diag.warn_advisory(
                        "agent-copy-deprecated",
                        format!(
                            "{ac_prefix}settings.meridian.agent_copy is deprecated and will be \
                             removed in Mars 0.53; delete it; no native copies under Meridian is \
                             the default."
                        ),
                    );
                    default_pair()
                }
                Some(ac) => {
                    let validated = validate_native_harnesses(
                        "settings.meridian.agent_copy.harnesses",
                        &ac.harnesses,
                        managed_targets,
                        diag,
                    );
                    let list = format_toml_string_list(&ac.harnesses);
                    diag.warn_advisory(
                        "agent-copy-deprecated",
                        format!(
                            "{ac_prefix}settings.meridian.agent_copy is deprecated and will be \
                             removed in Mars 0.53; replace it with [settings.native_agents] \
                             harnesses = {list} (note: harnesses applies outside Meridian too)."
                        ),
                    );
                    if under_meridian {
                        (validated, false)
                    } else {
                        // Preserve 0.49 behavior during the deprecation window: outside Meridian,
                        // `agent_copy` did not restrict standalone emission.
                        (configured_harnesses.to_vec(), true)
                    }
                }
                None => default_pair(),
            }
        }
    }
}

/// Convert agent outcomes into removals so target sync removes canonical agent
/// surfaces on generic (non-harness) targets when `every_agent` is false.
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

/// Target-sync `targets` from `outcomes` under `policy`: the one place that decides which
/// outcomes target sync sees and which lock-recorded files its orphan pass must leave alone
/// (hook-generated files, native agents that reconcile owns).
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_targets_under_policy(
    layout: &crate::layout::Layout,
    targets: &[String],
    outcomes: &[ActionOutcome],
    policy: &NativeAgentsPolicy,
    old_lock: &crate::lock::LockFile,
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    force: bool,
    saves: &crate::conflict_saves::ConflictSaves,
    kept_loadable: &skills::kept_loadable::KeptLoadable,
    diag: &mut DiagnosticCollector,
) -> Vec<crate::target_sync::TargetSyncOutcome> {
    let mut preserve = config_entries::file_hooks::file_hook_output_preserve_paths(old_lock);
    for (target, paths) in native_agent_orphan_preserve_paths(old_lock, targets) {
        preserve.entry(target).or_default().extend(paths);
    }
    let ctx = crate::target_sync::TargetSyncContext {
        old_lock,
        ignore_rules,
        force,
        saves,
        kept_loadable,
        orphan_preserve_paths: (!preserve.is_empty()).then_some(&preserve),
    };
    // Known harness targets ignore canonical agent outcomes (`default_dest_path` is `None`);
    // generic (non-harness) targets follow `policy.every_agent` alone.
    let target_outcomes = if policy.every_agent {
        outcomes.to_vec()
    } else {
        suppress_agent_outcomes(outcomes)
    };
    crate::target_sync::sync_managed_targets(layout, targets, &target_outcomes, &ctx, diag)
}

/// Each agent's list of models, as native emission builds it: the scan holds the profiles, and
/// the router the config files' model lines.
fn agent_lists<'a>(
    scan: &'a native_agents::MarsAgentScan,
    router: &native_agents::NativeModelRoutingRuntime<'_>,
) -> Vec<(&'a str, crate::build::policy::ModelList)> {
    scan.agents()
        .iter()
        .map(|agent| {
            let list = router.model_list(&agent.agent_name, &agent.profile);
            (agent.agent_name.as_str(), list)
        })
        .collect()
}

/// Warns of each name in `agent`'s list, or dropped from it, that is neither an alias nor a model
/// the catalog lists: a typo that the walk would otherwise pass over without a word, or a drop
/// that misses the model it meant. `suffix` ends each line.
pub(crate) fn warn_unknown_models(
    agent: &str,
    list: &crate::build::policy::ModelList,
    aliases: &indexmap::IndexMap<String, crate::models::ModelAlias>,
    cache: &crate::models::ModelsCache,
    suffix: &str,
    diag: &mut DiagnosticCollector,
) {
    for entry in list.entries() {
        if crate::models::names_no_model(&entry.token, aliases, cache) {
            diag.warn(
                "unknown-model",
                format!(
                    "agent `{agent}` lists `{}`: {}{suffix}",
                    entry.token,
                    crate::models::no_such_model(&entry.token)
                ),
            );
        }
    }
    for model in list.dropped() {
        if crate::models::names_no_model(model, aliases, cache) {
            diag.warn(
                "unknown-model",
                format!(
                    "agent `{agent}` drops `{model}`, but no alias or model is named that: check the spelling of its `drop` entry{suffix}"
                ),
            );
        }
    }
}

/// Warns of an agent whose layers left its list with no default: it had one and now runs
/// whatever its harness picks.
fn warn_lists_left_without_default(
    lists: &[(&str, crate::build::policy::ModelList)],
    diag: &mut DiagnosticCollector,
) {
    use crate::build::policy::LostDefault;
    for (agent, list) in lists {
        let cause = match list.lost_default() {
            None => continue,
            Some(LostDefault::OnRequest) => format!(
                "every model in its list is on request (`no-fallback`), so it has no default and \
                 runs the harness's own model; make one a backup, or set `[agents.{agent}] model`"
            ),
            Some(LostDefault::Emptied) => format!(
                "its `models` lines drop every model in its list, so it has no default and runs \
                 the harness's own model; name a model in its `models` line, or set \
                 `[agents.{agent}] model`"
            ),
        };
        diag.warn("models.no-default", format!("agent `{agent}`: {cause}"));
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
