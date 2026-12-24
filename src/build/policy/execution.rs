use crate::build::bundle::{
    AppendInstructionPiece, ExecutionNetworkPolicy, ReplacedInstructionPiece,
};
use crate::build::policy::PolicySource::{Alias, Cli, Config, Inherited, Overlay, Profile, Unset};
use crate::build::policy::list::MatchedPolicies;
use crate::build::policy::{
    InheritedRank, PolicyInput, PolicyLayer, PolicySource, ResolvedField,
    matched_policy_string_override,
};
use crate::config::{ComposedOverlay, Settings};
use crate::models::ModelAlias;
use mars_schema::agent::{AgentProfile, ApprovalMode, EffortRequest, SandboxMode};
use mars_schema::append_instructions::AppendInstructions;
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

/// The resolved `append_instructions` pieces and any pieces replaced by a higher layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ResolvedAppendInstructions {
    pub pieces: Vec<AppendInstructionPiece>,
    pub replaced: Vec<ReplacedInstructionPiece>,
}

/// Join resolved pieces with blank lines for prompt_surface and native agent bodies.
pub(crate) fn join_instruction_pieces(pieces: &[AppendInstructionPiece]) -> Option<String> {
    if pieces.is_empty() {
        return None;
    }
    Some(
        pieces
            .iter()
            .map(|piece| piece.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}

/// Fold a sequence of `(source, name, file, AppendInstructions)` layers from lowest to highest,
/// tracking active pieces with their originating file and any pieces replaced by a higher layer.
pub(crate) fn fold_instruction_layers(
    layers: &[(&str, Option<String>, Option<String>, AppendInstructions)],
) -> (Vec<AppendInstructionPiece>, Vec<ReplacedInstructionPiece>) {
    let mut active: Vec<AppendInstructionPiece> = Vec::new();
    let mut replaced: Vec<ReplacedInstructionPiece> = Vec::new();

    for (source, name, file, value) in layers {
        let make = |text: &String| AppendInstructionPiece {
            source: (*source).to_string(),
            name: name.clone(),
            file: file.clone(),
            text: text.clone(),
        };
        match value {
            AppendInstructions::Replace(items) => {
                for old in active.drain(..) {
                    replaced.push(ReplacedInstructionPiece {
                        source: old.source,
                        name: old.name,
                        file: old.file,
                        replaced_by: file.clone(),
                        text: old.text,
                    });
                }
                active.extend(items.iter().map(make));
            }
            AppendInstructions::Splice { before, after } => {
                let mut next = Vec::with_capacity(before.len() + active.len() + after.len());
                next.extend(before.iter().map(make));
                next.append(&mut active);
                next.extend(after.iter().map(make));
                active = next;
            }
        }
    }

    (active, replaced)
}

/// Every alias in `aliases` (in config order) that currently resolves to `canonical_id`, plus
/// `direct_alias` when the user named an alias whose catalog cache is cold/empty.
pub(crate) fn resolving_alias_names<'a>(
    aliases: &'a indexmap::IndexMap<String, ModelAlias>,
    canonical_id: &str,
    cache: &crate::models::ModelsCache,
    direct_alias: Option<&'a str>,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    if canonical_id.is_empty() {
        if let Some(name) = direct_alias {
            out.push(name);
        }
        return out;
    }
    for (name, alias) in aliases {
        let resolves = match &alias.spec {
            crate::models::ModelSpec::Inherit => false,
            crate::models::ModelSpec::Pinned { model, .. }
            | crate::models::ModelSpec::PinnedWithMatch { model, .. } => {
                crate::models::split_provider_constrained_model_token(model).0 == canonical_id
            }
            crate::models::ModelSpec::AutoResolve { .. } => {
                crate::models::resolve_model_id_for_alias(alias, cache).as_deref()
                    == Some(canonical_id)
            }
        };
        if resolves || direct_alias == Some(name.as_str()) {
            out.push(name.as_str());
        }
    }
    out
}

