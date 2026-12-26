pub(crate) mod agent_rules;
pub mod plugin;
pub mod policy;
pub mod prompt;
pub(crate) mod view;

use std::path::PathBuf;

use crate::compiler::agents::{agy_permission, opencode_permission};
use crate::content::ContentRoots;
use mars_schema::HarnessId;
use mars_schema::launch_bundle::{
    CapabilityNativeSpec, LAUNCH_BUNDLE_VERSION, LaunchBundle, NativeStatus as BundleNativeStatus,
    PromptSurface, Root, RootKind as BundleRootKind, ScaffoldSlots, Skills, ToolRuleSpec,
    ToolsSpec,
};
use mars_schema::tool_policy::ToolAction;
use mars_schema::tool_project::{
    NativeStatus as ProjectedNativeStatus, RuleKind, project, project_platform_capability,
};
use policy::{InheritedDefaults, PolicyInput, resolve_policy};
use prompt::compile_prompt_surface;

use crate::cli::MarsContext;
use crate::config::EffectiveProjectConfig;
use crate::diagnostic::Diagnostic;
use crate::error::{ConfigError, MarsError};
use mars_schema::agent::{AgentProfile, EffortRequest};
use mars_schema::frontmatter::SkillsSpec;
use mars_schema::network::{NetworkHost, NetworkPolicy};

pub struct LaunchBundleRequest {
    pub agent: Option<String>,
    /// A host's bundle directory, read in place for host-won items and unrecorded names; see `ContentRoots`.
    pub provided_root: Option<PathBuf>,
    /// The provided root's items the host left out (`--exclude-provided`).
    pub provided_exclude: Vec<String>,
    pub model: Option<String>,
    pub literal_model: bool,
    pub harness: Option<String>,
    pub excluded_harnesses: Vec<mars_schema::HarnessId>,
    pub effort: Option<EffortRequest>,
    pub config_effort: Option<EffortRequest>,
    pub approval: Option<String>,
    pub sandbox: Option<String>,
    pub inherited: InheritedDefaults,
    pub network: Option<NetworkPolicy>,
    pub network_allow: Vec<NetworkHost>,
    pub network_deny: Vec<NetworkHost>,
    pub extra_skills: Vec<String>,
    /// Replaces the agent's profile and overlay tool rules; see `--agent-tool-rules`.
    pub agent_tool_rules: Option<Vec<mars_schema::tool_policy::ToolRule>>,
    /// The spawning session's model ID, when known (from `--spawner-model`).
    pub spawner_model: Option<String>,
    pub models_refresh: crate::models::ModelsRefreshControl,
}

