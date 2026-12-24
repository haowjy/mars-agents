use crate::build::bundle::ExecutionNetworkPolicy;
use crate::build::policy::PolicySource::{Alias, Cli, Config, Inherited, Overlay, Profile, Unset};
use crate::build::policy::list::MatchedPolicies;
use crate::build::policy::{
    InheritedRank, PolicyInput, PolicyLayer, PolicySource, ResolvedField,
    matched_policy_string_override,
};
use crate::config::{ComposedOverlay, Settings};
use crate::models::ModelAlias;
use mars_schema::agent::{AgentProfile, ApprovalMode, EffortRequest, SandboxMode};
use mars_schema::network::{NetworkHost, NetworkPolicy};
use mars_schema::permission_set::{PermissionSet, merge_permission_set};

pub(super) struct ExecutionResolution {
    /// What the layers ask for; [`resolve_effort`](mars_schema::effort::resolve_effort) then
    /// decides what the model and harness take.
    pub(super) effort: ResolvedField<Option<EffortRequest>>,
    pub(super) approval: ResolvedField<Option<String>>,
    pub(super) sandbox: ResolvedField<Option<String>>,
    pub(super) network: ResolvedNetwork,
    pub(super) autocompact: ResolvedField<Option<u32>>,
    pub(super) autocompact_pct: ResolvedField<Option<u8>>,
    pub(super) native_config: Option<serde_json::Map<String, serde_json::Value>>,
}

pub(super) fn resolve_execution_policy(
    input: &PolicyInput<'_>,
    alias: Option<&ModelAlias>,
    overlay: Option<&ComposedOverlay>,
    matched_policy: &MatchedPolicies,
    settings: &Settings,
    native_config: Option<serde_json::Map<String, serde_json::Value>>,
) -> ExecutionResolution {
    let effort = effort_layer(
        input.effort_override,
        input.inherited.effort,
        input.inherited.rank,
        input.config_effort,
        input.profile,
        alias,
        overlay,
        matched_policy,
    );
    let approval = resolve_approval(
        input.approval_override,
        input.inherited.approval.as_deref(),
        input.inherited.rank,
        input.profile,
        overlay,
        matched_policy,
    );
    let sandbox = resolve_sandbox(
        input.sandbox_override,
        input.inherited.sandbox.as_deref(),
        input.inherited.rank,
        input.profile,
        overlay,
        matched_policy,
    );
    let network = resolve_network(
        CliNetwork {
            mode: input.network_override,
            allow: input.network_allow,
            deny: input.network_deny,
        },
        input.profile,
        overlay,
        matched_policy,
        Some(settings),
    );
    let autocompact = alias_field(alias.and_then(|entry| entry.autocompact));
    let autocompact_pct = alias_field(alias.and_then(|entry| entry.autocompact_pct));

    ExecutionResolution {
        effort,
        approval,
        sandbox,
        network,
        autocompact,
        autocompact_pct,
        native_config,
    }
}

/// The resolved `append_instructions` text and the source label of each contributing piece,
/// in append order: alias, agent (overlay or profile), agent's model entry (overlay or profile).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ResolvedAppendInstructions {
    pub text: Option<String>,
    pub sources: Vec<String>,
}

/// Resolve `append_instructions` from all three places in order:
/// 1. Model alias (`[models.<alias>]`): direct alias when chosen by alias name, or the best
///    matching alias (pinned > most-specific `match` glob > alphabetical) when chosen by full
///    model ID.
/// 2. Agent (`[agents.<name>]` overlay over profile frontmatter; empty string clears).
/// 3. Agent's `models` entry (highest config layer over lower layers and profile; empty string
///    clears).
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_append_instructions(
    aliases: &indexmap::IndexMap<String, ModelAlias>,
    model_id: &str,
    model_provider: Option<&str>,
    direct_alias: Option<(&str, &ModelAlias)>,
    profile: &AgentProfile,
    overlay: Option<&ComposedOverlay>,
    list: &crate::build::policy::ModelList,
) -> ResolvedAppendInstructions {
    let mut pieces: Vec<String> = Vec::new();
    let mut sources: Vec<String> = Vec::new();

    // 1. Model alias
    let resolved_alias = direct_alias.or_else(|| {
        mars_schema::alias::match_alias_for_append_instructions(aliases, model_id, model_provider)
    });
    if let Some((alias_name, alias)) = resolved_alias
        && let Some(text) = alias.append_instructions()
    {
        pieces.push(text.trim().to_string());
        sources.push(format!("alias:{alias_name}"));
    }

    // 2. Agent (overlay replaces profile; empty string clears)
    if let Some(overlay_text) = overlay.and_then(|entry| entry.append_instructions.as_deref()) {
        let trimmed = overlay_text.trim();
        if !trimmed.is_empty() {
            pieces.push(trimmed.to_string());
            sources.push(Overlay.label().to_string());
        }
    } else if let Some(profile_text) = profile.append_instructions.as_deref() {
        let trimmed = profile_text.trim();
        if !trimmed.is_empty() {
            pieces.push(trimmed.to_string());
            sources.push(Profile.label().to_string());
        }
    }

    // 3. Agent's model entry
    let alias_token = direct_alias.map(|(name, _)| name);
    if let Some((source, text)) =
        list.append_instructions_for_model(model_id, alias_token, aliases, model_provider)
    {
        pieces.push(text);
        sources.push(source.label().to_string());
    }

    ResolvedAppendInstructions {
        text: (!pieces.is_empty()).then(|| pieces.join("\n\n")),
        sources,
    }
}

