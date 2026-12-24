//! `mars agents` — list and inspect agents from the .mars/ canonical store.

use std::path::{Path, PathBuf};

use crate::build::policy::{ModelList, PolicyLayer, Role};
use crate::build::view::{AgentModels, AgentViews, DecidedBy, Row, Selected};
use crate::compiler::native_agent_manifest::read_native_agent_manifest;
use crate::compiler::native_agents::is_native_route;
use crate::config::{ConfigFile, EffectiveProjectConfig};
use crate::content::ContentRoots;
use crate::diagnostic::Diagnostic;
use crate::error::MarsError;
use indexmap::IndexMap;
use mars_schema::HarnessId;
use mars_schema::agent::{AgentMode, AgentProfile};
use mars_schema::frontmatter::SkillsSpec;
use mars_schema::item::ItemKind;
use mars_schema::tool_policy::{ToolAction, ToolRule};

use super::output::{self, shown_messages};

#[derive(serde::Serialize)]
struct AgentEntry {
    name: String,
    description: String,
    mode: String,
    #[serde(rename = "model-invocable")]
    model_invocable: bool,
    scope: String,
    source_path: PathBuf,
    /// Harnesses the last sync installed this agent into natively (`.mars/native-agents.json`).
    #[serde(rename = "native-harnesses")]
    native_harnesses: Vec<String>,
    /// Named in `[settings.meridian.fanout].agents`: spawned through Meridian even where it
    /// is also native.
    fanout: bool,
    /// Agents this one may spawn (the profile's `subagents`).
    subagents: Vec<String>,
}

/// `list --json`: the list entry plus what the agent runs on, from cached data.
#[derive(serde::Serialize)]
struct ListedAgent<'a> {
    #[serde(flatten)]
    entry: &'a AgentEntry,
    /// The configured default as a launch would route it with no harness probe and no network.
    default: Selected,
    /// The agent's list of models in `show`'s row shape, assessed with no harness probe.
    models: Vec<Row>,
    /// The entries `[settings] disabled-models` keeps out of `models`, in the same shape.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    disabled_models: Vec<Row>,
}

/// `show --json`: the list entry plus the launch-profile fields only `show` reports.
#[derive(serde::Serialize)]
struct AgentDetail<'a> {
    #[serde(flatten)]
    entry: &'a AgentEntry,
    #[serde(rename = "user-invocable")]
    user_invocable: bool,
    harness: &'a str,
    /// The list's default; empty when the agent has none.
    model: &'a str,
    /// What a launch started now would run on, probes included.
    selected: Selected,
    /// The agent's list of models with the config's `[agents.<name>]` applied, in order.
    models: Vec<Row>,
    /// The entries `[settings] disabled-models` keeps out of `models`, in the same shape.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    disabled_models: Vec<Row>,
    /// Effective `cross-family` categories: `[agents.<name>]`, else `[settings]`, else the profile.
    #[serde(rename = "cross-family")]
    cross_family: Vec<String>,
    /// The layer and file that set `cross-family`; `null` when nothing does.
    #[serde(rename = "cross-family-decided-by")]
    cross_family_decided_by: Option<DecidedBy>,
    skills: Vec<String>,
    skills_structured: &'a SkillsSpec,
    approval: &'a str,
    sandbox: &'a str,
    network: &'a str,
    effort: &'a str,
    rules: &'a [ToolRule],
    /// Deprecated: derived from `rules`; cannot carry `ask`, `*` or the capability.
    tools: Vec<String>,
    #[serde(rename = "disallowed-tools")]
    disallowed_tools: Vec<String>,
    /// What a text run prints on stderr.
    warnings: Vec<&'a str>,
}

/// Arguments for `mars agents`.
#[derive(Debug, clap::Args)]
pub struct AgentsArgs {
    /// A host's bundle directory (`agents/<name>.md`, `skills/<name>/SKILL.md`), read in place
    /// for host-won items and names no sync recorded.
    #[arg(long, value_name = "DIR", global = true)]
    pub provided_root: Option<PathBuf>,

