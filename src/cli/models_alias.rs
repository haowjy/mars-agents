//! `mars models alias`: add a pinned alias, check it has a route, and optionally put it in
//! agents' lists, in one edit of the config file being written.

use clap::Parser;

use crate::config::OverlayFile;
use crate::config::agent_models::{Placement, place_model};
use crate::config::routing_settings::ResolvedRoutingSettings;
use crate::error::{ConfigError, MarsError};
use crate::harness::host::{CapabilityCollectionOptions, CapabilitySession, NativeAuthCache};
use crate::models::{self, ModelAlias, ModelSpec};
use crate::types::MarsContext;

use super::models::{
    AvailabilityContext, apply_route_to_resolved_alias, model_report,
    route_trace_for_resolved_model_with_probes,
};
use super::models_common::{
    load_merged_aliases, load_project_config_layers_optional, models_cache_ttl_hours,
};

#[derive(Debug, Parser)]
pub struct AddAliasArgs {
    /// Alias name.
    pub name: String,
    /// Model ID to pin.
    pub model_id: String,
    /// Pin the alias to this harness. Without it the alias routes by what the harnesses list.
    #[arg(long)]
    pub harness: Option<String>,
    /// Optional description.
    #[arg(long)]
    pub description: Option<String>,
    /// The alias's `note`: rules or cautions shown with it.
    #[arg(long)]
    pub note: Option<String>,
    /// Add the alias to these agents' `models` lists in the file being written, as an on-request
    /// entry after `...` (comma-separated).
    #[arg(long = "for", value_name = "AGENTS", value_delimiter = ',')]
    pub for_agents: Vec<String>,
    /// With `--for`: place the alias as a backup instead of on-request.
    #[arg(long, requires = "for_agents", conflicts_with = "first")]
    pub backup: bool,
    /// With `--for`: place the alias as the agent's default instead of on-request.
    #[arg(long, requires = "for_agents")]
    pub first: bool,
    /// Write to your user config (`config.toml`, which every project reads) instead of this
    /// root's `mars.toml`.
    #[arg(long)]
    pub user_config: bool,
}

fn invalid(message: String) -> MarsError {
    MarsError::Config(ConfigError::Invalid { message })
}

