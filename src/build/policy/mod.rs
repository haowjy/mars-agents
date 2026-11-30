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
mod limits;
mod list;
mod model;
pub(crate) use model::model_id_of_token;
mod runnable;
pub(crate) mod walk;
use crate::models::reasoning;
pub(crate) use harness::preferred_harness;
pub(crate) use limits::Limits;
use list::MatchedPolicies;
pub(crate) use list::{ListEntry, Matcher, ModelList, Role};
use walk::{Evaluation, Pass};

pub struct PolicyInput<'a> {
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
}

impl<'a> PolicyInput<'a> {
    /// A launch of `agent` with no `-m`, `--harness` or other setting from the caller.
    pub(crate) fn for_agent(
        agent: &'a str,
        profile: &'a AgentProfile,
        runtime_aliases: &'a IndexMap<String, ModelAlias>,
        excluded_harnesses: &'a [mars_schema::HarnessId],
    ) -> Self {
        Self {
            runtime_aliases,
            agent: Some(agent),
            profile,
            model_override: None,
            literal_model: false,
            harness_override: None,
            excluded_harnesses,
            effort_override: None,
            config_effort: None,
            approval_override: None,
            sandbox_override: None,
            network_override: None,
            network_allow: &[],
            network_deny: &[],
        }
    }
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

/// What the evaluator keeps about an entry that cannot run: its row of the route report, and
/// the warnings resolving its model gave.
struct Unrouted {
    row: routing::report::ModelAttemptReport,
    warnings: Vec<String>,
}

type Walked<'l, 'm> = walk::Walk<'l, Attempt<'m>, Unrouted>;

/// An entry that cannot run, with the row that says so: `model` is what it resolved to, if it
/// got that far.
fn unrouted<T>(
    candidate: walk::Candidate<'_>,
    model: &str,
    warnings: &[String],
    reason: walk::Reason,
) -> Evaluation<T, Unrouted> {
    Evaluation::Unroutable {
        reason,
        detail: Unrouted {
            row: routing::report::ModelAttemptReport::unassessed(
                candidate.token().unwrap_or_default(),
                model,
                model::candidate_source(candidate).label(),
            ),
            warnings: warnings.to_vec(),
        },
    }
}

fn selected_alias_token<'a, 'm>(resolved_model: &'a model::ResolvedModel<'m>) -> Option<&'a str> {
    resolved_model
        .alias
        .is_some()
        .then_some(resolved_model.model_token.as_str())
}

/// Every provider's rows, decoded on first use.
fn every_provider<'c>(
    cell: &'c std::cell::OnceCell<(models::ModelsCache, Vec<String>)>,
    cache: &models::ModelsCache,
) -> &'c (models::ModelsCache, Vec<String>) {
    cell.get_or_init(|| {
        let every = cache.with_every_provider();
        let slugs = models::catalog_model_slugs(&every);
        (every, slugs)
    })
}

/// What went wrong with one entry, without the error's category prefix.
fn reason_of(err: &MarsError) -> String {
    match err {
        MarsError::Config(ConfigError::Invalid { message }) => message.clone(),
        other => other.to_string(),
    }
}

/// What every agent's route reads and none changes: the catalog, the installed harnesses and
/// the probe listings read so far. A command that routes many agents builds it once.
pub struct RouteEnv {
    harness_scope: crate::config::targets::HarnessScope,
    cache: models::ModelsCache,
    catalog_slugs: Vec<String>,
    session: CapabilitySession,
    native_auth: crate::harness::host::NativeAuthCache,
    /// Routing for a native copy at sync: an alias that names no model of the catalog is no model
    /// (a copy names a model ID, never a guess).
    sync: bool,
    /// What loading the catalog has to say, repeated in every route's warnings.
    warnings: Vec<String>,
}