/// Fold `append_instructions` layers for a single model alias (`mars.lock` dependency alias under
/// consumer config file layers). Shared by launch-bundle resolution and `mars models` views.
///
/// When `dependency_aliases_known` is `false` (callers that only hold the already-merged
/// `ModelAlias` map, such as native/plugin lowering), `fallback_alias` already contains the merged
/// result across dependency and consumer layers.
pub(crate) fn fold_alias_instructions(
    alias_name: &str,
    dep_alias: Option<&ModelAlias>,
    dependency_aliases_known: bool,
    config_layers: &[(Option<std::path::PathBuf>, AppendInstructions)],
    fallback_alias: Option<&ModelAlias>,
) -> (Vec<AppendInstructionPiece>, Vec<ReplacedInstructionPiece>) {
    let mut layers: Vec<(&str, Option<String>, Option<String>, AppendInstructions)> = Vec::new();
    if dependency_aliases_known {
        if let Some(ai) = dep_alias.and_then(|alias| alias.append_instructions.as_ref()) {
            layers.push((
                "alias",
                Some(alias_name.to_string()),
                Some("mars.lock".to_string()),
                ai.clone(),
            ));
        }
        for (file, ai) in config_layers {
            layers.push((
                "alias",
                Some(alias_name.to_string()),
                file.as_ref().map(|p| p.display().to_string()),
                ai.clone(),
            ));
        }
    } else if let Some(ai) = fallback_alias.and_then(|alias| alias.append_instructions.as_ref()) {
        layers.push(("alias", Some(alias_name.to_string()), None, ai.clone()));
    }
    fold_instruction_layers(&layers)
}

/// Resolve `append_instructions` from all three places in order:
/// 1. Every model alias (`[models.<alias>]`) that currently resolves to `model_id`, in config
///    order with duplicate texts dropped.
/// 2. Agent (`[agents.<name>]` overlay across config layers).
/// 3. Agent's `models` entry or `model-policies` rule matching `model_id` (exact name first).
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_append_instructions(
    aliases: &indexmap::IndexMap<String, ModelAlias>,
    dependency_aliases: Option<&indexmap::IndexMap<String, ModelAlias>>,
    alias_instruction_layers: &indexmap::IndexMap<
        String,
        Vec<(Option<std::path::PathBuf>, AppendInstructions)>,
    >,
    resolving_aliases: &[&str],
    model_id: &str,
    alias_token: Option<&str>,
    agent_name: Option<&str>,
    profile_file: Option<&str>,
    overlay: Option<&ComposedOverlay>,
    list: &crate::build::policy::ModelList,
    settings_policies: &[mars_schema::model_policy::ModelPolicyRule],
) -> ResolvedAppendInstructions {
    let mut pieces: Vec<AppendInstructionPiece> = Vec::new();
    let mut replaced: Vec<ReplacedInstructionPiece> = Vec::new();

    // 1. Model aliases resolving to this model, in config order, deduplicated by text.
    let mut seen_alias_texts: std::collections::HashSet<String> = std::collections::HashSet::new();
    for &alias_name in resolving_aliases {
        let dep_alias = dependency_aliases.and_then(|map| map.get(alias_name));
        let config_layers = alias_instruction_layers
            .get(alias_name)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let (alias_pieces, alias_replaced) = fold_alias_instructions(
            alias_name,
            dep_alias,
            dependency_aliases.is_some(),
            config_layers,
            aliases.get(alias_name),
        );
        for piece in alias_pieces {
            if seen_alias_texts.insert(piece.text.clone()) {
                pieces.push(piece);
            }
        }
        replaced.extend(alias_replaced);
    }

    // 2. Agent (`[agents.<name>]` overlay layers; profiles do not set top-level append_instructions)
    if let Some(overlay) = overlay {
        let mut agent_layers: Vec<(&str, Option<String>, Option<String>, AppendInstructions)> =
            Vec::new();
        if !overlay.append_instructions_layers.is_empty() {
            for (file, ai) in &overlay.append_instructions_layers {
                agent_layers.push((
                    Overlay.label(),
                    agent_name.map(str::to_string),
                    file.as_ref().map(|p| p.display().to_string()),
                    ai.clone(),
                ));
            }
        } else if let Some(ai) = &overlay.append_instructions {
            agent_layers.push((
                Overlay.label(),
                agent_name.map(str::to_string),
                None,
                ai.clone(),
            ));
        }
        let (agent_pieces, agent_replaced) = fold_instruction_layers(&agent_layers);
        pieces.extend(agent_pieces);
        replaced.extend(agent_replaced);
    }

    // 3. Agent's model entry or `model-policies` rule
    let (entry_pieces, entry_replaced) = list.append_instructions_for_model(
        settings_policies,
        model_id,
        alias_token,
        resolving_aliases,
        profile_file,
    );
    pieces.extend(entry_pieces);
    replaced.extend(entry_replaced);

    ResolvedAppendInstructions { pieces, replaced }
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
