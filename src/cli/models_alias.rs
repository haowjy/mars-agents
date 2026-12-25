//! `mars models alias`: add a pinned alias, check it has a route, and optionally put it in
//! agents' lists, in one edit of the config file being written.

use clap::Parser;

use mars_schema::agent::AgentProfile;

use super::agent_models::{needs_placement, place_model};
use super::models_common::{Aliases, load_aliases};
use crate::build::policy::{ModelList, PolicyInput, Role, resolve_policy};
use crate::config::{EffectiveProjectConfig, OverlayFile};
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
    let role = match (args.first, args.backup) {
        (true, _) => Role::Default,
        (_, true) => Role::Backup,
        _ => Role::OnRequest,
    };

    let mut file = OverlayFile::open(&ctx.layout, args.user_config)?;
    let agents = if args.for_agents.is_empty() {
        Vec::new()
    } else {
        super::agents::installed_agents(ctx, &file.composed(), &args.for_agents)?
    };
    // The new routing goes over the entry the file already has, which keeps its other fields.
    let routing = ModelAlias {
        harness: pinned.clone(),
        description: args.description.clone(),
        prompting: None,
        note: args.note.clone(),
        append_instructions: None,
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
    file.models().insert(args.name.clone(), entry);

    // The route is decided before anything is written: an alias nothing can run is refused. It
    // is checked on the stack as it will stand, so it is the route a launch's `-m <alias>` takes.
    let config = file.composed();
    let Aliases { merged, dependency } = load_aliases(&ctx.layout, Some(&config.models))?;
    let profile = crate::build::empty_agent_profile();
    let policy = resolve_policy(
        &config,
        &ctx.layout,
        PolicyInput {
            model_override: Some(&args.name),
            ..PolicyInput::new(&profile, &merged, &dependency)
        },
        models::resolve_models_refresh_control(false, false)?,
    )
    .map_err(|err| match err {
        MarsError::Selection {
            code: code @ "model_disabled",
            message,
            report,
        } => MarsError::Selection {
            code,
            message: format!("{message}. Nothing was written."),
            report,
        },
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

    let below = file.composed_through_here();
    let shadowed_by = file.alias_shadowed_by(&args.name);
    let mut kept: Vec<(&str, Role)> = Vec::new();
    for (agent, profile) in &agents {
        let current = current_role(&below, agent, profile, &args.name);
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
            "agents": agent_names,
            "already_listed": kept.iter().map(|(agent, role)| serde_json::json!({"agent": agent, "role": role.label()})).collect::<Vec<_>>(),
            "placement": (!agent_names.is_empty()).then(|| role.label()),
            "shadowed_by": shadowed_by,
        }));
    } else {
        println!("Added alias `{}` → {}", args.name, args.model_id);
        super::models::print_route_text(&report);
        if let Some(file) = &shadowed_by {
            println!(
                "`{}` is also defined in {}, which takes precedence: launches use that one, not this",
                args.name,
                file.display()
            );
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

/// The role `alias` has in `agent`'s list as the layers up to this file leave it.
fn current_role(
    below: &EffectiveProjectConfig,
    agent: &str,
    profile: &AgentProfile,
    alias: &str,
) -> Option<Role> {
    let list = ModelList::build(
        profile,
        below.list_layers(agent),
        below.settings.default_model.as_deref(),
    );
    list.entries()
        .iter()
        .find(|entry| entry.token == alias)
        .map(|entry| entry.role)
}