pub fn build_launch_bundle(
    ctx: &MarsContext,
    mut request: LaunchBundleRequest,
) -> Result<LaunchBundle, MarsError> {
    let mut seen = std::collections::HashSet::new();
    request
        .excluded_harnesses
        .retain(|harness| seen.insert(*harness));
    // Everything found while building. The bundle carries the messages of those that are shown
    // without being asked; failures return an error instead.
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut profile: AgentProfile;
    let agent_body: Option<String>;
    let agent_source_path: Option<PathBuf>;
    let content_roots = ContentRoots::new(
        &ctx.layout,
        request.provided_root.as_deref(),
        &request.provided_exclude,
    )?;
    diagnostics.extend(content_roots.warnings().iter().cloned());

    if let Some(agent) = request.agent.as_deref() {
        let agent_path = content_roots
            .agent(agent)
            .require(mars_schema::item::ItemKind::Agent, agent)?;
        let agent_content =
            std::fs::read_to_string(&agent_path).map_err(|source| MarsError::Io {
                operation: "read launch bundle agent".to_string(),
                path: agent_path.clone(),
                source,
            })?;

        let valid = mars_schema::agent::read(&agent_content)
            .into_valid()
            .map_err(|error| {
                MarsError::Config(ConfigError::Invalid {
                    message: format!(
                        "agent `{agent}` has invalid frontmatter in {}: {}",
                        agent_path.display(),
                        error.message()
                    ),
                })
            })?;

        diagnostics.extend(valid.warnings.iter().map(|diag| {
            Diagnostic::from_schema(diag, format!("agent `{agent}`: {}", diag.message()))
        }));
        agent_body = Some(valid.body);
        agent_source_path = Some(agent_path);
        profile = valid.fields;
    } else {
        profile = empty_agent_profile();
        agent_body = None;
        agent_source_path = None;
    }

    let effective_project_config = load_effective_project_config_or_default(&ctx.layout)?;
    if let Some(diagnostic) = crate::diagnostic::compatibility_preflight(
        effective_project_config
            .settings
            .min_mars_version
            .as_deref(),
    )
    .map_err(|message| ConfigError::Invalid { message })?
    {
        return Err(ConfigError::Invalid {
            message: format!("[{}] {}", diagnostic.code, diagnostic.message),
        }
        .into());
    }
    // The floor warning is for the author, in `mars check` and `mars sync`; Meridian prints
    // `warnings[]` at every launch.
    diagnostics.extend(
        effective_project_config
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code != "min-mars-version-low")
            .cloned(),
    );
    let overlay = request
        .agent
        .as_deref()
        .and_then(|agent| effective_project_config.agents.get(agent))
        .map(|overlay| &overlay.tools);
    let effective_tools = match request.agent_tool_rules.take() {
        Some(rules) => crate::compiler::effective_tools::effective_tools_for_rules(
            &effective_project_config.settings.tools,
            rules,
            overlay,
        ),
        None => crate::compiler::effective_tools::effective_tools(
            &effective_project_config.settings.tools,
            &profile.tools,
            overlay,
        ),
    };
    profile.tools = effective_tools;
    let profile_file = agent_source_path
        .as_ref()
        .map(|path| path.display().to_string());
    let aliases =
        crate::models::Aliases::load(&ctx.layout, Some(&effective_project_config.models))?;

    let policy = resolve_policy(
        &effective_project_config,
        &ctx.layout,
        PolicyInput {
            aliases: &aliases,
            agent: request.agent.as_deref(),
            profile: &profile,
            profile_file: profile_file.as_deref(),
            model_override: request.model.as_deref(),
            literal_model: request.literal_model,
            harness_override: request.harness.as_deref(),
            target_harness: None,
            excluded_harnesses: &request.excluded_harnesses,
            effort_override: request.effort,
            config_effort: request.config_effort,
            approval_override: request.approval.as_deref(),
            sandbox_override: request.sandbox.as_deref(),
            inherited: &request.inherited,
            network_override: request.network.as_ref(),
            network_allow: &request.network_allow,
            network_deny: &request.network_deny,
            spawner_model: request.spawner_model.as_deref(),
        },
        request.models_refresh,
    )?;

    diagnostics.extend(
        policy
            .warnings
            .into_iter()
            .map(|warning| Diagnostic::warning("launch.warning", warning)),
    );

    let joined_append_instructions =
        mars_schema::append_instructions::joined(&policy.append_instructions);
    let prompt = compile_prompt_surface(
        &content_roots,
        agent_body.as_deref().unwrap_or(""),
        joined_append_instructions.as_deref(),
        &profile.skills,
        &request.extra_skills,
        &policy.routing.harness,
        &policy.routing.model_token,
        &policy.routing.model,
    );

    diagnostics.extend(prompt.warnings);
    let resolved_tools = resolve_bundle_tools(&profile, &policy.routing.harness)?;

    Ok(LaunchBundle {
        version: LAUNCH_BUNDLE_VERSION,
        root: bundle_root(&ctx.layout),
        agent: request.agent,
        agent_source_path,
        agent_body,
        append_instructions: policy.append_instructions,
        routing: policy.routing,
        execution_policy: policy.execution_policy,
        prompt_surface: PromptSurface {
            system_instruction: prompt.system_instruction,
            supplemental_documents: prompt.supplemental_documents,
        },
        scaffold_slots: ScaffoldSlots::placeholders(),
        tools: resolved_tools,
        skills: Skills {
            loaded: prompt.loaded_skills,
            available: prompt.available_skills,
            missing: prompt.missing_skills,
        },
        provenance: policy.provenance,
        warnings: diagnostics
            .into_iter()
            .filter(|diagnostic| diagnostic.shown(false))
            .map(|diagnostic| diagnostic.message)
            .collect(),
    })
}

pub(crate) fn empty_agent_profile() -> AgentProfile {
    AgentProfile {
        name: None,
        description: None,
        harness: None,
        model: None,
        mode: None,
        model_invocable: true,
        user_invocable: true,
        had_model_invocable_field: false,
        had_user_invocable_field: false,
        approval: None,
        sandbox: None,
        network: None,
        network_allow: Default::default(),
        network_deny: Default::default(),
        effort: None,
        skills: SkillsSpec::default(),
        subagents: Vec::new(),
        tools: Default::default(),
        harness_overrides: Default::default(),
        models: None,
        cross_family: Vec::new(),
        model_policies: Vec::new(),
    }
}

pub(crate) fn load_effective_project_config_or_default(
    layout: &crate::layout::Layout,
) -> Result<EffectiveProjectConfig, MarsError> {
    match crate::config::load_effective_project_config(layout) {
        Ok(config) => Ok(config),
        Err(MarsError::Config(ConfigError::NotFound { .. })) => {
            crate::config::load_user_effective_project_config()
        }
        Err(err) => Err(err),
    }
}