impl RouteEnv {
    /// Without `probe_auth` no harness auth command runs: each native harness is `Assumed`, so
    /// the walk ranks as a launch does when the harness is logged in, and a listing past its
    /// freshness is used as it is, never read again.
    pub fn load(
        effective_config: &EffectiveProjectConfig,
        layout: &crate::layout::Layout,
        refresh: models::ModelsRefreshControl,
        probe_auth: bool,
    ) -> Self {
        let mut warnings = Vec::new();
        let harness_scope =
            crate::config::targets::effective_links(&effective_config.settings).harness_scope();
        let ttl_hours = effective_config.settings.models_cache_ttl_hours();
        let providers = effective_config
            .settings
            .catalog_providers
            .clone()
            .unwrap_or_else(models::default_catalog_providers);
        let (cache, catalog_outcome) = match models::ensure_fresh_with_catalog_providers(
            layout.store(),
            ttl_hours,
            refresh.catalog_mode,
            &providers,
        ) {
            Ok(pair) => pair,
            Err(err) => {
                warnings.push(err.to_string());
                (
                    models::read_cache(layout.store(), &providers).unwrap_or_default(),
                    models::RefreshOutcome::Offline,
                )
            }
        };
        warnings.extend(
            models::refresh_diagnostic(&catalog_outcome)
                .filter(|diagnostic| diagnostic.shown(false))
                .map(|diagnostic| diagnostic.message),
        );
        Self {
            harness_scope,
            catalog_slugs: models::catalog_model_slugs(&cache),
            cache,
            session: CapabilitySession::collect(&CapabilityCollectionOptions {
                offline: crate::models::is_mars_offline(),
                probe_refresh: refresh.probe_refresh,
                reread_stale: probe_auth,
            }),
            native_auth: if probe_auth {
                crate::harness::host::NativeAuthCache::default()
            } else {
                crate::harness::host::NativeAuthCache::assumed()
            },
            sync: false,
            warnings,
        }
    }

    /// What sync routes against: it cannot see which harnesses the machine has, so every one
    /// counts as installed and no authentication is probed (a native harness is `Assumed`).
    pub(crate) fn for_sync(
        settings: &crate::config::Settings,
        cache: models::ModelsCache,
        mut session: CapabilitySession,
    ) -> Self {
        let mut installed = session.installed_harnesses();
        installed.extend(
            mars_schema::harness::ALL
                .iter()
                .map(|harness| harness.as_str().to_string()),
        );
        session.extend_installed_harnesses(installed);
        Self {
            harness_scope: crate::config::targets::effective_links(settings).harness_scope(),
            catalog_slugs: models::catalog_model_slugs(&cache),
            cache,
            session,
            native_auth: crate::harness::host::NativeAuthCache::assumed(),
            sync: true,
            warnings: Vec::new(),
        }
    }

    pub(crate) fn installed_harnesses(&self) -> std::collections::HashSet<String> {
        self.session.installed_harnesses()
    }

    /// The capability session and the catalog's model slugs, for a route of one model.
    pub(crate) fn session_and_slugs(&mut self) -> (&mut CapabilitySession, &[String]) {
        (&mut self.session, &self.catalog_slugs)
    }

    pub(crate) fn cache(&self) -> &models::ModelsCache {
        &self.cache
    }
}

/// What one candidate of the walk resolved to: the whole attempt travels with the result, so a
/// deferred model's settings, provider constraints and provenance are not overwritten by a
/// later one.
struct Attempt<'a> {
    model: model::ResolvedModel<'a>,
    matched: MatchedPolicies,
    resolution: harness::HarnessResolution,
    /// A pattern alias that matched no row of the catalog the lists leave in, resolved over
    /// every provider's rows.
    widened: bool,
    /// Why the route is not what the entry looks like: a preferred harness out of reach or
    /// named by the agent but unable to run it, or a route that is not confirmed.
    note: Option<walk::Reason>,
}

/// What every candidate of one agent's walk reads, and what finishes the chosen one.
struct Launch<'a> {
    input: &'a PolicyInput<'a>,
    /// What loading the catalog said, the first of every launch's warnings.
    warnings: &'a [String],
    config: &'a EffectiveProjectConfig,
    overlay: Option<&'a AgentOverlay>,
    list: &'a ModelList,
    scope: &'a crate::config::targets::HarnessScope,
    cache: &'a models::ModelsCache,
    catalog_slugs: &'a [String],
    limits: Limits,
}