pub fn run(args: &AddAliasArgs, ctx: &MarsContext, json: bool) -> Result<i32, MarsError> {
    let pinned = args
        .harness
        .as_deref()
        .map(|harness| {
            models::harness::normalize_harness_name(harness).ok_or_else(|| {
                invalid(format!(
                    "invalid harness '{harness}'; valid harnesses: {}",
                    mars_schema::harness::names()
                ))
            })
        })
        .transpose()?;
    let agents = if args.for_agents.is_empty() {
        Vec::new()
    } else {
        super::agents::installed_agent_names(ctx, &args.for_agents)?
    };
    let placement = match (args.first, args.backup) {
        (true, _) => Placement::First,
        (_, true) => Placement::Backup,
        _ => Placement::OnRequest,
    };

    let mut file = OverlayFile::open(&ctx.layout, args.user_config)?;
    // The new routing goes over the entry the file already has, which keeps its other fields.
    let routing = ModelAlias {
        harness: pinned.clone(),
        description: args.description.clone(),
        prompting: None,
        note: args.note.clone(),
        default_effort: None,
        autocompact: None,
        autocompact_pct: None,
        spec: ModelSpec::Pinned {
            model: args.model_id.clone(),
            provider: None,
        },
    };
    let entry = match file.models().get(&args.name) {
        Some(existing) => routing.over(existing),
        None => routing,
    };

    // The route is decided before anything is written: an alias nothing can run is refused.
    let project_config = load_project_config_layers_optional(&ctx.layout)?;
    let mut merged = load_merged_aliases(&ctx.layout, project_config.as_ref())?;
    let effective = match merged.get(&args.name) {
        Some(lower) => entry.over(lower),
        None => entry.clone(),
    };
    merged.insert(args.name.clone(), effective);
    let settings = project_config
        .as_ref()
        .map(|loaded| loaded.effective.settings.clone())
        .unwrap_or_default();
    let mut routing_settings = ResolvedRoutingSettings::from_settings(&settings);
    routing_settings.target_source = project_config
        .as_ref()
        .map(|loaded| loaded.effective.target_source.clone())
        .unwrap_or_default();
    let refresh = models::resolve_models_refresh_control(false, false)?;
    let cache = models::ensure_fresh_with_catalog_providers(
        ctx.layout.store(),
        models_cache_ttl_hours(project_config.as_ref()),
        refresh.catalog_mode,
        &super::models_common::catalog_providers(project_config.as_ref()),
    )
    .map(|(cache, _)| cache)
    .unwrap_or_default();
    let mut session = CapabilitySession::collect(&CapabilityCollectionOptions {
        offline: models::is_mars_offline(),
        probe_refresh: refresh.probe_refresh,
        reread_stale: true,
    });
    let installed = session.installed_harnesses();
    let mut resolved =
        models::resolve_one_static(&args.name, &merged, &cache).ok_or_else(|| {
            invalid(format!(
                "cannot resolve model '{}' for alias `{}`",
                args.model_id, args.name
            ))
        })?;
    let alias = &merged[&args.name];
    let catalog_slugs = models::catalog_model_slugs(&cache);
    let provider_constraint = models::provider_constraint_for_alias(alias);
    let auth = NativeAuthCache::default();
    let trace = route_trace_for_resolved_model_with_probes(
        &super::models::RouteTraceInput {
            preferred_harness: alias.harness.as_deref(),
            auth: &auth,
            model_id: &resolved.model_id,
            provider_for_order: &resolved.provider,
            provider_constraint: provider_constraint.as_deref(),
            installed: &installed,
            catalog_model_slugs: Some(catalog_slugs.as_slice()),
            routing_settings: &routing_settings,
        },
        &mut session,
    );
    apply_route_to_resolved_alias(
        &mut resolved,
        &trace,
        AvailabilityContext {
            installed: &installed,
            routing_settings: &routing_settings,
        },
    );
    let report = model_report(
        &args.name,
        &resolved.model_id,
        "alias",
        &routing_settings,
        &trace,
    );
    if trace.selected_harness().is_empty() {
        let tried = trace.candidates_tried.join(", ");
        let failed_reads: String = trace
            .candidates_tried
            .iter()
            .filter_map(|harness| {
                let (age, error, retry) =
                    session.failed_read(mars_schema::harness::parse(harness)?)?;
                Some(format!(
                    " Reading the model listing of {harness} failed {age}s ago ({error}), so a model \
                     added there may not be seen yet; it is read again in {retry}s."
                ))
            })
            .collect();
        return Err(MarsError::Selection {
            code: "model_candidates_exhausted",
            message: format!(
                "No permitted, runnable harness for model '{}' (tried: {}); nothing was written. \
                 Set the provider up in its harness, or pass `--harness` for a harness that can run it.{failed_reads}",
                resolved.model_id,
                if tried.is_empty() { "none" } else { &tried },
            ),
            report: Box::new(report),
        });
    }

    file.models().insert(args.name.clone(), entry);
    let provider_added = add_missing_provider(&mut file, &settings, &resolved.provider);
    for agent in &agents {
        place_model(
            file.agents().entry(agent.clone()).or_default(),
            &args.name,
            placement,
        );
    }
    file.save(&ctx.layout)?;

    let route = report.selected_attempt().map(|a| a.compact_summary());
    if json {
        super::output::print_json_pretty(&serde_json::json!({
            "status": "ok",
            "alias": args.name,
            "model": args.model_id,
            "harness": pinned,
            "route": route,
            "catalog_providers_added": provider_added,
            "agents": agents,
            "placement": (!agents.is_empty()).then(|| placement.label()),
        }));
    } else {
        println!("Added alias `{}` → {}", args.name, args.model_id);
        super::models::print_route_text(&report);
        if let Some(provider) = &provider_added {
            println!(
                "Added `{provider}` to settings.catalog_providers: the setting lists the providers \
                 Mars chooses from, and the alias's provider was not in it"
            );
        }
        if !agents.is_empty() {
            println!(
                "Added `{}` to the models of {} ({})",
                args.name,
                agents.join(", "),
                placement.label()
            );
        }
    }
    Ok(0)
}

/// When `catalog_providers` is set where this command runs (this file or a layer it merges
/// with) and lacks the alias's provider, the file being written gets it; returns the provider.
/// The list written is this file's own when it has one, else the effective one.
fn add_missing_provider(
    file: &mut OverlayFile,
    effective: &crate::config::Settings,
    provider: &str,
) -> Option<String> {
    let provider = provider.trim();
    if provider.is_empty() || provider.eq_ignore_ascii_case("unknown") {
        return None;
    }
    let listed = file
        .catalog_providers()
        .as_ref()
        .or(effective.catalog_providers.as_ref())?;
    if mars_schema::models::provider_filter(listed)(provider) {
        return None;
    }
    let mut next = listed.clone();
    next.push(provider.to_string());
    *file.catalog_providers() = Some(next);
    Some(provider.to_string())
}