fn bundle_root(layout: &crate::layout::Layout) -> Root {
    Root {
        kind: match layout.kind() {
            crate::layout::RootKind::Project => BundleRootKind::Project,
            crate::layout::RootKind::User => BundleRootKind::User,
        },
        path: layout.root().to_string_lossy().into_owned(),
    }
}

/// The bundle's `native_status`, which has three values. A rule Mars cannot apply as written
/// on this harness, for any reason, is `unknown`, and its `note` gives the reason.
fn bundle_native_status(status: ProjectedNativeStatus) -> BundleNativeStatus {
    match status {
        ProjectedNativeStatus::Known => BundleNativeStatus::Known,
        ProjectedNativeStatus::Absent => BundleNativeStatus::Absent,
        ProjectedNativeStatus::Unknown(_) | ProjectedNativeStatus::Unscopable => {
            BundleNativeStatus::Unknown
        }
    }
}

/// The agent's tool rules for `harness`. A permission gap is never a warning: Meridian prints
/// `warnings[]` at every launch, so a rule Mars cannot name or enforce goes out with
/// `native_status: unknown` and a `note`, and the consumer reports it. `mars sync` is where an
/// author hears about a typo.
pub(crate) fn resolve_bundle_tools(
    profile: &mars_schema::agent::AgentProfile,
    harness: &str,
) -> Result<ToolsSpec, MarsError> {
    let harness = parse_harness(harness)?;
    let projection = project(&profile.tools, harness);

    let rules = projection
        .rules()
        .iter()
        .map(|(rule, projected)| {
            let native = projected.native();
            // A carried rule's permission strings go to its own `native_permission`, never to
            // `native` (tool names) or `project()` (the agent file's `tools:`, the flat lists).
            let (carried, not_carried) = match (harness == HarnessId::Agy)
                .then(|| agy_permission::for_rule(rule, projected))
                .flatten()
            {
                Some(agy_permission::Translation::Carried(carried)) => (Some(carried), None),
                Some(agy_permission::Translation::NotCarried(reason))
                    if rule.action != ToolAction::Allow =>
                {
                    (
                        None,
                        Some(format!("not applied by `meridian agy`: {reason}")),
                    )
                }
                _ => (None, None),
            };
            let note = match &carried {
                Some(carried) => Some(carried.note.clone()),
                None => projected
                    .covered_by
                    .as_ref()
                    .map(|by| format!("never applies: `{by}` covers it"))
                    .or_else(|| projected.note().map(str::to_string))
                    .into_iter()
                    .chain(not_carried)
                    .reduce(|note, reason| format!("{note}; {reason}")),
            };
            ToolRuleSpec {
                rule: (*rule).clone(),
                native,
                native_tools: projected.native_tools(),
                native_status: projected.status.map(bundle_native_status),
                native_permission: carried.map(|carried| carried.permissions),
                note,
                covered_by: projected.covered_by.clone(),
            }
        })
        .collect();

    let capability_natives = ["agent", "task"]
        .into_iter()
        .map(|capability| {
            let projected = project_platform_capability(capability, harness.into());
            let status = projected
                .status
                .expect("a builtin capability always has a native status");
            (
                capability.to_string(),
                CapabilityNativeSpec {
                    native: projected.native(),
                    native_status: bundle_native_status(status),
                    note: status.note().map(str::to_string),
                },
            )
        })
        .collect();

    Ok(ToolsSpec {
        rules,
        set_aside: Vec::new(),
        capability_natives,
        // The flat lists have no `ask`, `*` or allowlist; only `rules` carries those.
        allowed: projection.natives(ToolAction::Allow, RuleKind::Builtin),
        disallowed: projection.natives(ToolAction::Deny, RuleKind::All),
        mcp: projection.natives(ToolAction::Allow, RuleKind::Mcp),
        opencode_permission: (harness == HarnessId::OpenCode).then(|| {
            // The notes about what the file cannot hold are for `mars sync`, not a launch.
            opencode_permission::build(
                &profile.tools,
                opencode_permission::author_override(profile),
                "opencode",
                &mut Vec::new(),
            )
            .rules
        }),
    })
}

fn parse_harness(harness: &str) -> Result<HarnessId, MarsError> {
    mars_schema::harness::parse(harness).ok_or_else(|| {
        MarsError::Config(ConfigError::Invalid {
            message: format!(
                "invalid harness `{harness}` for launch bundle resolution; expected one of: {}",
                mars_schema::harness::names()
            ),
        })
    })
}