/// The evaluator the walk calls for each candidate.
struct Routes<'a, 'e> {
    launch: &'a Launch<'a>,
    session: &'e mut CapabilitySession,
    native_auth: &'e crate::harness::host::NativeAuthCache,
    sync: bool,
    installed: std::collections::HashSet<String>,
    /// Every provider's rows, decoded when pass 2 first needs them.
    every_provider: std::cell::OnceCell<(models::ModelsCache, Vec<String>)>,
}

impl<'a> Routes<'a, '_> {
    /// The harness the agent, its overlay or the model's alias prefers, and why it is out of
    /// reach for this view of the project, if it is.
    fn preference(&self, alias: Option<&ModelAlias>) -> Option<Preference> {
        let launch = self.launch;
        let overlay = launch
            .overlay
            .and_then(|overlay| overlay.harness.as_deref())
            .map(str::trim)
            .filter(|harness| !harness.is_empty());
        let profile = launch.input.profile.harness.as_ref().map(|h| h.as_str());
        let (harness, source) = preferred_harness(
            overlay,
            profile,
            alias.and_then(|alias| alias.harness.as_deref()),
        )?;
        Some(Preference {
            harness: harness.to_string(),
            named_by_agent: source != routing::RouteSource::Alias,
            denial: self.denial(harness),
        })
    }

    /// Why `harness` can't be chosen for this launch: the project's targets, the caller's
    /// exclusions, or a harness Meridian never launches.
    fn denial(&self, harness: &str) -> Option<walk::Reason> {
        let launch = self.launch;
        let code =
            routing::unpinned_denial(launch.scope, launch.input.excluded_harnesses, harness)?;
        let view_code = match code {
            "excluded_by_caller" => "harness_excluded",
            "disabled_target" => "not_a_target",
            _ => "not_launched",
        };
        Some(walk::Reason::new(
            view_code,
            routing::reason_text(code, harness),
        ))
    }

    /// Why no harness offered `model`: the denial of the harness its provider makes it for, when
    /// that harness can't be chosen. A model outside `catalog_providers` has its provider read
    /// from every provider's rows.
    fn denied_home(&self, model: &model::ResolvedModel<'_>) -> Option<walk::Reason> {
        let providers: Vec<String> = match model
            .provider_constraint
            .as_deref()
            .or(model.provider_for_order.as_deref())
        {
            Some(provider) => vec![provider.to_string()],
            None => every_provider(&self.every_provider, self.launch.cache)
                .0
                .models
                .iter()
                .filter(|row| row.id == model.model)
                .map(|row| routing::slug::normalize_provider(&row.provider))
                .collect(),
        };
        providers
            .iter()
            .filter_map(|provider| crate::harness::registry::native_harness_for_provider(provider))
            .find_map(|harness| self.denial(harness.as_str()))
    }

    fn evaluate<'m>(
        &mut self,
        named: walk::Candidate<'_>,
        pass: Pass,
    ) -> Result<Evaluation<Attempt<'m>, Unrouted>, MarsError>
    where
        'a: 'm,
    {
        let launch = self.launch;
        let input = launch.input;
        let miss = model::pattern_miss(
            named,
            input.literal_model,
            input.runtime_aliases,
            launch.cache,
        );
        // With no list set nothing is passed over, and a launch runs as it always has.
        let limits = (pass == Pass::Listed && launch.limits.is_set()).then_some(&launch.limits);
        if let Some(limits) = limits
            && limits.limits_catalog()
            && let Some(alias) = miss
        {
            let outside =
                limits.pattern_unmatched(models::resolve_provider_for_alias(alias, launch.cache));
            return Ok(unrouted(named, "", &[], walk::Reason::passed_over(outside)));
        }
        // Pass 2 resolves a pattern alias that matched nothing over every provider's rows.
        let widened = pass == Pass::Any && miss.is_some();
        let (cache, catalog_slugs) = if widened {
            let every = every_provider(&self.every_provider, launch.cache);
            (&every.0, every.1.as_slice())
        } else {
            (launch.cache, launch.catalog_slugs)
        };
        // A model the caller asked for fails the launch; an entry of the list that cannot be
        // resolved is skipped.
        let candidate = match model::resolve_candidate(
            named,
            input.literal_model,
            input.runtime_aliases,
            cache,
        ) {
            Ok(candidate) => candidate,
            Err(err) if matches!(named, walk::Candidate::Entry(_)) => {
                return Ok(unrouted(
                    named,
                    "",
                    &[],
                    walk::Reason::new("no_model", reason_of(&err)),
                ));
            }
            Err(err) => return Err(err),
        };
        if let Some(outside) = limits.and_then(|limits| {
            limits.provider_outside(
                candidate
                    .provider_constraint
                    .as_deref()
                    .or(candidate.provider_for_order.as_deref()),
            )
        }) {
            return Ok(unrouted(
                named,
                &candidate.model,
                &[],
                walk::Reason::passed_over(outside),
            ));
        }
        if self.sync && candidate.unresolved_alias {
            return Ok(unrouted(
                named,
                "",
                &[],
                walk::Reason::new(
                    "no_model",
                    format!("`{}` names no model of the catalog", candidate.model_token),
                ),
            ));
        }
        let matched = launch.list.match_policies(
            launch.config.settings.model_policies(),
            &candidate.model,
            selected_alias_token(&candidate),
        );
        let default_harness_order = crate::harness::registry::default_harness_order_names();
        let harness_order = launch
            .config
            .settings
            .harness_order
            .as_deref()
            .unwrap_or(default_harness_order.as_slice());
        let native_auth = self.native_auth;
        let result = harness::resolve_harness(
            input,
            candidate.alias,
            launch.overlay,
            harness::HarnessEvidence {
                limits,
                routing: routing::RoutingEvidence {
                    model_id: &candidate.model,
                    provider_for_order: candidate.provider_for_order.as_deref(),
                    provider_constraint: candidate.provider_constraint.as_deref(),
                    settings_provider_order: launch.config.settings.provider_order.as_deref(),
                    config_default_harness: launch.config.settings.default_harness.as_deref(),
                    settings_harness_order: Some(harness_order),
                    allowed: limits.and_then(Limits::harnesses),
                    installed_harnesses: &self.installed,
                    harness_scope: launch.scope.clone(),
                    excluded_harnesses: input.excluded_harnesses,
                    catalog_model_slugs: Some(catalog_slugs),
                },
            },
            &mut *self.session,
            |harness| native_auth.state(harness),
        );
        let preference = self.preference(candidate.alias);
        match result {
            Ok(harness::HarnessAttempt::Selected(resolution)) => {
                let selected = resolution
                    .route_trace
                    .assessments
                    .iter()
                    .find(|assessment| assessment.harness == resolution.route_trace.harness);
                let eligible = selected.is_some_and(|assessment| {
                    assessment.eligibility() == routing::Eligibility::Eligible
                });
                let verified = eligible || resolution.route_trace.selected_by_preference;
                let elsewhere = preference
                    .filter(|preferred| preferred.harness != resolution.harness.value)
                    .and_then(|preferred| {
                        preferred.denial.or_else(|| {
                            preferred.named_by_agent.then(|| {
                                walk::Reason::new(
                                    "other_harness",
                                    format!(
                                        "runs on `{}`: the agent's `harness: {}` can't run it",
                                        resolution.harness.value, preferred.harness
                                    ),
                                )
                            })
                        })
                    });
                let moved = resolution.moved_from.as_ref().map(|outside| {
                    walk::Reason::new(
                        "other_harness",
                        format!("{outside}; running it on `{}`", resolution.harness.value),
                    )
                });
                let note = elsewhere.or(moved).or_else(|| {
                    if verified {
                        return None;
                    }
                    Some(walk::Reason::new(
                        "unverified",
                        format!(
                            "`{}` may not run it: {}",
                            resolution.harness.value,
                            selected
                                .and_then(|assessment| assessment.eligibility_reason())
                                .map_or("not confirmed".to_string(), |code| routing::reason_text(
                                    code,
                                    &resolution.harness.value
                                ))
                        ),
                    ))
                });
                let attempt = Attempt {
                    model: candidate,
                    matched,
                    resolution,
                    widened,
                    note,
                };
                Ok(if verified {
                    Evaluation::eligible(attempt)
                } else {
                    Evaluation::unverified(attempt)
                })
            }
            Ok(harness::HarnessAttempt::Exhausted(trace)) => {
                let row = routing::report::ModelAttemptReport::from_trace(
                    &candidate.model_token,
                    &candidate.model,
                    candidate.model_source.label(),
                    &trace,
                );
                if input.harness_override.is_some()
                    && trace.assessments.iter().any(|assessment| {
                        matches!(
                            assessment.skip_reason,
                            Some("disabled_target" | "excluded_by_caller")
                        )
                    })
                {
                    return Err(launch.failure(
                        "explicit_harness_excluded",
                        format!(
                            "explicit_harness_excluded: harness `{}` is not permitted by configured targets and caller exclusions",
                            input.harness_override.unwrap_or_default()
                        ),
                        row,
                    ));
                }
                let reason = if let Some(denial) = preference.and_then(|preferred| preferred.denial)
                {
                    denial
                } else if candidate.model_token.is_empty() {
                    walk::Reason::new("no_route", "no harness can run the harness's default model")
                } else if !input.literal_model
                    && models::names_no_model(
                        &candidate.model_token,
                        input.runtime_aliases,
                        launch.cache,
                    )
                {
                    walk::Reason::new("no_route", models::no_such_model(&candidate.model_token))
                } else if let Some(denial) = self.denied_home(&candidate) {
                    denial
                } else {
                    walk::Reason::new(
                        "no_route",
                        format!(
                            "no installed, permitted harness offers `{}`",
                            candidate.model_token
                        ),
                    )
                };
                Ok(Evaluation::Unroutable {
                    reason,
                    detail: Unrouted {
                        row,
                        warnings: candidate.warnings,
                    },
                })
            }
            // A harness Meridian can't use here is a denial in both passes; it is no pause.
            Ok(harness::HarnessAttempt::PassedOver(outside)) => {
                Ok(match preference.and_then(|preferred| preferred.denial) {
                    Some(reason) => unrouted(named, "", &candidate.warnings, reason),
                    None => unrouted(
                        named,
                        &candidate.model,
                        &candidate.warnings,
                        walk::Reason::passed_over(outside),
                    ),
                })
            }
            Err(err) if matches!(named, walk::Candidate::Entry(_)) => Ok(unrouted(
                named,
                &candidate.model,
                &candidate.warnings,
                walk::Reason::new("no_model", reason_of(&err)),
            )),
            Err(err) => Err(launch.failure(
                "invalid_config",
                err.to_string(),
                routing::report::ModelAttemptReport::unassessed(
                    &candidate.model_token,
                    &candidate.model,
                    candidate.model_source.label(),
                ),
            )),
        }
    }
}