/// Resolve only the agent-level `append_instructions` (overlay over profile; empty string clears),
/// for targets that have no model field.
pub(crate) fn resolve_agent_append_instructions(
    profile: &AgentProfile,
    overlay: Option<&ComposedOverlay>,
) -> Option<String> {
    if let Some(overlay_text) = overlay.and_then(|entry| entry.append_instructions.as_deref()) {
        let trimmed = overlay_text.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    profile
        .append_instructions
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn resolved_field<T>(value: Option<T>, source: PolicySource) -> ResolvedField<Option<T>> {
    ResolvedField {
        value,
        source,
        matched_rule: None,
    }
}

fn field_layer<T>(source: PolicySource, value: Option<T>) -> Option<ResolvedField<Option<T>>> {
    value.map(|value| resolved_field(Some(value), source))
}

struct PolicyFieldLayers<T> {
    cli: Option<T>,
    overlay: Option<T>,
    profile: Option<T>,
    /// Inherited from a source session; ranked above or below overlay/profile by `inherited_rank`.
    inherited: Option<T>,
    inherited_rank: InheritedRank,
    /// `[settings]` defaults: below every model policy, above the alias.
    settings: Option<T>,
    alias: Option<T>,
}

fn resolve_policy_field<T>(
    key: &str,
    matched_policy: &MatchedPolicies,
    policy_override_by_source: impl Fn(
        &MatchedPolicies,
        &str,
        PolicyLayer,
    ) -> Option<ResolvedField<Option<T>>>,
    layers: PolicyFieldLayers<T>,
) -> ResolvedField<Option<T>> {
    let (inherited_above, inherited_below) = match layers.inherited_rank {
        InheritedRank::AboveProfile => (field_layer(Inherited, layers.inherited), None),
        InheritedRank::BelowProfile => (None, field_layer(Inherited, layers.inherited)),
    };
    [
        field_layer(Cli, layers.cli),
        inherited_above,
        policy_override_by_source(matched_policy, key, PolicyLayer::Overlay),
        field_layer(Overlay, layers.overlay),
        policy_override_by_source(matched_policy, key, PolicyLayer::Profile),
        field_layer(Profile, layers.profile),
        inherited_below,
        policy_override_by_source(matched_policy, key, PolicyLayer::Settings),
        field_layer(Config, layers.settings),
        field_layer(Alias, layers.alias),
    ]
    .into_iter()
    .flatten()
    .next()
    .unwrap_or_else(|| resolved_field(None, Unset))
}

/// The setting `key` as the first matching rule of a layer gives it. A value that does not parse
/// is no setting, so the next layer decides.
fn setting<T>(
    parse: fn(&str) -> Option<T>,
) -> impl Fn(&MatchedPolicies, &str, PolicyLayer) -> Option<ResolvedField<Option<T>>> {
    move |matched_policy, key, layer| {
        let field = matched_policy_string_override(matched_policy, key, layer)?;
        Some(ResolvedField {
            value: Some(parse(&field.value)?),
            source: field.source,
            matched_rule: field.matched_rule,
        })
    }
}

fn parse_string(value: &str) -> Option<String> {
    Some(value.to_string())
}

fn alias_field<T>(value: Option<T>) -> ResolvedField<Option<T>> {
    let source = if value.is_some() { Alias } else { Unset };
    resolved_field(value, source)
}

/// The effort the layers ask for. `inherited` sits above or below the Agent according to
/// `inherited_rank`; `config` is the caller's own configuration (Meridian's `primary.effort`),
/// the `Config` layer below the model policies.
#[allow(clippy::too_many_arguments)]
pub(super) fn effort_layer(
    cli: Option<EffortRequest>,
    inherited: Option<EffortRequest>,
    inherited_rank: InheritedRank,
    config: Option<EffortRequest>,
    profile: &AgentProfile,
    alias: Option<&ModelAlias>,
    overlay: Option<&ComposedOverlay>,
    matched_policy: &MatchedPolicies,
) -> ResolvedField<Option<EffortRequest>> {
    resolve_policy_field(
        "effort",
        matched_policy,
        setting(EffortRequest::parse),
        PolicyFieldLayers {
            cli,
            overlay: overlay.and_then(|entry| entry.effort),
            profile: profile.effort,
            inherited,
            inherited_rank,
            settings: config,
            alias: alias.and_then(|entry| entry.default_effort),
        },
    )
}

pub(super) fn resolve_approval(
    cli: Option<&str>,
    inherited: Option<&str>,
    inherited_rank: InheritedRank,
    profile: &AgentProfile,
    overlay: Option<&ComposedOverlay>,
    matched_policy: &MatchedPolicies,
) -> ResolvedField<Option<String>> {
    resolve_policy_field(
        "approval",
        matched_policy,
        setting(parse_string),
        PolicyFieldLayers {
            cli: cli.map(str::to_string),
            overlay: overlay
                .and_then(|entry| entry.approval.as_deref())
                .map(str::to_string),
            profile: profile
                .approval
                .as_ref()
                .map(ApprovalMode::as_str)
                .map(str::to_string),
            inherited: inherited.map(str::to_string),
            inherited_rank,
            settings: None,
            alias: None,
        },
    )
}

pub(super) fn resolve_sandbox(
    cli: Option<&str>,
    inherited: Option<&str>,
    inherited_rank: InheritedRank,
    profile: &AgentProfile,
    overlay: Option<&ComposedOverlay>,
    matched_policy: &MatchedPolicies,
) -> ResolvedField<Option<String>> {
    resolve_policy_field(
        "sandbox",
        matched_policy,
        setting(parse_string),
        PolicyFieldLayers {
            cli: cli.map(str::to_string),
            overlay: overlay
                .and_then(|entry| entry.sandbox.as_deref())
                .map(str::to_string),
            profile: profile
                .sandbox
                .as_ref()
                .map(SandboxMode::as_str)
                .map(str::to_string),
            inherited: inherited.map(str::to_string),
            inherited_rank,
            settings: None,
            alias: None,
        },
    )
}

/// The CLI layer of network policy: `--network`, `--network-allow`, `--network-deny`.
pub(super) struct CliNetwork<'a> {
    pub(super) mode: Option<&'a NetworkPolicy>,
    pub(super) allow: &'a [NetworkHost],
    pub(super) deny: &'a [NetworkHost],
}

pub(super) struct ResolvedNetwork {
    pub(super) mode: ResolvedField<Option<NetworkPolicy>>,
    pub(super) policy: ExecutionNetworkPolicy,
    pub(super) warnings: Vec<String>,
}

/// Network mode follows the shared precedence chain, with `[settings] default-network` below
/// the model policies. Native lowering passes no `settings`: see `profile_for_model`. Host sets merge in layer order (settings, profile, overlay, CLI) and
/// come out sorted: the project's deny entries are never replaced by a higher layer.
pub(super) fn resolve_network(
    cli: CliNetwork<'_>,
    profile: &AgentProfile,
    overlay: Option<&ComposedOverlay>,
    matched_policy: &MatchedPolicies,
    settings: Option<&Settings>,
) -> ResolvedNetwork {
    let mut mode = resolve_policy_field(
        "network",
        matched_policy,
        setting(NetworkPolicy::parse),
        PolicyFieldLayers {
            cli: cli.mode.cloned(),
            overlay: overlay.and_then(|entry| entry.network.clone()),
            profile: profile.network.clone(),
            inherited: None,
            inherited_rank: InheritedRank::BelowProfile,
            settings: settings.and_then(|settings| settings.default_network.clone()),
            alias: None,
        },
    );
    let mut allow = merge_network_hosts(
        settings.map(|settings| &settings.network_allow),
        &profile.network_allow,
        overlay.map(|entry| &entry.network_allow),
        cli.allow,
    );
    let mut deny = merge_network_hosts(
        settings.map(|settings| &settings.network_deny),
        &profile.network_deny,
        overlay.map(|entry| &entry.network_deny),
        cli.deny,
    );
    let mut warnings = Vec::new();
    if mode.value == Some(NetworkPolicy::Allowlist) && allow.is_empty() {
        mode.value = Some(NetworkPolicy::Deny);
        warnings.push(
            "`network: allowlist` resolved with no allowed hosts; resolved to `deny`".to_string(),
        );
    }
    match mode.value {
        Some(NetworkPolicy::Deny) => {
            allow.clear();
            deny.clear();
        }
        Some(NetworkPolicy::Allow) => allow.clear(),
        Some(NetworkPolicy::Allowlist) | None => {}
    }
    let policy = ExecutionNetworkPolicy {
        mode: mode.value.clone(),
        allow,
        deny,
    };
    ResolvedNetwork {
        mode,
        policy,
        warnings,
    }
}

fn merge_network_hosts(
    settings: Option<&PermissionSet<NetworkHost>>,
    profile: &PermissionSet<NetworkHost>,
    overlay: Option<&PermissionSet<NetworkHost>>,
    cli: &[NetworkHost],
) -> Vec<NetworkHost> {
    let mut merged = Vec::new();
    for layer in [settings, Some(profile), overlay].into_iter().flatten() {
        merge_permission_set(&mut merged, layer);
    }
    merge_permission_set(&mut merged, &PermissionSet::Add(cli.to_vec()));
    merged.sort();
    merged
}
