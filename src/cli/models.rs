//! CLI handlers for `mars models` subcommands.
#![allow(clippy::print_literal)]

use crate::routing;
use clap::{Parser, Subcommand};
use mars_schema::launch_bundle::{RouteDecisionReport, SelectionOutcome};
use std::collections::HashSet;

use crate::config::routing_settings::ResolvedRoutingSettings;
use crate::diagnostic::{Diagnostic, DiagnosticCollector, DiagnosticLevel};
use crate::error::MarsError;
use crate::harness::host::{CapabilityCollectionOptions, CapabilitySession, NativeAuthCache};
use crate::models::availability::{AvailabilityStatus, ModelAvailability};
use crate::models::disabled::DisabledModels;
use crate::models::probes::Listing;
use crate::models::probes::ProbeRefreshMode;
use crate::models::probes::cache::CachedProbeOutcome;
use crate::models::{self, HarnessSource, ModelAlias, ModelSpec};
use crate::types::MarsContext;
use mars_schema::append_instructions::ResolvedInstructions;
use mars_schema::model_rules::{AliasSettings, ModelName};

use super::output;

pub use super::models_alias::AddAliasArgs;
use super::models_common::{
    catalog_providers, load_project_config_layers_optional, model_settings_for,
    models_cache_ttl_hours, print_alias_instructions_text,
};
pub use super::models_prompting::PromptingArgs;

/// Manage aliases and the last-known-good models.dev catalog (24h refresh-after by default).
#[derive(Debug, Parser)]
pub struct ModelsArgs {
    #[command(subcommand)]
    pub command: ModelsCommand,
}

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// Force a synchronous models.dev fetch and update the local cache.
    Refresh,
    /// List curated harness models.
    List(ListArgs),
    /// List model aliases without probing harnesses.
    Aliases(CatalogViewArgs),
    /// List raw models.dev catalog entries.
    Catalog(CatalogViewArgs),
    /// Show resolution chain for a specific alias.
    Resolve(ResolveAliasArgs),
    /// Show prompting guidance for an agent or model alias.
    Prompting(PromptingArgs),
    /// Quick-add a pinned alias to mars.toml [models].
    Alias(AddAliasArgs),
    #[command(name = "__refresh-probe", hide = true)]
    RefreshProbe(RefreshProbeArgs),
    /// Internal detached models.dev refresh worker.
    #[command(name = "__refresh-catalog", hide = true)]
    RefreshCatalog(RefreshCatalogArgs),
}

#[derive(Debug, Parser)]
pub struct ListArgs {
    /// Include rows hidden by curation and rows `disabled-models` leaves out.
    #[arg(long)]
    pub all: bool,
    /// Assess runtime eligibility for each displayed harness model.
    #[arg(long)]
    pub live: bool,
    /// Narrow to one registered harness.
    #[arg(long)]
    pub harness: Option<String>,
    /// Narrow by glob against the launch model ID.
    #[arg(long)]
    pub r#match: Option<String>,
    /// Refresh models.dev catalog and harness probes synchronously before running (blocks until complete).
    #[arg(long, conflicts_with = "no_refresh_models")]
    pub refresh_models: bool,
    /// Use disk-only catalog/probe caches; do not start background refresh.
    #[arg(long, conflicts_with = "refresh_models")]
    pub no_refresh_models: bool,
}

#[derive(Debug, Parser)]
pub struct CatalogViewArgs {
    /// Force a models.dev catalog refresh (does not probe harnesses).
    #[arg(long, conflicts_with = "no_refresh_models")]
    pub refresh_models: bool,
    /// Use the catalog cache without starting refresh work.
    #[arg(long, conflicts_with = "refresh_models")]
    pub no_refresh_models: bool,
}

#[derive(Debug, Parser)]
pub struct ResolveAliasArgs {
    /// Alias name to resolve.
    pub name: String,
    /// Refresh models.dev catalog and harness probes synchronously before running (blocks until complete).
    #[arg(long, conflicts_with = "no_refresh_models")]
    refresh_models: bool,
    /// Use disk-only catalog/probe caches; do not start background refresh.
    #[arg(long, conflicts_with = "refresh_models")]
    no_refresh_models: bool,
}

#[derive(Debug, Parser)]
pub struct RefreshProbeArgs {
    #[arg(long)]
    target: String,
}

#[derive(Debug, Parser)]
pub struct RefreshCatalogArgs {
    #[arg(long)]
    refresh_after_hours: u32,
    #[arg(long)]
    expected_revision: u64,
    /// Ignored legacy flag kept so an older parent binary can invoke a newer worker during upgrade.
    #[arg(long = "claim-token", hide = true)]
    _claim_token: Option<String>,
}

/// The detached catalog worker: it needs no project, since the snapshot is per user.
pub fn run_refresh_catalog(args: &RefreshCatalogArgs) -> Result<i32, MarsError> {
    models::run_background_refresh(args.refresh_after_hours, args.expected_revision)?;
    Ok(0)
}

pub fn run(args: &ModelsArgs, ctx: &MarsContext, json: bool) -> Result<i32, MarsError> {
    match &args.command {
        ModelsCommand::Refresh => run_refresh(ctx, json),
        ModelsCommand::List(args) => super::models_inventory::run_list(args, ctx, json),
        ModelsCommand::Aliases(args) => super::models_inventory::run_aliases(args, ctx, json),
        ModelsCommand::Catalog(args) => super::models_inventory::run_catalog(args, ctx, json),
        ModelsCommand::Resolve(a) => run_resolve(a, ctx, json),
        ModelsCommand::Prompting(a) => super::models_prompting::run(a, ctx, json),
        ModelsCommand::Alias(a) => super::models_alias::run(a, ctx, json),
        ModelsCommand::RefreshProbe(a) => run_refresh_probe(a),
        ModelsCommand::RefreshCatalog(_) => {
            unreachable!("the catalog worker runs before a project is looked up")
        }
    }
}

fn run_refresh(ctx: &MarsContext, json: bool) -> Result<i32, MarsError> {
    let mars = ctx.layout.store();
    let project_config = load_project_config_layers_optional(&ctx.layout)?;
    let ttl = models_cache_ttl_hours(project_config.as_ref());
    let providers = catalog_providers(project_config.as_ref());
    eprint!("Fetching models catalog... ");

    let (cache, outcome) = models::ensure_fresh_with_catalog_providers(
        mars,
        ttl,
        models::RefreshMode::Force,
        &providers,
    )?;
    // `models_count` is what this project's `catalog_providers` let through; the snapshot also
    // holds every other provider's rows.
    let count = cache.models.len();
    let fetched = match &outcome {
        models::RefreshOutcome::Refreshed { models_count, .. } => Some(*models_count),
        _ => None,
    };
    let cache_warning = cache_warning(&outcome);

    output::print_diagnostics(cache_warning.as_slice(), false);
    if cache_warning.is_none() && !json {
        eprintln!("done.");
    }

    if json {
        let out = serde_json::json!({
            "status": "ok",
            "models_count": count,
            "fetched_models_count": fetched,
            "fetched_at": cache.fetched_at,
        });
        let mut out = out;
        if let Some(warning) = cache_warning.as_ref().map(|d| d.message.as_str()) {
            out["cache_warning"] = serde_json::json!(warning);
        }
        super::output::print_json_pretty(&out);
    } else {
        if cache_warning.is_some() {
            println!(
                "Using stale models cache with {} models in this project's catalog_providers",
                count
            );
        } else {
            match fetched {
                Some(fetched) => println!(
                    "Fetched {fetched} models from models.dev; {count} are in this project's catalog_providers"
                ),
                None => println!("Cached {count} models in this project's catalog_providers"),
            }
        }
    }

    Ok(0)
}