    /// Leave an item of the `--provided-root` bundle out, by name (`explorer`) or by path in the
    /// bundle (`agents/explorer.md`, `skills/<name>`); repeatable. Needs `--provided-root`,
    /// checked by the lookup: clap's `requires` on a global flag refuses valid orders such as
    /// `agents --provided-root DIR list --exclude-provided NAME`.
    #[arg(
        long = "exclude-provided",
        value_name = "NAME",
        action = clap::ArgAction::Append,
        global = true
    )]
    pub exclude_provided: Vec<String>,

    /// Filter by mode (primary or subagent).
    ///
    /// Global so it is accepted both as `mars agents --mode ...` and on the
    /// `list` subcommand (`mars agents list --mode ...`).
    #[arg(long, global = true)]
    pub mode: Option<String>,

    /// Filter to model-invocable agents only.
    #[arg(long, global = true)]
    pub model_invocable: bool,

    /// Filter by source name.
    #[arg(long, global = true)]
    pub source: Option<String>,

    /// Exclude a harness from the route (repeatable), as on `build launch-bundle`; cannot
    /// expand configured targets. Reads `--json` of `list` and `show`.
    #[arg(long = "exclude-harness", value_parser = super::build::parse_harness, action = clap::ArgAction::Append, global = true)]
    pub excluded_harnesses: Vec<HarnessId>,

    /// Spawning session's model ID, used when an agent sets `cross-family`.
    #[arg(long, value_name = "MODEL", global = true)]
    pub spawner_model: Option<String>,

    /// Print each agent's model list as the `[agents.NAME]` lines to paste into a config file:
    /// `project` (`mars.toml`, the default), `user` (`config.toml`, read by every project) or
    /// `local` (`mars.local.toml`).
    #[arg(
        long,
        value_name = "FILE",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "project",
        global = true
    )]
    pub as_config: Option<ConfigFile>,

    #[command(subcommand)]
    pub command: Option<AgentsCommand>,
}

#[derive(Debug, clap::Subcommand)]
pub enum AgentsCommand {
    /// List all agents (same as bare `mars agents`).
    List,
    /// Show full metadata for a named agent.
    Show {
        /// Agent name.
        name: String,
    },
    /// Write an agent's `models` line in the config file for this level.
    Set {
        /// Agent name.
        name: String,
        /// The agent's models, default first (comma-separated). `...` stands for the list the
        /// layer below produces.
        #[arg(long, required = true, value_delimiter = ',', value_name = "MODELS")]
        models: Vec<String>,
        /// Write to your user config (`config.toml`, which every project reads) instead of this
        /// root's `mars.toml`.
        #[arg(long)]
        user_config: bool,
    },
}

/// Run `mars agents`.
pub fn run(args: &AgentsArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    if args.as_config.is_some() {
        let refused = if json {
            Some("--as-config prints TOML; leave out --json")
        } else if matches!(args.command, Some(AgentsCommand::Set { .. })) {
            Some("--as-config prints a line for `list` or `show`; `set` writes one")
        } else {
            None
        };
        if let Some(message) = refused {
            return Err(MarsError::InvalidRequest {
                message: message.to_string(),
            });
        }
    }
    match &args.command {
        Some(AgentsCommand::List) => run_list(args, ctx, json),
        Some(AgentsCommand::Show { name }) => run_show(name, ctx, json, args),
        Some(AgentsCommand::Set {
            name,
            models,
            user_config,
        }) => run_set(name, models, *user_config, ctx, json),
        None => run_list(args, ctx, json),
    }
}

/// An agent visible from the roots, parsed, with the list entry built from it.
struct VisibleAgent {
    profile: AgentProfile,
    entry: AgentEntry,
    /// File stem, matched by `show` alongside the profile name.
    stem: String,
}

