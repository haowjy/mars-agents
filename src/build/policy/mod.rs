use mars_schema::model_policy::ModelPolicyRule;
use std::collections::BTreeMap;

use indexmap::IndexMap;

use crate::build::bundle::ExecutionPolicy;
use crate::config::{AgentOverlay, EffectiveProjectConfig};
use crate::error::{ConfigError, MarsError};
use crate::harness::host::{CapabilityCollectionOptions, CapabilitySession};
use crate::models::{self, ModelAlias};
use crate::routing;
use mars_schema::agent::{AgentProfile, EffortRequest};
use mars_schema::network::{NetworkHost, NetworkPolicy};
use mars_schema::permission_set::PermissionSet;

mod execution;
mod harness;
mod list;
mod model;
mod runnable;
pub(crate) mod walk;
use crate::models::reasoning;
pub(crate) use harness::preferred_harness;
use list::MatchedPolicies;
pub(crate) use list::{Matcher, ModelList, Role};
use walk::Evaluation;

pub struct PolicyInput<'a> {
    pub layout: &'a crate::layout::Layout,
    pub runtime_aliases: &'a IndexMap<String, ModelAlias>,
    pub agent: Option<&'a str>,
    pub profile: &'a AgentProfile,
    pub model_override: Option<&'a str>,
    pub literal_model: bool,
    pub harness_override: Option<&'a str>,
    pub excluded_harnesses: &'a [mars_schema::HarnessId],
    pub effort_override: Option<EffortRequest>,
    pub config_effort: Option<EffortRequest>,
    pub approval_override: Option<&'a str>,
    pub sandbox_override: Option<&'a str>,
    pub network_override: Option<&'a NetworkPolicy>,
    pub network_allow: &'a [NetworkHost],
    pub network_deny: &'a [NetworkHost],
    pub models_refresh: models::ModelsRefreshControl,
}

pub struct ResolvedPolicy {
    pub routing: crate::build::bundle::Routing,
    pub execution_policy: ExecutionPolicy,
    pub provenance: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

/// The layers a model or a layered field comes from, highest precedence first: `Ord` is that
/// order, and `resolve_policy_field` lists its layers in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PolicySource {
    Cli,
    OverlayModelPolicy,
    Overlay,
    ProfileModelPolicy,
    Profile,
    SettingsModelPolicy,
    Config,
    Project,
    Alias,
    ConfigOrder,
    Provider,
    Unset,
}

impl PolicySource {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Overlay => "overlay",
            Self::OverlayModelPolicy => "overlay-model-policy",
            Self::Profile => "profile",
            Self::ProfileModelPolicy => "profile-model-policy",
            Self::SettingsModelPolicy => "settings-model-policy",
            Self::Alias => "alias",
            Self::Project => "project",
            Self::ConfigOrder => "config-order",
            Self::Config => "config",
            Self::Provider => "provider",
            Self::Unset => "unset",
        }
    }
}