#[derive(Clone, Copy)]
struct AvailabilityContext<'a> {
    installed: &'a HashSet<String>,
    routing_settings: &'a ResolvedRoutingSettings,
}

struct ResolveRuntime<'a> {
    auth: &'a NativeAuthCache,
    cache: &'a models::ModelsCache,
    catalog_model_slugs: &'a [String],
    disabled: DisabledModels<'a>,
    outcome: &'a models::RefreshOutcome,
    installed: &'a HashSet<String>,
    routing_settings: &'a ResolvedRoutingSettings,
    probe_refresh: ProbeRefreshMode,
}

struct RouteTraceInput<'a> {
    preferred_harness: Option<&'a str>,
    auth: &'a NativeAuthCache,
    model_id: &'a str,
    provider_for_order: &'a str,
    provider_constraint: Option<&'a str>,
    installed: &'a HashSet<String>,
    catalog_model_slugs: Option<&'a [String]>,
    disabled: DisabledModels<'a>,
    routing_settings: &'a ResolvedRoutingSettings,
}

struct OutputResolvedInput<'a> {
    name: &'a str,
    resolved: &'a models::ResolvedAlias,
    alias_settings: &'a AliasSettings,
    instructions: &'a ResolvedInstructions,
    source: &'a str,
    route_trace: &'a crate::routing::RoutingTrace,
    routing_settings: &'a ResolvedRoutingSettings,
    outcome: &'a models::RefreshOutcome,
    cache_outcome: &'a CachedProbeOutcome<Listing>,
    probe_refresh: ProbeRefreshMode,
    routing_diagnostics: &'a [String],
    json: bool,
}

struct OutputPassthroughInput<'a> {
    auth: &'a NativeAuthCache,
    name: &'a str,
    aliases: &'a models::Aliases,
    project_config: Option<&'a crate::config::LoadedProjectConfig>,
    cache: &'a models::ModelsCache,
    outcome: &'a models::RefreshOutcome,
    installed: &'a HashSet<String>,
    capability_session: &'a mut CapabilitySession,
    catalog_model_slugs: Option<&'a [String]>,
    disabled: DisabledModels<'a>,
    routing_settings: &'a ResolvedRoutingSettings,
    cache_error: Option<&'a str>,
    routing_diagnostics: &'a [String],
    json: bool,
}

/// Says that `disabled-models` keeps `model_id` from running, and fails the command.
fn refuse_disabled(
    name: &str,
    source: &str,
    model_id: &str,
    message: &str,
    routing_diagnostics: &[String],
    json: bool,
) -> i32 {
    if json {
        let mut out = serde_json::json!({
            "name": name,
            "source": source,
            "model_id": model_id,
            "resolved_model": model_id,
            "disabled": true,
            "error": {"code": "model_disabled", "message": message},
        });
        add_routing_diagnostics_json(&mut out, routing_diagnostics);
        super::output::print_json_pretty(&out);
    } else {
        eprintln!("error: {message}");
    }
    1
}

/// Why `model_id` may not run at all, or had every route taken away.
fn disabled_message(
    disabled: DisabledModels<'_>,
    model_id: &str,
    provider: Option<&str>,
    trace: &crate::routing::RoutingTrace,
) -> Option<String> {
    let by = disabled.of_model(model_id, provider);
    if by.is_empty() {
        return trace.disabled_message(model_id);
    }
    Some(models::disabled::message(
        &format!("model `{model_id}`"),
        &by,
    ))
}

fn routing_settings_evidence<'a>(
    input: &'a RouteTraceInput<'a>,
) -> crate::routing::RoutingSettingsEvidence<'a> {
    crate::routing::RoutingSettingsEvidence::new(
        input.model_id,
        Some(input.provider_for_order),
        input.provider_constraint,
        input.installed,
        input.catalog_model_slugs,
        Some(input.disabled),
        input.routing_settings,
    )
}

fn route_trace_for_resolved_model_with_probes(
    input: &RouteTraceInput<'_>,
    probe_resolver: &mut dyn crate::routing::ProbeResolver,
) -> crate::routing::RoutingTrace {
    let routing_evidence = routing_settings_evidence(input);
    let mut routing_input = routing_evidence.routing_input();
    routing_input.preferred_harness = input
        .preferred_harness
        .map(|harness| (harness, crate::routing::RouteSource::Alias));
    crate::routing::evaluate_candidates(&routing_input, probe_resolver, |harness| {
        input.auth.state(harness)
    })
}

fn add_alias_settings_json(obj: &mut serde_json::Value, settings: &AliasSettings) {
    if let Some(default_effort) = settings.default_effort {
        obj["default_effort"] = serde_json::json!(default_effort);
    }
    if let Some(autocompact) = settings.autocompact {
        obj["autocompact"] = serde_json::json!(autocompact);
    }
    if let Some(autocompact_pct) = settings.autocompact_pct {
        obj["autocompact_pct"] = serde_json::json!(autocompact_pct);
    }
}

fn add_availability_json_fields(
    obj: &mut serde_json::Value,
    availability: Option<&ModelAvailability>,
) {
    if let Some(availability) = availability {
        obj["availability"] = serde_json::json!(availability.status);
        obj["availability_source"] = serde_json::json!(availability.source);
        obj["runnable_paths"] = serde_json::json!(availability.runnable_paths);
    }
}

fn availability_status_label(availability: Option<&ModelAvailability>) -> &'static str {
    match availability.map(|value| value.status) {
        Some(AvailabilityStatus::Runnable) => "runnable",
        Some(AvailabilityStatus::Unavailable) => "unavailable",
        Some(AvailabilityStatus::Unknown) => "unknown",
        None => "unknown",
    }
}