struct Preference {
    harness: String,
    /// The agent or its overlay named it, not the model's alias.
    named_by_agent: bool,
    denial: Option<walk::Reason>,
}

pub fn resolve_policy(
    effective_config: &EffectiveProjectConfig,
    layout: &crate::layout::Layout,
    input: PolicyInput<'_>,
    refresh: models::ModelsRefreshControl,
) -> Result<ResolvedPolicy, MarsError> {
    let mut env = RouteEnv::load(effective_config, layout, refresh, true);
    resolve_policy_in(&mut env, effective_config, input)
}

/// Opens the walk over an agent's list: `body` gets the list, the launch context and the
/// evaluator, so a launch and a view each walk it their own way with the same evaluator.
fn with_routes<R>(
    env: &mut RouteEnv,
    effective_config: &EffectiveProjectConfig,
    input: &PolicyInput<'_>,
    body: impl FnOnce(&ModelList, &Launch<'_>, &mut Routes<'_, '_>) -> Result<R, MarsError>,
) -> Result<R, MarsError> {
    let overlay = input
        .agent
        .and_then(|name| effective_config.agents.get(name));
    let list = ModelList::build(
        input.profile,
        input
            .agent
            .map_or(&[], |name| effective_config.list_layers(name)),
        effective_config.settings.default_model.as_deref(),
    );
    let RouteEnv {
        harness_scope,
        cache,
        catalog_slugs,
        session,
        native_auth,
        sync,
        warnings,
    } = env;
    let launch = Launch {
        input,
        warnings,
        config: effective_config,
        overlay,
        list: &list,
        scope: harness_scope,
        cache,
        catalog_slugs,
        limits: Limits::new(&effective_config.settings, &effective_config.list_sources),
    };
    let mut routes = Routes {
        launch: &launch,
        installed: session.installed_harnesses(),
        session,
        native_auth,
        sync: *sync,
        every_provider: std::cell::OnceCell::new(),
    };
    body(&list, &launch, &mut routes)
}

pub fn resolve_policy_in(
    env: &mut RouteEnv,
    effective_config: &EffectiveProjectConfig,
    input: PolicyInput<'_>,
) -> Result<ResolvedPolicy, MarsError> {
    if input.literal_model && input.model_override.is_none() {
        return Err(MarsError::Config(ConfigError::Invalid {
            message: "literal model selection requires a model override".into(),
        }));
    }
    with_routes(env, effective_config, &input, |list, launch, routes| {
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
        let linked_exhaustion = !matches!(
            launch.scope,
            crate::config::targets::HarnessScope::Unrestricted
        );

        // A model named on the command line runs alone; otherwise the default and then the backups.
        let walked = walk::walk(
            list,
            input.model_override,
            false,
            launch.limits.harnesses().is_some(),
            |candidate, pass| routes.evaluate(candidate, pass),
        )?;
        let mut report = launch.report(&walked);
        // Only a launch a list changed carries the lists: a list that left everything in, or
        // a pass 2 that found nothing either, adds nothing.
        if (walked.pass == Pass::Any && walked.chose())
            || report
                .model_attempts
                .iter()
                .any(|attempt| attempt.passed_over.is_some())
        {
            report.limits = Some(launch.limits_report(walked.pass));
        }
        let reasons: String = walked
            .unroutable_reasons()
            .map(|(_, reason)| format!("; {}", reason.message))
            .collect();
        let mut warnings = launch.warnings.to_vec();
        // What resolving the model tried first said.
        warnings.extend(
            walked
                .assessments
                .iter()
                .find_map(|assessment| match &assessment.outcome {
                    walk::Outcome::Evaluated(Evaluation::Routable { value, .. }) => {
                        Some(value.model.warnings.clone())
                    }
                    walk::Outcome::Evaluated(Evaluation::Unroutable { detail, .. }) => {
                        Some(detail.warnings.clone())
                    }
                    _ => None,
                })
                .into_iter()
                .flatten(),
        );
        let pass = walked.pass;
        let Some(walk::Selected {
            position: selected_index,
            value: attempt,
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
                ) + &reasons,
                report: Box::new(report),
            });
        };
        // The project's list replaced the user's: say so when the user's would have passed over
        // what runs.
        let user = launch.limits.replaced();
        if report.limits.is_none()
            && user.is_set()
            && (user
                .harness_outside(&attempt.resolution.harness.value)
                .is_some()
                || user
                    .provider_outside(
                        attempt
                            .model
                            .provider_constraint
                            .as_deref()
                            .or(attempt.model.provider_for_order.as_deref()),
                    )
                    .is_some())
        {
            report.limits = Some(launch.limits_report(pass));
        }
        report.select(selected_index);
        let mut provenance = BTreeMap::new();
        if attempt.widened {
            provenance.insert("model_every_provider".to_string(), "true".to_string());
        }
        // `--harness` runs wherever it is asked; the lists limit only what is chosen for it.
        if let Some(outside) = input
            .harness_override
            .and_then(|harness| launch.limits.harness_outside(harness))
        {
            warnings.push(format!("{outside}; running it because it was asked for"));
        }
        if let Some(outside) = &attempt.resolution.moved_from {
            let line = format!(
                "`{}`: {outside}; running it on `{}`",
                attempt.model.model_token, attempt.resolution.harness.value
            );
            provenance.insert("harness_moved".to_string(), line.clone());
            warnings.push(line);
        }
        if selected_index == 0
            && let Some(passed_over) = &report.model_attempts[0].passed_over
        {
            warnings.push(if input.model_override.is_some() {
                format!(
                    "`{primary_model_token}`: {passed_over}; running it because it was asked for"
                )
            } else {
                format!(
                    "{primary_model} passed over ({passed_over}); running it on `{}` because nothing the lists leave in could run",
                    attempt.resolution.harness.value
                )
            });
        }
        let model_fallback = (selected_index != 0).then(|| {
            warnings.extend(attempt.model.warnings.iter().cloned());
            warnings.push(match &report.model_attempts[0].passed_over {
                Some(passed_over) => format!(
                    "{primary_model} passed over ({passed_over}); running `{}` on `{}`",
                    attempt.model.model_token, attempt.resolution.harness.value
                ),
                None => format!(
                    "no eligible route for {primary_model}{}; fell back to `{}` on `{}`",
                    if linked_exhaustion {
                        " on linked harnesses"
                    } else {
                        ""
                    },
                    attempt.model.model_token,
                    attempt.resolution.harness.value
                ),
            });
            (
                primary_model_token.clone(),
                attempt.model.model_token.clone(),
            )
        });
        provenance.insert(
            "model_fallback_applied".to_string(),
            model_fallback.is_some().to_string(),
        );
        if let Some((from, to)) = &model_fallback {
            provenance.insert("model_fallback_from".to_string(), from.clone());
            provenance.insert("model_fallback_to".to_string(), to.clone());
        }
        Ok(launch.finish(attempt, report, warnings, provenance))
    })
}

