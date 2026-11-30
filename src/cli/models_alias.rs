//! `mars models alias`: add a pinned alias, check it has a route, and optionally put it in
//! agents' lists, in one edit of the config file being written.

use clap::Parser;

use mars_schema::agent::AgentProfile;

use super::agent_models::{needs_placement, place_model};
use super::models_common::{load_merged_aliases, load_project_config_layers_optional};
use crate::build::policy::{ModelList, PolicyInput, Role, resolve_policy};
use crate::config::{ListSource, OverlayFile};
use crate::error::{ConfigError, MarsError};
use crate::models::{self, ModelAlias, ModelSpec};
use crate::types::MarsContext;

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
    let role = match (args.first, args.backup) {
        (true, _) => Role::Default,
        (_, true) => Role::Backup,
        _ => Role::OnRequest,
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

    // The route is decided before anything is written: an alias nothing can run is refused. It
    // is the route a launch's `-m <alias>` takes.
    let project_config = load_project_config_layers_optional(&ctx.layout)?;
    let mut merged = load_merged_aliases(&ctx.layout, project_config.as_ref())?;
    let effective = match merged.get(&args.name) {
        Some(lower) => entry.over(lower),
        None => entry.clone(),
    };
    merged.insert(args.name.clone(), effective);
    let config = project_config
        .map(|loaded| loaded.effective)
        .unwrap_or_default();
    let profile = crate::build::empty_agent_profile();
    let policy = resolve_policy(
        &config,
        &ctx.layout,
        PolicyInput {
            model_override: Some(&args.name),
            ..PolicyInput::new(&profile, &merged)
        },
        models::resolve_models_refresh_control(false, false)?,
    )
    .map_err(|err| match err {
        MarsError::Selection {
            code,
            message,
            report,
        } => MarsError::Selection {
            code,
            message: format!(
                "{message}. Nothing was written: set the provider up in its harness, or pass \
                 `--harness` for a harness that can run it."
            ),
            report,
        },
        other => other,
    })?;
    let report = policy.routing.route_trace;
    let provider =
        models::resolve_provider_for_alias(&merged[&args.name], &models::ModelsCache::default());

    file.models().insert(args.name.clone(), entry);
    let provider_note = add_missing_provider(
        &mut file,
        ctx,
        config.list_sources.catalog_providers.as_ref(),
        &config.settings,
        provider.as_deref(),
    );
    let mut kept: Vec<(&str, Role)> = Vec::new();
    for (agent, profile) in &agents {
        let current = current_role(&file, agent, profile, &args.name)?;
        if let Some(current) = current
            && !needs_placement(role, Some(current))
        {
            kept.push((agent.as_str(), current));
            continue;
        }
        place_model(
            file.agents().entry(agent.clone()).or_default(),
            &args.name,
            role,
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
            "placement": (!agent_names.is_empty()).then(|| role.label()),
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
                role.label()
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
/// the provider to the list when the file that supplies it (`source`), which wins over every
/// layer below it, is the one this command writes. Any other file is not this command's to
/// write, so it names the file and the line instead.
fn add_missing_provider(
    file: &mut OverlayFile,
    ctx: &MarsContext,
    source: Option<&ListSource>,
    effective: &crate::config::Settings,
    provider: Option<&str>,
) -> Option<ProviderNote> {
    let (Some(provider), Some(listed), Some(source)) =
        (provider, effective.catalog_providers.as_ref(), source)
    else {
        return None;
    };
    if mars_schema::models::provider_filter(listed)(provider) {
        return None;
    }
    let mut next = listed.clone();
    next.push(provider.to_string());
    let written = source.file == file.path(&ctx.layout);
    if written {
        *file.catalog_providers() = Some(next.clone());
    }
    Some(ProviderNote {
        provider: provider.to_string(),
        file: source.file.clone(),
        written,
        line: format!("catalog_providers = {next:?}"),
    })
}

/// The role `alias` has in `agent`'s list as the layers up to this file leave it.
fn current_role(
    file: &OverlayFile,
    agent: &str,
    profile: &AgentProfile,
    alias: &str,
) -> Result<Option<Role>, MarsError> {
    let (layers, default_model) = file.agent_through_here(agent)?;
    let list = ModelList::build(profile, &layers, default_model.as_deref());
    Ok(list
        .entries()
        .iter()
        .find(|entry| entry.token == alias)
        .map(|entry| entry.role))
}