fn apply_route_to_resolved_alias(
    resolved: &mut models::ResolvedAlias,
    trace: &crate::routing::RoutingTrace,
    context: AvailabilityContext<'_>,
) {
    resolved.harness = (!trace.harness.is_empty()).then(|| trace.harness.clone());
    resolved.harness_candidates =
        models::harness::harness_candidates_for_provider(&resolved.provider)
            .into_iter()
            .filter(|harness| context.routing_settings.harness_scope.permits(harness))
            .collect();
    resolved.harness_source = match crate::routing::acceptance::accept_route(
        trace,
        context.installed,
        crate::routing::acceptance::MatchPolicy::AllowPassthrough,
    ) {
        Ok(()) if trace.source == crate::routing::RouteSource::Alias => HarnessSource::Explicit,
        Ok(()) => HarnessSource::AutoDetected,
        Err(_) => HarnessSource::Unavailable,
    };
    resolved.availability = Some(models::availability::from_routing_trace(
        &resolved.model_id,
        &resolved.provider,
        trace,
    ));
}

fn print_availability_text(availability: Option<&ModelAvailability>) {
    if let Some(availability) = availability {
        println!(
            "Availability: {} ({:?})",
            availability_status_label(Some(availability)),
            availability.source
        );
        for (idx, path) in availability.runnable_paths.iter().enumerate() {
            let label = if idx == 0 {
                "Runnable via:"
            } else {
                "             "
            };
            println!("{label} {} -> {}", path.harness, path.harness_model_id);
        }
    }
}

fn model_report(
    name: &str,
    model: &str,
    source: &str,
    settings: &ResolvedRoutingSettings,
    trace: &crate::routing::RoutingTrace,
) -> RouteDecisionReport {
    let mut report =
        routing::report::new_report(&settings.harness_scope, &settings.target_source, &[]);
    report
        .model_attempts
        .push(routing::report::model_attempt_from_trace(
            name, model, source, trace,
        ));
    report.select(0);
    report
}

fn add_route_json_fields(out: &mut serde_json::Value, report: &RouteDecisionReport) {
    out["route"] = serde_json::json!(
        report
            .selected_attempt()
            .map(|attempt| attempt.compact_summary())
    );
    out["route_trace"] = serde_json::json!(report);
    if report.selected.is_none() {
        let message = out
            .get("error")
            .and_then(|error| error.as_str())
            .unwrap_or("no permitted route for requested model")
            .to_string();
        out["error"] =
            serde_json::json!({"code": "model_candidates_exhausted", "message": message});
    }
}

pub(super) fn print_route_text(report: &RouteDecisionReport) {
    if let Some(attempt) = report.selected_attempt() {
        println!(
            "Route:    {} ({}, {}, {})",
            attempt.harness, attempt.source, attempt.selection_kind, attempt.match_evidence
        );
    }
    println!("{report}");
}

fn run_resolve(args: &ResolveAliasArgs, ctx: &MarsContext, json: bool) -> Result<i32, MarsError> {
    let native_auth = NativeAuthCache::default();
    let project_config = load_project_config_layers_optional(&ctx.layout)?;
    let aliases = models::Aliases::load(
        &ctx.layout,
        project_config
            .as_ref()
            .map(|loaded| &loaded.effective.models),
    )?;
    let mars = ctx.layout.store();
    let ttl = models_cache_ttl_hours(project_config.as_ref());
    let refresh =
        models::resolve_models_refresh_control(args.refresh_models, args.no_refresh_models)?;
    let mode = refresh.catalog_mode;
    let no_config = crate::config::EffectiveProjectConfig::default();
    let effective = project_config
        .as_ref()
        .map_or(&no_config, |loaded| &loaded.effective);
    let settings = &effective.settings;
    let disabled_in = |catalog| DisabledModels::new(effective, catalog, &aliases);
    let mut routing_settings = ResolvedRoutingSettings::from_settings(settings);
    routing_settings.target_source = effective.target_source.clone();
    let routing_diagnostics = routing_settings.diagnostic_messages();
    if !json {
        print_routing_settings_warnings(&routing_diagnostics);
    }

    // Cache is enrichment, not a gate. If unavailable, skip to passthrough.
    let mut cache_error = None;
    let providers = catalog_providers(project_config.as_ref());
    let cache_result = match ensure_fresh_or_json_error(mars, ttl, mode, json, &providers)? {
        FreshOrJsonError::Fresh(cache, outcome) => Some((cache, outcome)),
        FreshOrJsonError::JsonError(error_message) => {
            cache_error = Some(error_message);
            None
        }
    };
    let mut capability_session = CapabilitySession::collect(&CapabilityCollectionOptions {
        offline: models::is_mars_offline(),
        probe_refresh: refresh.probe_refresh,
        reread_stale: true,
    });
    let installed = capability_session.installed_harnesses();

    if let Some(alias) = aliases.merged.get(&args.name) {
        if cache_result.is_none() && matches!(alias.spec, ModelSpec::AutoResolve { .. }) {
            return run_auto_resolve_alias_cache_unavailable(
                AutoResolveAliasCacheUnavailableInput {
                    name: &args.name,
                    alias,
                    project_config: project_config.as_ref(),
                    cache_error: cache_error.as_deref(),
                    routing_diagnostics: &routing_diagnostics,
                    json,
                },
            );
        }

        let fallback_cache = models::ModelsCache::default();
        let fallback_outcome = models::RefreshOutcome::Offline;
        let fallback_catalog_slugs = models::catalog_model_slugs(&fallback_cache);
        let cache_catalog_slugs = cache_result
            .as_ref()
            .map(|(cache, _)| models::catalog_model_slugs(cache));
        let (cache, outcome) = cache_result
            .as_ref()
            .map(|(cache, outcome)| (cache, outcome))
            .unwrap_or((&fallback_cache, &fallback_outcome));
        let catalog_model_slugs = cache_catalog_slugs
            .as_deref()
            .unwrap_or(fallback_catalog_slugs.as_slice());

        let runtime = ResolveRuntime {
            auth: &native_auth,
            cache,
            catalog_model_slugs,
            disabled: disabled_in(&cache.catalog),
            outcome,
            installed: &installed,
            routing_settings: &routing_settings,
            probe_refresh: refresh.probe_refresh,
        };
        return run_resolve_exact_alias(
            ResolveExactAliasInput {
                args,
                alias,
                aliases: &aliases,
                project_config: project_config.as_ref(),
                runtime,
                routing_diagnostics: &routing_diagnostics,
                json,
            },
            &mut capability_session,
        );
    }

    if let Some((cache, outcome)) = &cache_result
        && let Some(mut resolved) =
            models::resolve_with_alias_prefix_static(&args.name, &aliases.merged, cache)
    {
        // A model's own ID gets what a launch by it gets; a shorthand (`opus-4-6`) takes the
        // settings and the provider of the alias it starts with.
        let (alias_settings, instructions, provider_constraint) = if resolved.model_id == args.name
        {
            let (alias_settings, instructions) = model_settings_for(
                ModelName::new(&args.name, None, None, &cache.models),
                &aliases,
                project_config.as_ref(),
                cache,
            );
            (alias_settings, instructions, None)
        } else {
            let base_alias = models::alias_prefix_base(&args.name, &aliases.merged);
            (
                AliasSettings {
                    harness: base_alias.and_then(|alias| alias.harness.clone()),
                    default_effort: resolved.default_effort,
                    autocompact: resolved.autocompact,
                    autocompact_pct: resolved.autocompact_pct,
                },
                ResolvedInstructions::default(),
                base_alias.and_then(models::provider_constraint_for_alias),
            )
        };
        let catalog_slugs = models::catalog_model_slugs(cache);
        let route_input = RouteTraceInput {
            preferred_harness: alias_settings.harness.as_deref(),
            auth: &native_auth,
            model_id: &resolved.model_id,
            provider_for_order: models::infer_provider_from_model_id(&resolved.model_id)
                .unwrap_or(resolved.provider.as_str()),
            provider_constraint: provider_constraint.as_deref(),
            installed: &installed,
            catalog_model_slugs: Some(catalog_slugs.as_slice()),
            disabled: disabled_in(&cache.catalog),
            routing_settings: &routing_settings,
        };
        let route_trace =
            { route_trace_for_resolved_model_with_probes(&route_input, &mut capability_session) };
        apply_route_to_resolved_alias(
            &mut resolved,
            &route_trace,
            AvailabilityContext {
                installed: &installed,
                routing_settings: &routing_settings,
            },
        );
        let cache_outcome = capability_session
            .loaded_outcome(mars_schema::HarnessId::OpenCode)
            .cloned()
            .unwrap_or(CachedProbeOutcome::Unavailable);
        if let Some(message) = disabled_message(
            disabled_in(&cache.catalog),
            &resolved.model_id,
            provider_constraint
                .as_deref()
                .or(Some(resolved.provider.as_str())),
            &route_trace,
        ) {
            return Ok(refuse_disabled(
                &args.name,
                "alias_prefix",
                &resolved.model_id,
                &message,
                &routing_diagnostics,
                json,
            ));
        }
        return run_output_resolved(OutputResolvedInput {
            name: &args.name,
            resolved: &resolved,
            alias_settings: &alias_settings,
            instructions: &instructions,
            source: "alias_prefix",
            route_trace: &route_trace,
            routing_settings: &routing_settings,
            outcome,
            cache_outcome: &cache_outcome,
            probe_refresh: refresh.probe_refresh,
            routing_diagnostics: &routing_diagnostics,
            json,
        });
    }

    let outcome = cache_result
        .as_ref()
        .map(|(_, o)| o.clone())
        .unwrap_or(models::RefreshOutcome::Offline);
    let passthrough_catalog_slugs = cache_result
        .as_ref()
        .map(|(cache, _)| models::catalog_model_slugs(cache));
    let fallback_cache = models::ModelsCache::default();
    let passthrough_cache = cache_result
        .as_ref()
        .map(|(cache, _)| cache)
        .unwrap_or(&fallback_cache);
    run_output_passthrough(OutputPassthroughInput {
        auth: &native_auth,
        name: &args.name,
        aliases: &aliases,
        project_config: project_config.as_ref(),
        cache: passthrough_cache,
        outcome: &outcome,
        installed: &installed,
        capability_session: &mut capability_session,
        catalog_model_slugs: passthrough_catalog_slugs.as_deref(),
        disabled: disabled_in(&passthrough_cache.catalog),
        routing_settings: &routing_settings,
        cache_error: cache_error.as_deref(),
        routing_diagnostics: &routing_diagnostics,
        json,
    })
}