/// What `meridian spawn` would run for an agent, as sync can tell it.
#[derive(Debug, Clone)]
pub(crate) struct SpawnRoute {
    pub harness: mars_schema::HarnessId,
    /// `None` when the agent sets no model and the harness picks.
    pub model: Option<RoutedModel>,
}

/// A model token as a launch resolves it: the model ID and the providers routing reads.
#[derive(Debug, Clone)]
pub(crate) struct RoutedModel {
    pub token: String,
    pub model_id: String,
    pub provider_for_order: Option<String>,
    pub provider_constraint: Option<String>,
}

impl RoutedModel {
    fn of(model: model::ResolvedModel<'_>) -> Self {
        Self {
            token: model.model_token,
            model_id: model.model,
            provider_for_order: model.provider_for_order,
            provider_constraint: model.provider_constraint,
        }
    }

    /// What `token` names in `cache`; `None` for an alias the catalog resolves to no model.
    pub(crate) fn resolve(
        token: &str,
        aliases: &IndexMap<String, ModelAlias>,
        cache: &models::ModelsCache,
    ) -> Option<Self> {
        model::resolve_candidate(walk::Candidate::Asked(token), false, aliases, cache)
            .ok()
            .filter(|model| !model.unresolved_alias && !model.model.trim().is_empty())
            .map(Self::of)
    }
}

