//! `mars models alias`: add a pinned alias, check it has a route, and optionally put it in
//! agents' lists, in one edit of the config file being written.

use clap::Parser;

use mars_schema::agent::AgentProfile;

use crate::build::policy::{ModelList, Role};
use crate::config::agent_models::{Placement, needs_placement, place_model};
use crate::config::routing_settings::ResolvedRoutingSettings;
use crate::config::{ListSource, OverlayFile};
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
        super::agents::installed_agents(ctx, &args.for_agents)?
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
    let provider_note = add_missing_provider(
        &mut file,
        ctx,
        project_config
            .as_ref()
            .and_then(|loaded| loaded.effective.list_sources.catalog_providers.as_ref()),
        &settings,
        &resolved.provider,
    )?;
    let mut kept: Vec<(&str, Placement)> = Vec::new();
    for (agent, profile) in &agents {
        let current = current_placement(&file, agent, profile, &args.name)?;
        if let Some(current) = current
            && !needs_placement(placement, Some(current))
        {
            kept.push((agent.as_str(), current));
            continue;
        }
        place_model(
            file.agents().entry(agent.clone()).or_default(),
            &args.name,
            placement,
            current,
        );
    }
    file.save(&ctx.layout)?;

    let agent_names: Vec<&str> = agents
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| !kept.iter().any(|(kept, _)| kept == name))
        .collect();
    let route = report.selected_attempt().map(|a| a.compact_summary());
    if json {
        super::output::print_json_pretty(&serde_json::json!({
            "status": "ok",
            "alias": args.name,
            "model": args.model_id,
            "harness": pinned,
            "route": route,
            "catalog_providers_added": provider_note.as_ref().filter(|note| note.written).map(|note| &note.provider),
            "catalog_providers_to_add": provider_note.as_ref().filter(|note| !note.written).map(|note| serde_json::json!({
                "file": note.file,
                "line": note.line,
            })),
            "agents": agent_names,
            "already_listed": kept.iter().map(|(agent, role)| serde_json::json!({"agent": agent, "role": role.label()})).collect::<Vec<_>>(),
            "placement": (!agent_names.is_empty()).then(|| placement.label()),
        }));
    } else {
        println!("Added alias `{}` → {}", args.name, args.model_id);
        super::models::print_route_text(&report);
        match &provider_note {
            Some(note) if note.written => println!(
                "Added `{}` to settings.catalog_providers in {}: the setting lists the providers \
                 Mars chooses from, and the alias's provider was not in it",
                note.provider,
                note.file.display()
            ),
            Some(note) => println!(
                "`{}` is not in settings.catalog_providers, so Mars passes the alias over when it \
                 chooses for you. That list is set in {}, which this command does not write; under \
                 `[settings]` there, write:\n  {}",
                note.provider,
                note.file.display(),
                note.line
            ),
            None => {}
        }
        for (agent, role) in &kept {
            println!(
                "`{}` is already in the models of {agent} as its {}; left as it is",
                args.name,
                role.label()
            );
        }
        if !agent_names.is_empty() {
            println!(
                "Added `{}` to the models of {} ({})",
                args.name,
                agent_names.join(", "),
                placement.label()
            );
        }
    }
    Ok(0)
}

/// What the provider add did, or what it leaves to the person.
struct ProviderNote {
    provider: String,
    file: std::path::PathBuf,
    /// Whether the file now has the provider; otherwise `line` is what to write there.
    written: bool,
    line: String,
}

/// When `catalog_providers` is set where this command runs and lacks the alias's provider, adds
/// the provider to the list in the file that supplies it (`source`), which wins over every layer
/// below it. That file is written when it is the one this command writes, or the project's
/// `mars.toml` under `--user-config`; the user config under no flag and `mars.local.toml` are
/// not this command's to write, so it names the file and the line instead.
fn add_missing_provider(
    file: &mut OverlayFile,
    ctx: &MarsContext,
    source: Option<&ListSource>,
    effective: &crate::config::Settings,
    provider: &str,
) -> Result<Option<ProviderNote>, MarsError> {
    let provider = provider.trim();
    if provider.is_empty() || provider.eq_ignore_ascii_case("unknown") {
        return Ok(None);
    }
    let (Some(listed), Some(source)) = (effective.catalog_providers.as_ref(), source) else {
        return Ok(None);
    };
    if mars_schema::models::provider_filter(listed)(provider) {
        return Ok(None);
    }
    let mut next = listed.clone();
    next.push(provider.to_string());
    let note = |written| ProviderNote {
        provider: provider.to_string(),
        file: source.file.clone(),
        written,
        line: format!("catalog_providers = {next:?}"),
    };
    if source.file == file.path(&ctx.layout) {
        *file.catalog_providers() = Some(next.clone());
        return Ok(Some(note(true)));
    }
    if source.file == ctx.layout.manifest() && matches!(file, OverlayFile::UserConfig { .. }) {
        let mut project = crate::config::load(&ctx.layout)?;
        project.settings.catalog_providers = Some(next.clone());
        crate::config::save(&ctx.layout, &project)?;
        return Ok(Some(note(true)));
    }
    Ok(Some(note(false)))
}

/// The role `alias` has in `agent`'s list as the layers up to this file leave it.
fn current_placement(
    file: &OverlayFile,
    agent: &str,
    profile: &AgentProfile,
    alias: &str,
) -> Result<Option<Placement>, MarsError> {
    let (overlay, default_model) = file.agent_through_here(agent)?;
    let list = ModelList::build(profile, overlay.as_ref(), default_model.as_deref());
    Ok(list
        .entries()
        .iter()
        .find(|entry| entry.token == alias)
        .map(|entry| match entry.role {
            Role::Default => Placement::First,
            Role::Backup => Placement::Backup,
            Role::OnRequest => Placement::OnRequest,
        }))
}