fn run_refresh_probe(args: &RefreshProbeArgs) -> Result<i32, MarsError> {
    match mars_schema::harness::parse(&args.target)
        .and_then(crate::harness::registry::refresh_probe)
    {
        Some(driver) => driver.refresh(),
        None => Ok(1),
    }
}

enum FreshOrJsonError {
    Fresh(models::ModelsCache, models::RefreshOutcome),
    JsonError(String),
}

fn ensure_fresh_or_json_error(
    mars: &std::path::Path,
    ttl: u32,
    mode: models::RefreshMode,
    json: bool,
    providers: &[String],
) -> Result<FreshOrJsonError, MarsError> {
    match models::ensure_fresh_with_catalog_providers(mars, ttl, mode, providers) {
        Ok((cache, outcome)) => Ok(FreshOrJsonError::Fresh(cache, outcome)),
        Err(err @ MarsError::ModelCacheUnavailable { .. }) if json => {
            Ok(FreshOrJsonError::JsonError(format!("{err}")))
        }
        Err(err) => Err(err),
    }
}

struct ResolveExactAliasInput<'a> {
    args: &'a ResolveAliasArgs,
    alias: &'a ModelAlias,
    aliases: &'a models::Aliases,
    project_config: Option<&'a crate::config::LoadedProjectConfig>,
    runtime: ResolveRuntime<'a>,
    routing_diagnostics: &'a [String],
    json: bool,
}