/// The harness and model of a launch of the agent with no `-m`: the launch's own walk, so a copy
/// written at sync names what a spawn runs. `None` when nothing routes; an error is a launch that would fail.
pub(crate) fn spawn_route(
    env: &mut RouteEnv,
    effective_config: &EffectiveProjectConfig,
    input: PolicyInput<'_>,
) -> Result<Option<SpawnRoute>, MarsError> {
    with_routes(env, effective_config, &input, |list, launch, routes| {
        let walked = walk::walk(
            list,
            None,
            false,
            launch.limits.harnesses().is_some(),
            |candidate, pass| routes.evaluate(candidate, pass),
        )?;
        Ok(walked.into_selected().and_then(|chosen| {
            let attempt = chosen.value;
            Some(SpawnRoute {
                harness: mars_schema::harness::parse(&attempt.resolution.harness.value)?,
                model: chosen
                    .candidate
                    .token()
                    .is_some()
                    .then(|| RoutedModel::of(attempt.model)),
            })
        }))
    })
}

/// How each entry of an agent's list would route, in list order: the harness and effort it runs
/// with and what to note about the route, or why it cannot run. The same walk and evaluator as a
/// launch, assessing every entry.
pub(crate) fn assess_entries(
    env: &mut RouteEnv,
    effective_config: &EffectiveProjectConfig,
    input: PolicyInput<'_>,
) -> Result<Vec<(ListEntry, EntryOutcome)>, MarsError> {
    with_routes(env, effective_config, &input, |list, launch, routes| {
        let walked = walk::walk(
            list,
            None,
            true,
            launch.limits.harnesses().is_some(),
            |candidate, pass| routes.evaluate(candidate, pass),
        )?;
        let report = launch.report(&walked);
        let mut rows = Vec::new();
        for (position, assessment) in walked.assessments.into_iter().enumerate() {
            let walk::Candidate::Entry(entry) = assessment.candidate else {
                continue;
            };
            let walk::Outcome::Evaluated(evaluation) = assessment.outcome else {
                unreachable!("assessing every entry evaluates each")
            };
            let route = match evaluation {
                Evaluation::Unroutable { reason, .. } => Err(reason),
                Evaluation::Routable { value: attempt, .. } => {
                    // Pass 2 ran an entry pass 1 set aside: the row keeps why.
                    let note = assessment.deferred.or_else(|| attempt.note.clone());
                    let model_id = attempt.widened.then(|| attempt.model.model.clone());
                    let mut report = report.clone();
                    report.select(position);
                    let policy = launch.finish(attempt, report, Vec::new(), BTreeMap::new());
                    Ok(EntryRoute {
                        model_id,
                        harness: policy.routing.harness,
                        effort: policy.execution_policy.effort,
                        note,
                    })
                }
            };
            rows.push((entry.clone(), route));
        }
        Ok(rows)
    })
}