/// Agents visible from the roots whose file parses; unreadable ones are skipped with a
/// warning on `warnings`. `source` filters before reading, so filtering never reveals a shadowed
/// fallback.
/// A config the bundle cannot read fails here: guessing "not fanout" would send fanout agents
/// to the harness's own tool.
fn visible_agents(
    roots: &ContentRoots,
    config: &EffectiveProjectConfig,
    source: Option<&str>,
    warnings: &mut Vec<Diagnostic>,
) -> Result<Vec<VisibleAgent>, MarsError> {
    let visible = roots.visible_items(ItemKind::Agent)?;
    warnings.extend(visible.warnings);
    let fanout = config.settings.meridian_fanout_agents();
    let native = read_native_agent_manifest(roots.primary_mars_dir());

    let mut agents = Vec::new();
    for crate::content::VisibleItem {
        scope,
        source: item_source,
        disk_path,
    } in visible.items
    {
        if source.is_some_and(|source| item_source.as_deref() != Some(source)) {
            continue;
        }
        let content = match std::fs::read_to_string(&disk_path) {
            Ok(c) => c,
            Err(err) => {
                warnings.push(Diagnostic::warning(
                    "content-skipped",
                    format!("skipping {}: {err}", disk_path.display()),
                ));
                continue;
            }
        };
        let profile = match mars_schema::agent::read(&content).into_fields() {
            Ok(profile) => profile,
            Err(why) => {
                warnings.push(Diagnostic::warning(
                    "content-skipped",
                    format!("skipping {}: {why}", disk_path.display()),
                ));
                continue;
            }
        };
        let stem = path_stem(&disk_path);
        let name = profile.name.clone().unwrap_or_else(|| stem.clone());
        let mode = profile.mode.as_ref().unwrap_or(&AgentMode::Subagent);
        // A primary is launched as its own session and a fan-out agent through `meridian spawn`,
        // never through a harness's agent tool: neither names a native route even where
        // `every_agent = true` wrote its file.
        let native_harnesses = if is_native_route(&name, Some(mode), fanout) {
            native.get(&name).cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        let entry = AgentEntry {
            native_harnesses,
            fanout: fanout.iter().any(|f| f.eq_ignore_ascii_case(&name)),
            subagents: profile.subagents.clone(),
            description: profile.description.clone().unwrap_or_default(),
            mode: mode.as_str().to_string(),
            model_invocable: profile.model_invocable,
            scope: scope.as_str().to_string(),
            source_path: disk_path,
            name,
        };
        agents.push(VisibleAgent {
            profile,
            entry,
            stem,
        });
    }
    Ok(agents)
}

fn run_list(args: &AgentsArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let roots = ContentRoots::new(
        &ctx.layout,
        args.provided_root.as_deref(),
        &args.exclude_provided,
    )?;
    let mut warnings = Vec::new();
    let config = crate::build::load_effective_project_config_or_default(&ctx.layout)?;
    let mut agents: Vec<VisibleAgent> =
        visible_agents(&roots, &config, args.source.as_deref(), &mut warnings)?
            .into_iter()
            .filter(|agent| {
                args.mode
                    .as_ref()
                    .is_none_or(|mode| agent.entry.mode == *mode)
            })
            .filter(|agent| !args.model_invocable || agent.entry.model_invocable)
            .collect();
    agents.sort_by(|a, b| a.entry.name.cmp(&b.entry.name));

    // Cached data only: a cold catalog leaves an alias with no model ID instead of fetching.
    let cached = crate::models::resolve_models_refresh_control(false, true)?;
    let mut views = AgentViews::new(
        ctx,
        &config,
        &args.excluded_harnesses,
        args.spawner_model.as_deref(),
        cached,
        false,
    )?;
    if let Some(file) = args.as_config {
        output::print_diagnostics(&warnings, false);
        let blocks = agents
            .iter()
            .map(|agent| {
                super::agent_models::as_config(
                    &mut views,
                    &ctx.layout,
                    &config,
                    file,
                    &agent.entry.name,
                    &agent.profile,
                    &agent.entry.source_path,
                )
            })
            .collect::<Result<Vec<_>, MarsError>>()?;
        print!("{}", blocks.join("\n"));
        return Ok(0);
    }
    let listed = agents
        .iter()
        .map(|agent| {
            let list = views.list(&agent.entry.name, &agent.profile);
            let assessed = views.assess(
                &agent.entry.name,
                &agent.profile,
                &list,
                &agent.entry.source_path,
                false,
            )?;
            Ok(ListedAgent {
                entry: &agent.entry,
                default: assessed.selected,
                models: assessed.models,
                disabled_models: assessed.disabled,
            })
        })
        .collect::<Result<Vec<_>, MarsError>>()?;
    if json {
        output::print_json(&serde_json::json!({
            "agents": listed,
            "warnings": shown_messages(&warnings),
        }));
    } else {
        output::print_diagnostics(&warnings, false);
        let runs_on: Vec<String> = listed.iter().map(runs_on).collect();
        let rows: Vec<_> = listed
            .iter()
            .zip(&runs_on)
            .map(|(agent, runs_on)| output::CatalogRow {
                name: &agent.entry.name,
                kind: &agent.entry.mode,
                model_invocable: agent.entry.model_invocable,
                scope: &agent.entry.scope,
                runs_on: Some(runs_on),
                description: &agent.entry.description,
            })
            .collect();
        output::print_catalog_table(&rows, "MODE", "no agents");
        print_left_out(&listed);
    }
    Ok(0)
}

fn run_show(
    name: &str,
    ctx: &super::MarsContext,
    json: bool,
    args: &AgentsArgs,
) -> Result<i32, MarsError> {
    let roots = ContentRoots::new(
        &ctx.layout,
        args.provided_root.as_deref(),
        &args.exclude_provided,
    )?;
    let mut warnings = Vec::new();
    let config = crate::build::load_effective_project_config_or_default(&ctx.layout)?;
    let found = visible_agents(&roots, &config, None, &mut warnings)?
        .into_iter()
        .find(|agent| {
            agent.stem.eq_ignore_ascii_case(name) || agent.entry.name.eq_ignore_ascii_case(name)
        });
    let Some(VisibleAgent { profile, entry, .. }) = found else {
        return Err(not_found(&roots, name).with_diagnostics(warnings));
    };

    let mut views = AgentViews::new(
        ctx,
        &config,
        &args.excluded_harnesses,
        args.spawner_model.as_deref(),
        crate::models::ModelsRefreshControl::background(),
        true,
    )?;
    if let Some(file) = args.as_config {
        output::print_diagnostics(&warnings, false);
        print!(
            "{}",
            super::agent_models::as_config(
                &mut views,
                &ctx.layout,
                &config,
                file,
                &entry.name,
                &profile,
                &entry.source_path,
            )?
        );
        return Ok(0);
    }
    let list = views.list(&entry.name, &profile);
    let model = list
        .default_entry()
        .map_or("", |entry| entry.token.as_str());
    let AgentModels {
        selected,
        models,
        disabled,
    } = views.assess(&entry.name, &profile, &list, &entry.source_path, true)?;
    // What a launch runs with: the profile with the config's `[agents.NAME]` applied. With no
    // route there is no launch to read, so each field falls back to the overlay, then the profile.
    let overlay = config.agents.get(&entry.name);
    let execution = selected.execution.as_ref();
    let harness = overlay
        .and_then(|overlay| overlay.harness.as_deref())
        .map(str::trim)
        .filter(|harness| !harness.is_empty())
        .or(profile.harness.as_ref().map(|h| h.as_str()))
        .unwrap_or("");
    let approval = execution.map_or(
        overlay
            .and_then(|o| o.approval.as_deref())
            .or(profile.approval.as_ref().map(|a| a.as_str())),
        |e| e.approval.as_deref(),
    );
    let sandbox = execution.map_or(
        overlay
            .and_then(|o| o.sandbox.as_deref())
            .or(profile.sandbox.as_ref().map(|s| s.as_str())),
        |e| e.sandbox.as_deref(),
    );
    let network = execution.map_or(
        overlay
            .and_then(|o| o.network.as_ref())
            .map(|n| n.as_str())
            .or(profile.network.as_ref().map(|n| n.as_str())),
        |e| e.network.mode.as_ref().map(|mode| mode.as_str()),
    );
    let effort = execution.map_or(
        overlay
            .and_then(|o| o.effort)
            .map(|e| e.as_str())
            .or(profile.effort.as_ref().map(|e| e.as_str())),
        |e| e.effort.as_deref(),
    );
    let (approval, sandbox, network, effort) = (
        approval.unwrap_or("").to_owned(),
        sandbox.unwrap_or("").to_owned(),
        network.unwrap_or("").to_owned(),
        effort.unwrap_or("").to_owned(),
    );

    let effective = crate::build::policy::effective_cross_family(&profile, overlay, &config);
    let cross_family_decided_by = effective.layer.map(|layer| DecidedBy {
        layer: layer.label(),
        path: match layer {
            PolicyLayer::Profile => Some(entry.source_path.clone()),
            PolicyLayer::Overlay | PolicyLayer::Settings => effective.file.map(Path::to_path_buf),
        },
    });
    let cross_family = effective.categories;

    if json {
        output::print_json(&AgentDetail {
            entry: &entry,
            user_invocable: profile.user_invocable,
            harness,
            model,
            selected,
            models,
            disabled_models: disabled,
            cross_family,
            cross_family_decided_by,
            skills: profile.skills.all(),
            skills_structured: &profile.skills,
            approval: &approval,
            sandbox: &sandbox,
            network: &network,
            effort: &effort,
            rules: &profile.tools.rules,
            tools: profile.tools.rendered(ToolAction::Allow),
            disallowed_tools: profile.tools.rendered(ToolAction::Deny),
            warnings: shown_messages(&warnings),
        });
    } else {
        output::print_diagnostics(&warnings, false);
        println!("name:        {}", entry.name);
        println!("description: {}", entry.description);
        println!("mode:        {}", entry.mode);
        println!("model-invocable: {}", entry.model_invocable);
        println!("user-invocable:  {}", profile.user_invocable);
        print_str_list("native-harnesses", &entry.native_harnesses);
        println!("fanout:      {}", entry.fanout);
        println!("harness:     {harness}");
        println!("model:       {model}");
        if let Some(DecidedBy { layer, path }) = &cross_family_decided_by {
            let categories = if cross_family.is_empty() {
                "off".to_string()
            } else {
                cross_family.join(", ")
            };
            let from = path.as_deref().map_or(String::new(), |path| {
                format!("   [{layer}: {}]", path.display())
            });
            println!("cross-family: {categories}{from}");
        }
        print_selected(&selected);
        print_rows(&models);
        for row in &disabled {
            let why = disabled_reason(row);
            // The lines above already say why a disabled default, or a whole list, can't run.
            let said = [&selected.fell_back_message, &selected.error]
                .into_iter()
                .flatten()
                .any(|line| line.contains(why));
            if !said {
                println!("  left out `{}`: {why}", row.model);
            }
        }
        print_append_instructions(&selected, &models);
        println!("approval:    {approval}");
        println!("sandbox:     {sandbox}");
        println!("network:     {network}");
        println!("effort:      {effort}");
        println!("scope:       {}", entry.scope);
        println!("source_path: {}", entry.source_path.display());
        print_str_list("skills.load", &profile.skills.load);
        print_str_list("skills.available", &profile.skills.available);
        print_str_list("subagents", &entry.subagents);
        print_str_list("tool-rules", &profile.tools.describe());
    }
    Ok(0)
}

fn print_selected(selected: &Selected) {
    let mut line = format!(
        "runs on:     {}",
        selected
            .model
            .as_deref()
            .unwrap_or("(the harness's default model)")
    );
    if let Some(id) = &selected.model_id {
        line.push_str(&format!(" ({id})"));
    }
    match &selected.harness {
        Some(harness) => line.push_str(&format!(" · {harness}")),
        None => line.push_str(" · no harness"),
    }
    if let Some(effort) = &selected.effort {
        line.push_str(&format!(" · {effort}"));
    }
    if let Some(DecidedBy {
        layer,
        path: Some(path),
    }) = &selected.decided_by
    {
        line.push_str(&format!("   [{layer}: {}]", path.display()));
    }
    println!("{line}");
    if let Some(from) = &selected.fell_back_from {
        if selected.fell_back_reason.as_deref() == Some("cross_family_lab") {
            println!("             replaces default `{from}` (same lab as the spawner's model)");
        } else if let Some(why) = &selected.fell_back_message {
            let default = if from.is_empty() {
                "the harness's default model".to_string()
            } else {
                format!("default `{from}`")
            };
            println!("             replaces {default}: {why}");
        } else {
            println!("             the default `{from}` did not route; this backup replaces it");
        }
    }
    if let Some(error) = &selected.error {
        println!("             {error}");
    }
}

fn print_append_instructions(selected: &Selected, rows: &[Row]) {
    super::models_common::print_instruction_block(
        "append-instructions:",
        &selected.append_instructions,
        &selected.replaced_append_instructions,
        "",
    );
    for row in rows {
        if selected.model.as_deref() == Some(row.model.as_str()) {
            continue;
        }
        if row.append_instructions.is_empty() && row.replaced_append_instructions.is_empty() {
            continue;
        }
        super::models_common::print_instruction_block(
            &format!("append-instructions ({}):", row.model),
            &row.append_instructions,
            &row.replaced_append_instructions,
            "",
        );
    }
}

/// The model and harness an agent runs on, for `list`'s table.
fn runs_on(agent: &ListedAgent<'_>) -> String {
    let selected = &agent.default;
    let model = selected.model.as_deref().unwrap_or("(harness default)");
    match &selected.harness {
        Some(harness) => format!("{model} · {harness}"),
        None if agent.disabled_models.iter().any(|row| row.model == model) => {
            format!("{model} (disabled) · no harness")
        }
        None => format!("{model} · no harness"),
    }
}

/// Under `list`'s table, a line for each disabled model: whose default it is, how many agents
/// list it, and what disabled it.
fn print_left_out(listed: &[ListedAgent<'_>]) {
    let mut left_out: IndexMap<(&str, &str), (usize, Vec<&str>)> = IndexMap::new();
    for agent in listed {
        for row in &agent.disabled_models {
            let (agents, default_of) = left_out
                .entry((&row.model, disabled_reason(row)))
                .or_default();
            *agents += 1;
            if row.role == Role::Default.label() {
                default_of.push(&agent.entry.name);
            }
        }
    }
    for ((model, why), (agents, default_of)) in left_out {
        let s = if agents == 1 { "" } else { "s" };
        let default_of = if default_of.is_empty() {
            String::new()
        } else {
            format!(", the default of {}", default_of.join(", "))
        };
        println!("left out `{model}` (listed by {agents} agent{s}{default_of}): {why}");
    }
}

/// The entries and files that disabled the row's model.
fn disabled_reason(row: &Row) -> &str {
    row.reason
        .as_ref()
        .map_or("", |reason| reason.message.as_str())
}

/// A long description's first sentence: a row shows that much, `--json` the rest.
fn first_sentence(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = text
        .match_indices(['.', '!', '?'])
        .find(|(at, _)| text[at + 1..].starts_with(' ') || at + 1 == text.len())
        .map_or(text.len(), |(at, _)| at + 1);
    text[..end].to_string()
}

fn print_rows(rows: &[Row]) {
    for row in rows {
        let mut line = format!(
            "  {:<12} {:<10} {:<9} {:<7}",
            row.model,
            row.role,
            row.harness.as_deref().unwrap_or(""),
            row.effort.as_deref().unwrap_or("")
        );
        let description = row.when.as_deref().or(row.description.as_deref());
        let text = output::with_note(
            &description.map(first_sentence).unwrap_or_default(),
            row.note.as_deref(),
        );
        line.push_str(&format!(" {text}"));
        if let Some(reason) = &row.reason {
            line.push_str(&format!("  [{}]", reason.message));
        }
        println!("{}", line.trim_end());
    }
}

/// The installed agents the names match (by name or file stem), each with its profile. The name
/// is spelled as the agent names itself: the key its `[agents.<name>]` overlay is read under. A
/// name no agent has fails.
pub(super) fn installed_agents(
    ctx: &super::MarsContext,
    config: &EffectiveProjectConfig,
    names: &[String],
) -> Result<Vec<(String, AgentProfile)>, MarsError> {
    let roots = ContentRoots::new(&ctx.layout, None, &[])?;
    let mut warnings = Vec::new();
    let visible = visible_agents(&roots, config, None, &mut warnings)?;
    output::print_diagnostics(&warnings, false);
    names
        .iter()
        .map(|name| {
            let name = name.trim();
            visible
                .iter()
                .find(|agent| {
                    agent.stem.eq_ignore_ascii_case(name)
                        || agent.entry.name.eq_ignore_ascii_case(name)
                })
                .map(|agent| (agent.entry.name.clone(), agent.profile.clone()))
                .ok_or_else(|| not_found(&roots, name))
        })
        .collect()
}

fn run_set(
    name: &str,
    models: &[String],
    user_config: bool,
    ctx: &super::MarsContext,
    json: bool,
) -> Result<i32, MarsError> {
    let mut file = crate::config::OverlayFile::open(&ctx.layout, user_config)?;
    let config = file.composed();
    let [(agent, profile)] = installed_agents(ctx, &config, &[name.to_string()])?
        .try_into()
        .expect("one name");
    refuse_unknown_models(ctx, &config, models)?;
    let overlay = file.agents().entry(agent.clone()).or_default();
    let drops = super::agent_models::set_models(overlay, models);
    // A line with no `...` replaces the list below whole, so a `model` beside it applies to nothing.
    let inert_model = overlay
        .models
        .as_ref()
        .is_some_and(|items| !items.contains(&mars_schema::model_policy::ModelsItem::Rest))
        .then(|| overlay.model.take())
        .flatten();
    let settings = super::agent_models::entry_settings(overlay);
    let below = file.composed_through_here();
    let list = ModelList::build(&profile, below.list_layers(&agent), None);
    // The mark can be the line's own or one a file below or the package set.
    let on_request: Vec<&str> = (list.entries().iter())
        .filter(|entry| entry.role == Role::OnRequest)
        .map(|entry| entry.token.as_str())
        .filter(|token| models.iter().any(|named| named.trim() == *token))
        .collect();
    file.save(&ctx.layout)?;
    if json {
        output::print_json(&serde_json::json!({
            "status": "ok",
            "agent": agent,
            "models": models,
            "removed_model": inert_model,
            "kept_drops": drops,
            "kept_settings": settings
                .iter()
                .map(|(model, settings)| serde_json::json!({"model": model, "settings": settings}))
                .collect::<Vec<_>>(),
            "on_request": on_request,
        }));
    } else {
        println!("Set the models of `{agent}` to {}", models.join(", "));
        if !drops.is_empty() {
            println!(
                "Kept the line's `drop` of {}: the new line keeps `...`, so the drop still applies",
                drops.join(", ")
            );
        }
        let path = file.path(&ctx.layout);
        for (model, settings) in &settings {
            let settings: Vec<String> = (settings.iter())
                .map(|(key, value)| format!("{key} = {value}"))
                .collect();
            println!(
                "Kept the settings `{model}` already had: {}. Edit {} to remove them",
                super::agent_models::one_line(&settings.join(", ")),
                path.display()
            );
        }
        for model in on_request {
            println!(
                "`{model}` stays on request, so it is not a backup: to make it one, set `no-fallback = false` on it in {}",
                path.display()
            );
        }
        if let Some(model) = inert_model {
            println!(
                "Removed `model = \"{model}\"` from [agents.{agent}]: the new list replaces the list below, so `model` no longer applied"
            );
        }
    }
    Ok(0)
}

/// The first name in `models` that is neither an alias nor a model the cached catalog lists.
/// A catalog that lists nothing cannot say, so it refuses nothing.
fn refuse_unknown_models(
    ctx: &super::MarsContext,
    config: &EffectiveProjectConfig,
    models: &[String],
) -> Result<(), MarsError> {
    let aliases = super::models_common::load_merged_aliases(&ctx.layout, Some(&config.models))?;
    let providers = (config.settings.catalog_providers.clone())
        .unwrap_or_else(crate::models::default_catalog_providers);
    let cache = crate::models::read_cache(ctx.layout.store(), &providers).unwrap_or_default();
    match models.iter().map(|token| token.trim()).find(|token| {
        *token != mars_schema::model_policy::MODELS_SPLICE
            && crate::models::names_no_model(token, &aliases, &cache)
    }) {
        Some(token) => Err(MarsError::Config(crate::error::ConfigError::Invalid {
            message: crate::models::no_such_model(token),
        })),
        None => Ok(()),
    }
}

fn print_str_list(label: &str, items: &[String]) {
    if items.is_empty() {
        println!("{label}:        (none)");
    } else {
        println!("{label}:        {}", items.join(", "));
    }
}

fn path_stem(path: &std::path::Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string()
}

/// `show`'s error for a name no visible agent matches: renamed when sync renamed it on a
/// collision, so the caller learns which names to use instead.
fn not_found(roots: &ContentRoots, name: &str) -> MarsError {
    roots
        .agent(name)
        .require(ItemKind::Agent, name)
        .err()
        .unwrap_or_else(|| crate::content::not_found(ItemKind::Agent, name, &[]))
}

#[cfg(test)]
mod filter_flag_tests {
    use crate::cli::{Cli, Command};
    use clap::Parser;

    fn agents_args(args: &[&str]) -> super::AgentsArgs {
        match Cli::try_parse_from(args).expect("should parse").command {
            Command::Agents(a) => a,
            other => panic!("expected agents command, got {other:?}"),
        }
    }

    #[test]
    fn mode_filter_populates_on_both_bare_and_list_forms() {
        // The `list` subcommand form is the discoverable one and must work.
        for args in [
            ["mars", "agents", "list", "--mode", "subagent"].as_slice(),
            ["mars", "agents", "--mode", "subagent", "list"].as_slice(),
            ["mars", "agents", "--mode", "subagent"].as_slice(),
        ] {
            let parsed = agents_args(args);
            // Value must actually populate (run_list reads args.mode), not merely parse.
            assert_eq!(parsed.mode.as_deref(), Some("subagent"), "args: {args:?}");
        }
    }

    #[test]
    fn source_filter_populates_on_list_form() {
        let parsed = agents_args(&["mars", "agents", "list", "--source", "core"]);
        assert_eq!(parsed.source.as_deref(), Some("core"));
    }
}