fn run_resolve_exact_alias(
    input: ResolveExactAliasInput<'_>,
    capability_session: &mut CapabilitySession,
) -> Result<i32, MarsError> {
    let ResolveExactAliasInput {
        args,
        alias,
        aliases,
        project_config,
        runtime,
        routing_diagnostics,
        json,
    } = input;
    let cache_warning = cache_warning(runtime.outcome);
    if !json {
        output::print_diagnostics(cache_warning.as_slice(), false);
    }

    let name = &args.name;
    let source = determine_source(name, project_config);
    let mut diag = DiagnosticCollector::new();
    let mut resolved_entry = models::resolve_one_static(name, &aliases.merged, runtime.cache);
    let mut route_trace = None;
    if let Some(r) = resolved_entry.as_mut() {
        let provider_constraint = models::provider_constraint_for_alias(alias);
        let route_input = RouteTraceInput {
            preferred_harness: alias.harness.as_deref(),
            auth: runtime.auth,
            model_id: &r.model_id,
            provider_for_order: &r.provider,
            provider_constraint: provider_constraint.as_deref(),
            installed: runtime.installed,
            catalog_model_slugs: Some(runtime.catalog_model_slugs),
            disabled: runtime.disabled,
            routing_settings: runtime.routing_settings,
        };
        route_trace = Some(route_trace_for_resolved_model_with_probes(
            &route_input,
            capability_session,
        ));
        if let Some(trace) = route_trace.as_ref() {
            if let Some(message) = disabled_message(
                runtime.disabled,
                &r.model_id,
                provider_constraint.as_deref().or(Some(r.provider.as_str())),
                trace,
            ) {
                return Ok(refuse_disabled(
                    &r.name,
                    &source,
                    &r.model_id,
                    &message,
                    routing_diagnostics,
                    json,
                ));
            }
            apply_route_to_resolved_alias(
                r,
                trace,
                AvailabilityContext {
                    installed: runtime.installed,
                    routing_settings: runtime.routing_settings,
                },
            );
        }
    }
    let report = route_trace
        .as_ref()
        .zip(resolved_entry.as_ref())
        .map(|(trace, resolved)| {
            model_report(
                name,
                &resolved.model_id,
                &source,
                runtime.routing_settings,
                trace,
            )
        });
    let diagnostics = diag.drain();
    let probe_outcome = capability_session
        .loaded_outcome(mars_schema::HarnessId::OpenCode)
        .cloned()
        .unwrap_or(CachedProbeOutcome::Unavailable);

    let canonical_id = resolved_entry
        .as_ref()
        .map(|r| r.model_id.as_str())
        .unwrap_or("");
    let (
        alias_settings,
        ResolvedInstructions {
            pieces: append_instructions,
            replaced: replaced_append_instructions,
        },
    ) = model_settings_for(
        ModelName::new(
            canonical_id,
            models::provider_constraint_for_alias(alias).as_deref(),
            Some(name),
            &runtime.cache.models,
        ),
        aliases,
        project_config,
        runtime.cache,
    );
    if json {
        if let Some(r) = resolved_entry.as_ref() {
            let mut out = serde_json::json!({
                "name": r.name,
                "source": source,
                "provider": r.provider,
                "harness": r.harness,
                "harness_source": r.harness_source,
                "harness_candidates": r.harness_candidates,
                "model_id": r.model_id,
                "resolved_model": r.model_id,
                "spec": format_spec(&alias.spec),
                "description": r.description,
                "note": r.note,
            });
            if !append_instructions.is_empty() {
                out["append_instructions"] = serde_json::json!(append_instructions);
            }
            if !replaced_append_instructions.is_empty() {
                out["replaced_append_instructions"] =
                    serde_json::json!(replaced_append_instructions);
            }
            out["probe_cache"] = serde_json::json!(probe_outcome.cache_status());
            if let Some(error) = unavailable_harness_error(r) {
                out["error"] = serde_json::json!(error);
            }
            add_alias_settings_json(&mut out, &alias_settings);
            add_availability_json_fields(&mut out, r.availability.as_ref());
            if let Some(warning) = cache_warning.as_ref().map(|d| d.message.as_str()) {
                out["cache_warning"] = serde_json::json!(warning);
            }
            if !diagnostics.is_empty() {
                out["diagnostics"] = serde_json::json!(diagnostics_to_json_entries(&diagnostics));
            }
            add_routing_diagnostics_json(&mut out, routing_diagnostics);
            if let Some(report) = report.as_ref() {
                add_route_json_fields(&mut out, report);
            }
            super::output::print_json_pretty(&out);
        } else {
            let mut out = serde_json::json!({
                "error": {"code": "model_unresolved", "message": unresolved_message(name, &alias.spec)},
            });
            if let Some(warning) = cache_warning.as_ref().map(|d| d.message.as_str()) {
                out["cache_warning"] = serde_json::json!(warning);
            }
            if !diagnostics.is_empty() {
                out["diagnostics"] = serde_json::json!(diagnostics_to_json_entries(&diagnostics));
            }
            add_routing_diagnostics_json(&mut out, routing_diagnostics);
            super::output::print_json_pretty(&out);
            return Ok(1);
        }
    } else {
        if runtime.probe_refresh == ProbeRefreshMode::Background
            && matches!(
                probe_outcome,
                CachedProbeOutcome::Stale(_) | CachedProbeOutcome::StaleFailed(_)
            )
        {
            eprintln!("note: using cached opencode probe (stale, background refresh triggered)");
        }
        let Some(r) = resolved_entry.as_ref() else {
            eprintln!("error: {}", unresolved_message(name, &alias.spec));
            return Ok(1);
        };
        let harness = r.harness.as_deref().unwrap_or("—");
        println!("Alias:    {}", name);
        println!("Source:   {}", source);
        println!(
            "Harness:  {} ({})",
            harness,
            harness_source_label(&r.harness_source)
        );
        println!("Provider: {}", r.provider);
        match &alias.spec {
            ModelSpec::Inherit => println!("Mode:     unrouted"),
            ModelSpec::Pinned { model, provider: _ } => {
                println!("Mode:     pinned");
                println!("Model:    {}", model);
            }
            ModelSpec::PinnedWithMatch {
                model,
                provider: _,
                match_patterns,
                exclude_patterns,
            } => {
                println!("Mode:     pinned");
                println!("Model:    {}", model);
                println!("Match:    {}", match_patterns.join(", "));
                if !exclude_patterns.is_empty() {
                    println!("Exclude:  {}", exclude_patterns.join(", "));
                }
                println!("Resolved: {}", r.model_id);
            }
            ModelSpec::AutoResolve {
                provider: _,
                match_patterns,
                exclude_patterns,
            } => {
                println!("Mode:     auto-resolve");
                println!("Match:    {}", match_patterns.join(", "));
                if !exclude_patterns.is_empty() {
                    println!("Exclude:  {}", exclude_patterns.join(", "));
                }
                println!("Resolved: {}", r.model_id);
            }
        }
        if let Some(error) = unavailable_harness_error(r) {
            println!("Error:    {}", error);
        }
        print_availability_text(r.availability.as_ref());
        if let Some(desc) = &r.description {
            println!("Desc:     {}", desc);
        }
        if let Some(note) = &r.note {
            println!("Note:     {}", note);
        }
        print_alias_instructions_text(&append_instructions, &replaced_append_instructions, "");
        if let Some(report) = report.as_ref() {
            print_route_text(report);
        }
        emit_drained_text_diagnostics(&diagnostics);
    }

    Ok(i32::from(
        route_trace
            .as_ref()
            .is_none_or(|trace| trace.selected_harness().is_empty()),
    ))
}

struct AutoResolveAliasCacheUnavailableInput<'a> {
    name: &'a str,
    alias: &'a ModelAlias,
    project_config: Option<&'a crate::config::LoadedProjectConfig>,
    cache_error: Option<&'a str>,
    routing_diagnostics: &'a [String],
    json: bool,
}

fn run_auto_resolve_alias_cache_unavailable(
    input: AutoResolveAliasCacheUnavailableInput<'_>,
) -> Result<i32, MarsError> {
    let AutoResolveAliasCacheUnavailableInput {
        name,
        alias,
        project_config,
        cache_error,
        routing_diagnostics,
        json,
    } = input;
    let source = determine_source(name, project_config);
    let detail = cache_error.unwrap_or("models cache unavailable");
    let error = format!(
        "alias `{name}` requires models cache for auto-resolve, but cache is unavailable ({detail})"
    );

    if json {
        let mut out = serde_json::json!({
            "name": name,
            "source": source,
            "spec": format_spec(&alias.spec),
            "error": {"code": "model_unresolved", "message": error},
        });
        if let Some(cache_error) = cache_error {
            out["cache_error"] = serde_json::json!(cache_error);
        }
        add_routing_diagnostics_json(&mut out, routing_diagnostics);
        super::output::print_json_pretty(&out);
    } else {
        eprintln!("error: {error}");
    }

    Ok(1)
}