/// Where an entry runs, or why it cannot.
pub(crate) type EntryOutcome = Result<EntryRoute, walk::Reason>;

/// An entry that can run: where, and what to say about it.
pub(crate) struct EntryRoute {
    /// The model ID, when only every provider's catalog resolves the alias.
    pub model_id: Option<String>,
    pub harness: String,
    pub effort: Option<String>,
    pub note: Option<walk::Reason>,
}

impl Launch<'_> {
    fn empty_report(&self) -> routing::report::RouteDecisionReport {
        routing::report::RouteDecisionReport::new(
            self.scope,
            &self.config.target_source,
            self.input.excluded_harnesses,
        )
    }

    /// The route report of a finished walk: a row for each entry it evaluated, in order, with
    /// why pass 1 passed the entry over.
    fn report(&self, walked: &Walked<'_, '_>) -> routing::report::RouteDecisionReport {
        let mut report = self.empty_report();
        report.model_attempts = walked
            .assessments
            .iter()
            .filter_map(|assessment| {
                let mut row = match &assessment.outcome {
                    walk::Outcome::Evaluated(Evaluation::Routable { value, .. }) => {
                        routing::report::ModelAttemptReport::from_trace(
                            &value.model.model_token,
                            &value.model.model,
                            value.model.model_source.label(),
                            &value.resolution.route_trace,
                        )
                    }
                    walk::Outcome::Evaluated(Evaluation::Unroutable { detail, .. }) => {
                        detail.row.clone()
                    }
                    _ => return None,
                };
                row.passed_over = assessment
                    .deferred
                    .as_ref()
                    .and_then(|reason| reason.passed_over.clone());
                Some(row)
            })
            .collect();
        report
    }

    /// A launch that fails at the candidate whose row is `row`.
    fn failure(
        &self,
        code: &'static str,
        message: String,
        row: routing::report::ModelAttemptReport,
    ) -> MarsError {
        let mut report = self.empty_report();
        report.model_attempts.push(row);
        report.outcome = routing::report::SelectionOutcome::ExplicitConstraintError;
        MarsError::Selection {
            code,
            message,
            report: Box::new(report),
        }
    }

    fn limits_report(&self, pass: Pass) -> routing::report::LimitsReport {
        let (harness_order, catalog_providers) = self.limits.report();
        routing::report::LimitsReport {
            pass: if pass == Pass::Any { 2 } else { 1 },
            harness_order,
            catalog_providers,
        }
    }

    /// The policy of the chosen attempt: its execution fields and the routing a launch bundle
    /// carries. `warnings` and `provenance` hold what the caller already learned.
    fn finish(
        &self,
        attempt: Attempt<'_>,
        report: routing::report::RouteDecisionReport,
        mut warnings: Vec<String>,
        mut provenance: BTreeMap<String, String>,
    ) -> ResolvedPolicy {
        let Attempt {
            model: resolved_model,
            matched: matched_policy,
            resolution: harness_resolution,
            ..
        } = attempt;
        let input = self.input;
        let overlay = self.overlay;
        let effective_config = self.config;
        let cache = self.cache;

        provenance.insert(
            "model_source".to_string(),
            resolved_model.model_source.label().to_string(),
        );

        warnings.extend(harness_resolution.warnings);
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
            input,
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
        ResolvedPolicy {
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
        }
    }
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