impl From<crate::routing::RouteSource> for PolicySource {
    fn from(source: crate::routing::RouteSource) -> Self {
        match source {
            crate::routing::RouteSource::Cli => Self::Cli,
            crate::routing::RouteSource::Overlay => Self::Overlay,
            crate::routing::RouteSource::OverlayModelPolicy => Self::OverlayModelPolicy,
            crate::routing::RouteSource::ProfileModelPolicy => Self::ProfileModelPolicy,
            crate::routing::RouteSource::SettingsModelPolicy => Self::SettingsModelPolicy,
            crate::routing::RouteSource::Profile => Self::Profile,
            crate::routing::RouteSource::Alias => Self::Alias,
            crate::routing::RouteSource::ConfigOrder => Self::ConfigOrder,
            crate::routing::RouteSource::ConfigDefault => Self::Config,
            crate::routing::RouteSource::Provider => Self::Provider,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PolicyLayer {
    Overlay,
    Profile,
    Settings,
}

impl PolicyLayer {
    fn matched_rule_layer_label(self) -> &'static str {
        match self {
            Self::Overlay => "overlay",
            Self::Profile => "profile",
            Self::Settings => "settings",
        }
    }

    pub(super) fn field_source(self) -> PolicySource {
        match self {
            Self::Overlay => PolicySource::OverlayModelPolicy,
            Self::Profile => PolicySource::ProfileModelPolicy,
            Self::Settings => PolicySource::SettingsModelPolicy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MatchedPolicyRuleRef {
    pub(super) layer: PolicyLayer,
    pub(super) index: usize,
}

impl MatchedPolicyRuleRef {
    pub(super) fn label(self) -> String {
        format!("{}:{}", self.layer.matched_rule_layer_label(), self.index)
    }
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedField<T> {
    pub(super) value: T,
    pub(super) source: PolicySource,
    pub(super) matched_rule: Option<MatchedPolicyRuleRef>,
}

/// The rules of one layer that are about the chosen model, as `(index in the layer, settings)`.
#[derive(Debug, Clone)]
pub(super) struct MatchedModelPolicy {
    pub(super) layer: PolicyLayer,
    pub(super) rules: Vec<(usize, mars_schema::model_policy::ModelPolicyOverride)>,
}

impl MatchedModelPolicy {
    /// The first rule that sets `key`, and its value.
    pub(super) fn setting(&self, key: &str) -> Option<(MatchedPolicyRuleRef, &str)> {
        self.rules.iter().find_map(|(index, overrides)| {
            let rule = MatchedPolicyRuleRef {
                layer: self.layer,
                index: *index,
            };
            Some((rule, overrides.get(key)?))
        })
    }

    /// What names the match when no single setting decides: the first rule that sets anything,
    /// else the first rule.
    pub(super) fn matched_rule_ref(&self) -> MatchedPolicyRuleRef {
        let (index, _) = self
            .rules
            .iter()
            .find(|(_, overrides)| !overrides.is_empty())
            .unwrap_or(&self.rules[0]);
        MatchedPolicyRuleRef {
            layer: self.layer,
            index: *index,
        }
    }
}

fn selected_alias_token<'a, 'm>(resolved_model: &'a model::ResolvedModel<'m>) -> Option<&'a str> {
    resolved_model
        .alias
        .is_some()
        .then_some(resolved_model.model_token.as_str())
}

/// What went wrong with one entry, without the error's category prefix.
fn reason_of(err: &MarsError) -> String {
    match err {
        MarsError::Config(ConfigError::Invalid { message }) => message.clone(),
        other => other.to_string(),
    }
}

pub fn resolve_policy(
    effective_config: &EffectiveProjectConfig,
    input: PolicyInput<'_>,
) -> Result<ResolvedPolicy, MarsError> {
    let mut warnings = Vec::new();
    let mut provenance = BTreeMap::new();

    let aliases = input.runtime_aliases;
    let overlay = input
        .agent
        .and_then(|name| effective_config.agents.get(name));
    let settings_model_policies = effective_config.settings.model_policies();
    let harness_scope =
        crate::config::targets::effective_links(&effective_config.settings).harness_scope();
    let default_harness_order = crate::harness::registry::default_harness_order_names();
    let harness_order = effective_config
        .settings
        .harness_order
        .as_deref()
        .unwrap_or(default_harness_order.as_slice());
    let mars_dir = input.layout.store();
    let ttl_hours = effective_config.settings.models_cache_ttl_hours();
    let providers = effective_config
        .settings
        .catalog_providers
        .clone()
        .unwrap_or_else(models::default_catalog_providers);
    let (cache, catalog_outcome) = match models::ensure_fresh_with_catalog_providers(
        mars_dir,
        ttl_hours,
        input.models_refresh.catalog_mode,
        &providers,
    ) {
        Ok(pair) => pair,
        Err(err) => {
            warnings.push(err.to_string());
            (
                models::read_cache(input.layout.store(), &providers).unwrap_or_default(),
                models::RefreshOutcome::Offline,
            )
        }
    };
    warnings.extend(
        models::refresh_diagnostic(&catalog_outcome)
            .filter(|diagnostic| diagnostic.shown(false))
            .map(|diagnostic| diagnostic.message),
    );
    let catalog_slugs = models::catalog_model_slugs(&cache);
    let list = ModelList::build(
        input.profile,
        overlay,
        effective_config.settings.default_model.as_deref(),
    );
    if input.literal_model && input.model_override.is_none() {
        return Err(MarsError::Config(ConfigError::Invalid {
            message: "literal model selection requires a model override".into(),
        }));
    }
    // The model a launch tries first: what the caller asked for, else the list's default.
    let primary_model_token = input
        .model_override
        .or_else(|| list.default_entry().map(|entry| entry.token.as_str()))
        .unwrap_or_default()
        .trim()
        .to_string();
    let (primary, primary_model) = if primary_model_token.is_empty() {
        let unset = "the harness's default model (the agent sets none)";
        (unset.to_string(), unset.to_string())
    } else {
        (
            format!("`{primary_model_token}`"),
            format!("model `{primary_model_token}`"),
        )
    };
    let primary_names_no_model = !input.literal_model
        && !primary_model_token.is_empty()
        && !aliases.contains_key(&primary_model_token)
        && models::names_no_model(&primary_model_token, aliases, &cache);
    let mut capability_session = CapabilitySession::collect(&CapabilityCollectionOptions {
        offline: crate::models::is_mars_offline(),
        probe_refresh: input.models_refresh.probe_refresh,
    });
    let installed_harnesses = capability_session.installed_harnesses();
    let native_auth = crate::harness::host::NativeAuthCache::default();
    let mut report = routing::report::RouteDecisionReport::new(
        &harness_scope,
        &effective_config.target_source,
        input.excluded_harnesses,
    );
    let linked_exhaustion = !matches!(
        harness_scope,
        crate::config::targets::HarnessScope::Unrestricted
    );

    // A model named on the command line runs alone; otherwise the default and then the backups.
    let walked = walk::walk(&list, input.model_override, false, |position, candidate| {
        let named = candidate;
        // A model the caller asked for fails the launch; an entry of the list that cannot be
        // resolved is skipped.
        let candidate = match model::resolve_candidate(named, input.literal_model, aliases, &cache)
        {
            Ok(candidate) => candidate,
            Err(err) if matches!(named, walk::Candidate::Entry(_)) => {
                let token = named.token().unwrap_or_default();
                report.push_unassessed(token, "", model::candidate_source(named).label());
                return Ok(Evaluation::unroutable(reason_of(&err)));
            }
            Err(err) => return Err(err),
        };
        if position == 0 {
            warnings.extend(candidate.warnings.iter().cloned());
        }
        let matched_policy = list.match_policies(
            settings_model_policies,
            &candidate.model,
            selected_alias_token(&candidate),
        );
        let result = harness::resolve_harness(
            &input,
            candidate.alias,
            overlay,
            harness::HarnessEvidence {
                routing: routing::RoutingEvidence {
                    model_id: &candidate.model,
                    provider_for_order: candidate.provider_for_order.as_deref(),
                    provider_constraint: candidate.provider_constraint.as_deref(),
                    settings_provider_order: effective_config.settings.provider_order.as_deref(),
                    config_default_harness: effective_config.settings.default_harness.as_deref(),
                    settings_harness_order: Some(harness_order),
                    installed_harnesses: &installed_harnesses,
                    harness_scope: harness_scope.clone(),
                    excluded_harnesses: input.excluded_harnesses,
                    catalog_model_slugs: Some(catalog_slugs.as_slice()),
                },
            },
            &mut capability_session,
            |harness| native_auth.state(harness),
        );
        match result {
            Ok(harness::HarnessAttempt::Selected(resolution)) => {
                report.push(
                    &candidate.model_token,
                    &candidate.model,
                    candidate.model_source.label(),
                    &resolution.route_trace,
                );
                let eligible = resolution.route_trace.assessments.iter().any(|assessment| {
                    assessment.harness == resolution.route_trace.harness
                        && assessment.eligibility() == routing::Eligibility::Eligible
                });
                let verified = eligible || resolution.route_trace.selected_by_preference;
                // The whole attempt travels with the result: a deferred model's settings,
                // provider constraints and provenance must not be overwritten by a later one.
                let attempt = (candidate, matched_policy, resolution);
                Ok(if verified {
                    Evaluation::eligible(attempt)
                } else {
                    Evaluation::unverified(attempt)
                })
            }
            Ok(harness::HarnessAttempt::Exhausted(trace)) => {
                let pin_denied = input.harness_override.is_some()
                    && trace.assessments.iter().any(|assessment| {
                        matches!(
                            assessment.skip_reason,
                            Some("disabled_target" | "excluded_by_caller")
                        )
                    });
                report.push(
                    &candidate.model_token,
                    &candidate.model,
                    candidate.model_source.label(),
                    &trace,
                );
                if pin_denied {
                    report.outcome = routing::report::SelectionOutcome::ExplicitConstraintError;
                    return Err(MarsError::Selection {
                        code: "explicit_harness_excluded",
                        message: format!(
                            "explicit_harness_excluded: harness `{}` is not permitted by configured targets and caller exclusions",
                            input.harness_override.unwrap()
                        ),
                        report: Box::new(report.clone()),
                    });
                }
                Ok(Evaluation::unroutable(
                    if candidate.model_token.is_empty() {
                        "no harness can run the harness's default model".to_string()
                    } else {
                        format!("no harness can run `{}`", candidate.model_token)
                    },
                ))
            }
            Err(err) => {
                report.push_unassessed(
                    &candidate.model_token,
                    &candidate.model,
                    candidate.model_source.label(),
                );
                if matches!(named, walk::Candidate::Entry(_)) {
                    return Ok(Evaluation::unroutable(reason_of(&err)));
                }
                report.outcome = routing::report::SelectionOutcome::ExplicitConstraintError;
                Err(MarsError::Selection {
                    code: "invalid_config",
                    message: err.to_string(),
                    report: Box::new(report.clone()),
                })
            }
        }
    })?;

    let reasons: String = walked
        .unroutable_reasons()
        .map(|(_, reason)| format!("; {reason}"))
        .collect();
    let Some(walk::Selected {
        position: selected_index,
        value: (resolved_model, matched_policy, harness_resolution),
        ..
    }) = walked.into_selected()
    else {
        return Err(MarsError::Selection {
            code: "model_candidates_exhausted",
            message: format!(
                "model fallback candidates exhausted for {primary}{}",
                if linked_exhaustion {
                    " on linked harnesses"
                } else {
                    ""
                }
            ) + &if primary_names_no_model {
                format!(
                    "; no alias or model named `{primary_model_token}` exists. Define one with `mars models alias {primary_model_token} <model-id>`"
                )
            } else {
                String::new()
            } + &reasons,
            report: Box::new(report),
        });
    };
    report.select(selected_index);
    let model_fallback = (selected_index != 0).then(|| {
        warnings.extend(resolved_model.warnings.iter().cloned());
        warnings.push(format!(
            "no eligible route for {primary_model}{}; fell back to `{}` on `{}`",
            if linked_exhaustion {
                " on linked harnesses"
            } else {
                ""
            },
            resolved_model.model_token,
            harness_resolution.harness.value
        ));
        (
            primary_model_token.clone(),
            resolved_model.model_token.clone(),
        )
    });
    provenance.insert(
        "model_source".to_string(),
        resolved_model.model_source.label().to_string(),
    );

    warnings.extend(harness_resolution.warnings);
    provenance.insert(
        "model_fallback_applied".to_string(),
        model_fallback.is_some().to_string(),
    );
    if let Some((from, to)) = &model_fallback {
        provenance.insert("model_fallback_from".to_string(), from.clone());
        provenance.insert("model_fallback_to".to_string(), to.clone());
    }
    provenance.insert(
        "harness_source".to_string(),
        harness_resolution.harness.source.label().to_string(),
    );
    provenance.insert(
        "selection_kind".to_string(),
        harness_resolution
            .route_trace
            .selected_selection_kind()
            .label()
            .to_string(),
    );
    provenance.insert(
        "match_evidence".to_string(),
        harness_resolution
            .route_trace
            .selected_match_evidence()
            .label()
            .to_string(),
    );
    provenance.insert(
        "candidates_tried".to_string(),
        harness_resolution.candidates_tried.join(","),
    );
    if harness_resolution.harness.source == PolicySource::ConfigOrder
        && let Some(position) = harness_resolution.harness_order_position
    {
        provenance.insert("harness_order_position".to_string(), position.to_string());
    }
    let native_config = mars_schema::harness::parse(harness_resolution.harness.value.as_str())
        .and_then(|harness| input.profile.effective_native_config(&harness));
    let execution_resolution = execution::resolve_execution_policy(
        &input,
        resolved_model.alias,
        overlay,
        &matched_policy,
        &effective_config.settings,
        native_config,
    );
    warnings.extend(execution_resolution.network.warnings.iter().cloned());

    provenance.insert(
        "effort_source".to_string(),
        execution_resolution.effort.source.label().to_string(),
    );
    provenance.insert(
        "approval_source".to_string(),
        execution_resolution.approval.source.label().to_string(),
    );
    provenance.insert(
        "sandbox_source".to_string(),
        execution_resolution.sandbox.source.label().to_string(),
    );
    provenance.insert(
        "network_source".to_string(),
        execution_resolution.network.mode.source.label().to_string(),
    );
    provenance.insert(
        "autocompact_source".to_string(),
        execution_resolution.autocompact.source.label().to_string(),
    );
    provenance.insert(
        "autocompact_pct_source".to_string(),
        execution_resolution
            .autocompact_pct
            .source
            .label()
            .to_string(),
    );
    if execution_resolution.native_config.is_some() {
        provenance.insert(
            "native_config_source".to_string(),
            PolicySource::Profile.label().to_string(),
        );
    }
    let matched_rule = harness_resolution
        .harness
        .matched_rule
        .or(execution_resolution.effort.matched_rule)
        .or(execution_resolution.approval.matched_rule)
        .or(execution_resolution.sandbox.matched_rule)
        .or(execution_resolution.network.mode.matched_rule)
        .or_else(|| {
            matched_policy
                .first()
                .map(MatchedModelPolicy::matched_rule_ref)
        });
    if let Some(matched_rule) = matched_rule {
        provenance.insert("matched_policy_rule".to_string(), matched_rule.label());
    }

    let selected_harness = harness_resolution.harness.value.clone();
    let effort_standing = match execution_resolution.effort.value {
        // A default (the alias's, the caller's settings) never overrides a tier that was asked
        // for, and is not worth a warning when it loses.
        Some(EffortRequest::Level(_))
            if matches!(
                execution_resolution.effort.source,
                PolicySource::Alias | PolicySource::Config
            ) =>
        {
            runnable::EffortStanding::Implied
        }
        Some(EffortRequest::Level(_))
            if execution_resolution.effort.source <= resolved_model.model_source =>
        {
            runnable::EffortStanding::Outranks
        }
        Some(EffortRequest::Level(_)) => runnable::EffortStanding::Yields,
        _ => runnable::EffortStanding::Implied,
    };
    let routing_resolution = runnable::resolve_routing(runnable::RoutingInput {
        model: resolved_model.model.clone(),
        model_token: resolved_model.model_token.clone(),
        harness: selected_harness.clone(),
        selection_kind: harness_resolution
            .route_trace
            .selected_selection_kind()
            .label()
            .to_string(),
        match_evidence: harness_resolution
            .route_trace
            .selected_match_evidence()
            .label()
            .to_string(),
        provider_constraint: resolved_model.provider_constraint.as_deref(),
        provider_for_order: resolved_model.provider_for_order.as_deref(),
        effort: execution_resolution.effort.value,
        catalog: &cache.catalog,
        effort_standing,
        route_report: report,
    });

    warnings.extend(routing_resolution.warnings);
    Ok(ResolvedPolicy {
        routing: routing_resolution.routing,
        execution_policy: ExecutionPolicy {
            effort: routing_resolution
                .effort
                .map(|level| level.as_str().to_string()),
            approval: execution_resolution.approval.value,
            sandbox: execution_resolution.sandbox.value,
            network: execution_resolution.network.policy,
            autocompact: execution_resolution.autocompact.value,
            autocompact_pct: execution_resolution.autocompact_pct.value,
            timeout: None,
            native_config: execution_resolution.native_config,
        },
        provenance,
        warnings,
    })
}

/// The model an artifact is lowered for: the token the agent selected, what it resolves to,
/// and the alias behind it, if any.
pub(crate) struct ModelRef<'a> {
    pub token: &'a str,
    pub canonical_id: &'a str,
    pub alias: Option<&'a ModelAlias>,
}

/// Where a profile is lowered, for the effort the model and harness take.
pub(crate) struct EffortRoute<'a> {
    pub harness: mars_schema::HarnessId,
    /// Every provider's rows; empty when there is no catalog (a package build).
    pub catalog: &'a crate::models::catalog::Catalog,
}

/// A profile resolved for one model and harness, and the warning its effort earned.
pub(crate) struct ModelProfile {
    pub profile: AgentProfile,
    /// Names the model, both levels and why, when the requested effort moved.
    pub effort_moved: Option<reasoning::EffortWarning>,
}

/// The profile as it launches on one model: effort, approval, sandbox and network resolved
/// through the launch bundle's precedence functions, with every layer known at sync time
/// (overlay scalars, the first matching model policy across overlay, profile and settings, the
/// profile's top-level fields, the alias default effort); only the CLI layer is absent. `model`
/// is `None` when the artifact emits no model: no policy or alias applies then.
///
/// The resolved `effort` is the level the harness takes for the model, or `None` to send none.
/// A package build has no catalog, so only the harness's own levels apply.
///
/// Network comes from the Agent's own layers only (overlay, model-policy override, profile).
/// The project's `[settings]` network is not the Agent's: a package build never receives it, and
/// sync reports it once per target instead of once per Agent.
///
/// `list` is the agent's [`ModelList`], whose rules are matched here ahead of the settings policies.
pub(crate) fn profile_for_model(
    profile: &AgentProfile,
    overlay: Option<&AgentOverlay>,
    list: &ModelList,
    settings_policies: &[ModelPolicyRule],
    model: Option<ModelRef<'_>>,
    route: &EffortRoute<'_>,
) -> ModelProfile {
    use mars_schema::agent::{ApprovalMode, SandboxMode};
    let matched = model
        .as_ref()
        .map(|model| {
            list.match_policies(
                settings_policies,
                model.canonical_id,
                model.alias.map(|_| model.token),
            )
        })
        .unwrap_or_default();
    let alias = model.as_ref().and_then(|model| model.alias);
    let mut resolved = profile.clone();
    let mut effort_moved = None;
    resolved.effort = execution::effort_layer(None, None, profile, alias, overlay, &matched)
        .value
        .and_then(|request| {
            let effort = reasoning::resolve_for_route(
                request,
                route.catalog,
                route.harness,
                model.as_ref().map_or("", |model| model.canonical_id),
                "",
                reasoning::harness_set(route.harness),
            );
            effort_moved = effort.warning;
            effort.resolution.level.map(EffortRequest::Level)
        });
    resolved.approval = execution::resolve_approval(None, profile, overlay, &matched)
        .value
        .as_deref()
        .and_then(ApprovalMode::parse);
    resolved.sandbox = execution::resolve_sandbox(None, profile, overlay, &matched)
        .value
        .as_deref()
        .and_then(SandboxMode::parse);
    let network = execution::resolve_network(
        execution::CliNetwork {
            mode: None,
            allow: &[],
            deny: &[],
        },
        profile,
        overlay,
        &matched,
        None,
    )
    .policy;
    resolved.network = network.mode;
    resolved.network_allow = PermissionSet::Add(network.allow);
    resolved.network_deny = PermissionSet::Add(network.deny);
    ModelProfile {
        profile: resolved,
        effort_moved,
    }
}

pub(super) fn matched_policy_string_override(
    matched: &MatchedPolicies,
    key: &str,
    layer: PolicyLayer,
) -> Option<ResolvedField<String>> {
    let (rule, value) = matched.layer(layer)?.setting(key)?;
    Some(ResolvedField {
        value: value.to_string(),
        source: layer.field_source(),
        matched_rule: Some(rule),
    })
}