fn run_output_resolved(input: OutputResolvedInput<'_>) -> Result<i32, MarsError> {
    let OutputResolvedInput {
        name,
        resolved,
        alias_settings,
        instructions:
            ResolvedInstructions {
                pieces: append_instructions,
                replaced: replaced_append_instructions,
            },
        source,
        route_trace,
        routing_settings,
        outcome,
        cache_outcome,
        probe_refresh,
        routing_diagnostics,
        json,
    } = input;
    let report = model_report(
        name,
        &resolved.model_id,
        source,
        routing_settings,
        route_trace,
    );
    let cache_warning = cache_warning(outcome);
    if !json {
        output::print_diagnostics(cache_warning.as_slice(), false);
    }

    if json {
        let mut out = serde_json::json!({
            "name": name,
            "source": source,
            "provider": resolved.provider,
            "harness": resolved.harness,
            "harness_source": resolved.harness_source,
            "harness_candidates": resolved.harness_candidates,
            "model_id": resolved.model_id,
            "resolved_model": resolved.model_id,
            "description": resolved.description,
            "note": resolved.note,
        });
        if let Some(error) = unavailable_harness_error(resolved) {
            out["error"] = serde_json::json!(error);
        }
        add_alias_settings_json(&mut out, alias_settings);
        if !append_instructions.is_empty() {
            out["append_instructions"] = serde_json::json!(append_instructions);
        }
        if !replaced_append_instructions.is_empty() {
            out["replaced_append_instructions"] = serde_json::json!(replaced_append_instructions);
        }
        out["probe_cache"] = serde_json::json!(cache_outcome.cache_status());
        add_availability_json_fields(&mut out, resolved.availability.as_ref());
        if let Some(warning) = cache_warning.as_ref().map(|d| d.message.as_str()) {
            out["cache_warning"] = serde_json::json!(warning);
        }
        add_routing_diagnostics_json(&mut out, routing_diagnostics);
        add_route_json_fields(&mut out, &report);
        super::output::print_json_pretty(&out);
    } else {
        if probe_refresh == ProbeRefreshMode::Background
            && matches!(
                cache_outcome,
                CachedProbeOutcome::Stale(_) | CachedProbeOutcome::StaleFailed(_)
            )
        {
            eprintln!("note: using cached opencode probe (stale, background refresh triggered)");
        }
        let harness = resolved.harness.as_deref().unwrap_or("—");
        println!("Alias:    {}", name);
        println!("Source:   {}", source);
        println!(
            "Harness:  {} ({})",
            harness,
            harness_source_label(&resolved.harness_source)
        );
        println!("Provider: {}", resolved.provider);
        println!("Resolved: {}", resolved.model_id);
        if let Some(error) = unavailable_harness_error(resolved) {
            println!("Error:    {}", error);
        }
        print_availability_text(resolved.availability.as_ref());
        if let Some(desc) = &resolved.description {
            println!("Desc:     {}", desc);
        }
        if let Some(note) = &resolved.note {
            println!("Note:     {}", note);
        }
        print_alias_instructions_text(append_instructions, replaced_append_instructions, "");
        print_route_text(&report);
    }

    Ok(i32::from(route_trace.selected_harness().is_empty()))
}

fn run_output_passthrough(input: OutputPassthroughInput<'_>) -> Result<i32, MarsError> {
    let OutputPassthroughInput {
        auth,
        name,
        aliases,
        project_config,
        cache,
        outcome,
        installed,
        capability_session,
        catalog_model_slugs,
        disabled,
        routing_settings,
        cache_error,
        routing_diagnostics,
        json,
    } = input;
    if name.trim().is_empty() {
        if json {
            let mut out = serde_json::json!({
                "error": {"code": "invalid_request", "message": "model name cannot be empty"},
            });
            if let Some(cache_error) = cache_error {
                out["cache_error"] = serde_json::json!(cache_error);
            }
            add_routing_diagnostics_json(&mut out, routing_diagnostics);
            super::output::print_json_pretty(&out);
        } else {
            eprintln!("error: model name cannot be empty");
        }
        return Ok(1);
    }

    let cache_warning = cache_warning(outcome);
    if !json {
        output::print_diagnostics(cache_warning.as_slice(), false);
    }

    let (passthrough_model_id, provider_constraint) =
        models::split_provider_constrained_model_token(name);
    let guessed_provider =
        models::infer_provider_from_model_id(&passthrough_model_id).map(str::to_string);
    let provider_for_order = provider_constraint.as_deref().unwrap_or("unknown");
    let provider_for_classification = guessed_provider
        .as_deref()
        .or(provider_constraint.as_deref())
        .unwrap_or("unknown");
    let (
        alias_settings,
        ResolvedInstructions {
            pieces: append_instructions,
            replaced: replaced_append_instructions,
        },
    ) = model_settings_for(
        ModelName::new(
            &passthrough_model_id,
            provider_constraint.as_deref(),
            None,
            &cache.models,
        ),
        aliases,
        project_config,
        cache,
    );
    let trace = route_trace_for_resolved_model_with_probes(
        &RouteTraceInput {
            preferred_harness: alias_settings.harness.as_deref(),
            auth,
            model_id: &passthrough_model_id,
            provider_for_order,
            provider_constraint: provider_constraint.as_deref(),
            installed,
            catalog_model_slugs,
            disabled,
            routing_settings,
        },
        capability_session,
    );
    if let Some(message) = disabled_message(
        disabled,
        &passthrough_model_id,
        provider_constraint.as_deref(),
        &trace,
    ) {
        return Ok(refuse_disabled(
            name,
            "passthrough",
            &passthrough_model_id,
            &message,
            routing_diagnostics,
            json,
        ));
    }
    let mut report = model_report(
        name,
        &passthrough_model_id,
        "passthrough",
        routing_settings,
        &trace,
    );
    let availability = models::availability::from_routing_trace(
        &passthrough_model_id,
        provider_for_classification,
        &trace,
    );
    if let Err(rejection_reason) = crate::routing::acceptance::accept_route(
        &trace,
        installed,
        crate::routing::acceptance::MatchPolicy::RequireSlugEvidence,
    ) {
        report.selected = None;
        report.outcome = SelectionOutcome::Exhausted;
        let message = passthrough_rejection_message(name, &rejection_reason);
        if json {
            let mut out = serde_json::json!({
                "error": message,
                "source": "passthrough",
                "model_id": passthrough_model_id,
                "resolved_model": passthrough_model_id,
                "provider_constraint": provider_constraint,
                "harnesses_tried": trace.candidates_tried,
                "route_rejection": route_rejection_json(&rejection_reason),
            });
            add_route_json_fields(&mut out, &report);
            add_availability_json_fields(&mut out, Some(&availability));
            if !trace.selected_diagnostics().is_empty() {
                out["diagnostics"] = serde_json::json!(trace.selected_diagnostics());
            }
            if let Some(warning) = cache_warning.as_ref().map(|d| d.message.as_str()) {
                out["cache_warning"] = serde_json::json!(warning);
            }
            if let Some(cache_error) = cache_error {
                out["cache_error"] = serde_json::json!(cache_error);
            }
            add_routing_diagnostics_json(&mut out, routing_diagnostics);
            super::output::print_json_pretty(&out);
        } else {
            eprintln!("error: {message}");
            print_route_text(&report);
            print_availability_text(Some(&availability));
        }
        return Ok(1);
    }

    let harness = installed
        .contains(trace.selected_harness())
        .then_some(trace.selected_harness().to_string());
    let harness_source = match trace.source {
        crate::routing::RouteSource::Alias => "explicit",
        _ => "pattern_guess",
    };
    let harness_candidates = models::harness::harness_candidates_for_provider(provider_for_order);

    let warning = passthrough_catalog_warning(name, &trace);
    if json {
        let mut out = serde_json::json!({
            "name": name,
            "source": "passthrough",
            "model_id": passthrough_model_id,
            "resolved_model": passthrough_model_id,
            "provider": guessed_provider,
            "harness": harness,
            "harness_source": harness_source,
            "harness_candidates": harness_candidates,
            "description": serde_json::Value::Null,
        });
        if !append_instructions.is_empty() {
            out["append_instructions"] = serde_json::json!(append_instructions);
        }
        if !replaced_append_instructions.is_empty() {
            out["replaced_append_instructions"] = serde_json::json!(replaced_append_instructions);
        }
        add_alias_settings_json(&mut out, &alias_settings);
        if let Some(warning) = warning.as_deref() {
            out["warning"] = serde_json::json!(warning);
        }
        add_availability_json_fields(&mut out, Some(&availability));
        add_route_json_fields(&mut out, &report);
        if let Some(warning) = cache_warning.as_ref().map(|d| d.message.as_str()) {
            out["cache_warning"] = serde_json::json!(warning);
        }
        if let Some(cache_error) = cache_error {
            out["cache_error"] = serde_json::json!(cache_error);
        }
        add_routing_diagnostics_json(&mut out, routing_diagnostics);
        super::output::print_json_pretty(&out);
    } else {
        if let Some(warning) = warning {
            output::print_diagnostics(&[Diagnostic::warning("model-passthrough", warning)], false);
        }
        let h = harness.as_deref().unwrap_or("—");
        println!("Model:      {}", name);
        println!("Source:     passthrough");
        println!("Harness:    {} ({})", h, harness_source);
        if let Some(provider) = guessed_provider {
            println!("Provider:   {}", provider);
        }
        if !harness_candidates.is_empty() {
            println!("Candidates: {}", harness_candidates.join(", "));
        }
        print_alias_instructions_text(&append_instructions, &replaced_append_instructions, "");
        print_route_text(&report);
    }

    Ok(0)
}

fn determine_source(
    name: &str,
    project_config: Option<&crate::config::LoadedProjectConfig>,
) -> String {
    let Some(project_config) = project_config else {
        return "unknown".to_string();
    };

    if project_config.local.models.contains_key(name) {
        return "consumer local (mars.local.toml)".to_string();
    }

    if project_config.config.models.contains_key(name) {
        return "consumer (mars.toml)".to_string();
    }

    if project_config.user.local.models.contains_key(name) {
        return format!("user ({})", project_config.user.path.display());
    }

    "dependency".to_string()
}

fn unresolved_message(name: &str, spec: &ModelSpec) -> String {
    match spec {
        ModelSpec::Inherit => models::alias_has_no_model(name),
        _ => format!("alias `{name}` did not resolve to a model ID"),
    }
}

fn format_spec(spec: &ModelSpec) -> serde_json::Value {
    match spec {
        ModelSpec::Inherit => serde_json::json!({ "mode": "unrouted" }),
        ModelSpec::Pinned { model, provider } => {
            let mut out = serde_json::json!({ "mode": "pinned", "model": model });
            if let Some(provider) = provider {
                out["provider"] = serde_json::json!(provider);
            }
            out
        }
        ModelSpec::PinnedWithMatch {
            model,
            provider,
            match_patterns,
            exclude_patterns,
        } => {
            let mut out = serde_json::json!({
                "mode": "pinned",
                "model": model,
                "match": match_patterns,
                "exclude": exclude_patterns,
            });
            if let Some(provider) = provider {
                out["provider"] = serde_json::json!(provider);
            }
            out
        }
        ModelSpec::AutoResolve {
            provider,
            match_patterns,
            exclude_patterns,
        } => {
            let mut obj = serde_json::json!({
                "mode": "auto-resolve",
                "match": match_patterns,
                "exclude": exclude_patterns,
            });
            if let Some(provider) = provider {
                obj["provider"] = serde_json::json!(provider);
            }
            obj
        }
    }
}

fn harness_source_label(source: &HarnessSource) -> &'static str {
    match source {
        HarnessSource::Explicit => "explicit",
        HarnessSource::AutoDetected => "auto-detected",
        HarnessSource::Unavailable => "unavailable",
    }
}

fn unavailable_harness_error(resolved: &models::ResolvedAlias) -> Option<String> {
    if resolved.harness_source != HarnessSource::Unavailable {
        return None;
    }
    Some(format!(
        "No permitted, runnable harness for model '{}'",
        resolved.model_id
    ))
}

fn passthrough_rejection_message(
    model_name: &str,
    rejection: &crate::routing::acceptance::RejectionReason,
) -> String {
    match rejection {
        crate::routing::acceptance::RejectionReason::HarnessNotInstalled { harness }
            if harness.is_empty() =>
        {
            format!("No permitted, runnable harness for model '{model_name}'")
        }
        crate::routing::acceptance::RejectionReason::HarnessNotInstalled { harness } => format!(
            "model '{model_name}' selected harness '{harness}', but that harness is not on PATH"
        ),
        crate::routing::acceptance::RejectionReason::NoSlugEvidence { .. } => format!(
            "model '{model_name}' could not be confirmed by an available harness model listing"
        ),
        crate::routing::acceptance::RejectionReason::AssessmentFailed {
            harness,
            skip_reason,
        } => format!(
            "model '{model_name}' failed model-first routing assessment on harness '{harness}' ({})",
            skip_reason.as_deref().unwrap_or("unavailable")
        ),
    }
}

fn passthrough_catalog_warning(name: &str, trace: &crate::routing::RoutingTrace) -> Option<String> {
    match trace.selected_match_evidence() {
        crate::routing::MatchEvidence::Passthrough => Some(format!(
            "model '{}' not found in catalog, passing through to harness",
            name
        )),
        crate::routing::MatchEvidence::Confirmed | crate::routing::MatchEvidence::Constrained => {
            None
        }
        crate::routing::MatchEvidence::None => None,
    }
}

fn route_rejection_json(
    rejection: &crate::routing::acceptance::RejectionReason,
) -> serde_json::Value {
    match rejection {
        crate::routing::acceptance::RejectionReason::HarnessNotInstalled { harness }
            if harness.is_empty() =>
        {
            serde_json::json!({"reason": "no_runnable_route", "harness": null})
        }
        crate::routing::acceptance::RejectionReason::HarnessNotInstalled { harness } => {
            serde_json::json!({
                "reason": "harness_not_installed",
                "harness": harness,
            })
        }
        crate::routing::acceptance::RejectionReason::NoSlugEvidence { harness } => {
            serde_json::json!({
                "reason": "no_slug_evidence",
                "harness": harness,
            })
        }
        crate::routing::acceptance::RejectionReason::AssessmentFailed {
            harness,
            skip_reason,
        } => {
            serde_json::json!({
                "reason": "assessment_failed",
                "harness": harness,
                "skip_reason": skip_reason,
            })
        }
    }
}

fn cache_warning(outcome: &models::RefreshOutcome) -> Option<Diagnostic> {
    models::refresh_diagnostic(outcome)
}

fn print_routing_settings_warnings(routing_diagnostics: &[String]) {
    let diagnostics: Vec<Diagnostic> = routing_diagnostics
        .iter()
        .map(|message| Diagnostic::warning("routing-settings", message.as_str()))
        .collect();
    output::print_diagnostics(&diagnostics, false);
}

fn add_routing_diagnostics_json(out: &mut serde_json::Value, routing_diagnostics: &[String]) {
    if !routing_diagnostics.is_empty() {
        out["routing_diagnostics"] = serde_json::json!(routing_diagnostics);
    }
}

fn diagnostics_to_json_entries(diagnostics: &[Diagnostic]) -> Vec<serde_json::Value> {
    diagnostics
        .iter()
        .map(|diagnostic| {
            serde_json::json!({
                "level": diagnostic_level_label(diagnostic.level),
                "code": diagnostic.code,
                "message": diagnostic.message,
                "context": diagnostic.context,
            })
        })
        .collect()
}

fn emit_drained_text_diagnostics(diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        let label = diagnostic_level_label(diagnostic.level);
        eprintln!("{label}: {}", diagnostic.message);
    }
}

fn diagnostic_level_label(level: DiagnosticLevel) -> &'static str {
    match level {
        DiagnosticLevel::Error => "error",
        DiagnosticLevel::Warning => "warning",
        DiagnosticLevel::Info => "info",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use tempfile::TempDir;

    fn write_mars_toml(temp: &TempDir, contents: &str) {
        std::fs::write(temp.path().join("mars.toml"), contents).unwrap();
    }

    #[test]
    fn list_args_parses_no_refresh_models() {
        let args = ListArgs::try_parse_from(["mars", "--no-refresh-models"]).unwrap();
        assert!(args.no_refresh_models);
    }

    #[test]
    fn list_args_parses_refresh_models() {
        let args = ListArgs::try_parse_from(["mars", "--refresh-models"]).unwrap();
        assert!(args.refresh_models);
    }

    #[test]
    fn list_refresh_and_no_refresh_conflict() {
        assert!(
            ListArgs::try_parse_from(["mars", "--refresh-models", "--no-refresh-models"]).is_err()
        );
    }

    #[test]
    fn command_matrix_keeps_aliases_catalog_and_new_list_flags_distinct() {
        for command in [
            "list",
            "aliases",
            "catalog",
            "resolve",
            "prompting",
            "alias",
            "refresh",
        ] {
            assert!(
                ModelsArgs::try_parse_from(["mars", command, "--help"]).is_err(),
                "{command} should have its own help surface"
            );
        }
        assert!(
            ModelsArgs::try_parse_from([
                "mars",
                "list",
                "--all",
                "--live",
                "--harness",
                "codex",
                "--match",
                "gpt-*"
            ])
            .is_ok()
        );
        for command in ["aliases", "catalog"] {
            assert!(ModelsArgs::try_parse_from(["mars", command, "--no-refresh-models"]).is_ok());
            assert!(ModelsArgs::try_parse_from(["mars", command, "--live"]).is_err());
        }
        for flag in [
            "--include",
            "--exclude",
            "--providers",
            "--no-visibility",
            "--catalog",
            "--unavailable",
        ] {
            assert!(
                ModelsArgs::try_parse_from(["mars", "list", flag]).is_err(),
                "{flag}"
            );
        }
    }

    #[test]
    fn resolve_alias_args_parses_no_refresh_models() {
        let args =
            ResolveAliasArgs::try_parse_from(["mars", "opus", "--no-refresh-models"]).unwrap();
        assert!(args.no_refresh_models);
    }

    #[test]
    fn alias_rejects_invalid_harness_at_write_boundary() {
        let temp = TempDir::new().unwrap();
        write_mars_toml(&temp, "[settings]\n");
        let ctx = MarsContext::new(temp.path().to_path_buf()).unwrap();

        let args =
            AddAliasArgs::try_parse_from(["alias", "fast", "gpt-5.3-codex", "--harness", "gemini"])
                .unwrap();

        let err = super::super::models_alias::run(&args, &ctx, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid harness 'gemini'"));
        assert!(err.contains("valid harnesses: claude, codex, pi, opencode, agy"));
    }

    fn passthrough_trace(
        match_evidence: crate::routing::MatchEvidence,
    ) -> crate::routing::RoutingTrace {
        crate::routing::RoutingTrace {
            source: crate::routing::RouteSource::Provider,
            selection_kind: crate::routing::SelectionKind::Auto,
            match_evidence,
            harness: "opencode".to_string(),
            harness_order_position: None,
            candidates_tried: vec!["opencode".to_string()],
            assessments: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    #[test]
    fn passthrough_catalog_warning_omits_warning_for_confirmed_and_constrained_routes() {
        assert!(
            passthrough_catalog_warning(
                "openai/gpt-5.4-mini",
                &passthrough_trace(crate::routing::MatchEvidence::Confirmed)
            )
            .is_none()
        );
        assert!(
            passthrough_catalog_warning(
                "openai/gpt-5.4-mini",
                &passthrough_trace(crate::routing::MatchEvidence::Constrained)
            )
            .is_none()
        );
    }

    #[test]
    fn passthrough_catalog_warning_keeps_warning_for_passthrough_routes() {
        let warning = passthrough_catalog_warning(
            "unknown-model",
            &passthrough_trace(crate::routing::MatchEvidence::Passthrough),
        )
        .expect("passthrough warning expected");
        assert!(warning.contains("not found in catalog"));
    }
}
