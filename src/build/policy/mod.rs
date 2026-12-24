use mars_schema::agent::CrossFamilyCategory;
use mars_schema::model_policy::ModelPolicyRule;
use std::collections::BTreeMap;
use std::sync::OnceLock;

use indexmap::IndexMap;

use crate::build::bundle::ExecutionPolicy;
use crate::config::{ComposedOverlay, EffectiveProjectConfig};
use crate::error::{ConfigError, MarsError};
use crate::harness::host::{CapabilityCollectionOptions, CapabilitySession};
use crate::models::disabled::DisabledModels;
use crate::models::{self, ModelAlias};
use crate::routing;
use mars_schema::agent::{AgentProfile, EffortRequest};
use mars_schema::network::{NetworkHost, NetworkPolicy};
use mars_schema::permission_set::PermissionSet;

mod execution;
mod harness;
mod list;
mod model;
pub(crate) use model::{RoutedModel, model_id_of_token};
mod runnable;
pub(crate) mod walk;
use crate::models::reasoning;
use list::MatchedPolicies;
pub(crate) use list::{ListEntry, LostDefault, Matcher, ModelList, Role};
use walk::Evaluation;

/// Where inherited defaults rank relative to the agent's profile and `[agents.NAME]` overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InheritedRank {
    /// Below the agent's profile and `[agents.NAME]` overlay, above `[settings]`.
    #[default]
    BelowProfile,
    /// Above the agent's profile and `[agents.NAME]` overlay, below CLI flags.
    AboveProfile,
}

/// Launch settings inherited from a source session.
#[derive(Debug, Clone, Default)]
pub struct InheritedDefaults {
    pub rank: InheritedRank,
    pub model: Option<String>,
    pub harness: Option<mars_schema::HarnessId>,
    pub effort: Option<EffortRequest>,
    pub approval: Option<String>,
    pub sandbox: Option<String>,
}

const EMPTY_INHERITED: InheritedDefaults = InheritedDefaults {
    rank: InheritedRank::BelowProfile,
    model: None,
    harness: None,
    effort: None,
    approval: None,
    sandbox: None,
};

pub struct PolicyInput<'a> {
    pub runtime_aliases: &'a IndexMap<String, ModelAlias>,
    pub dependency_aliases: Option<&'a IndexMap<String, ModelAlias>>,
    pub agent: Option<&'a str>,
    pub profile: &'a AgentProfile,
    pub profile_file: Option<&'a std::path::Path>,
    pub model_override: Option<&'a str>,
    pub literal_model: bool,
    pub harness_override: Option<&'a str>,
    /// When set, evaluate candidates strictly against this single harness (ignoring profile,
    /// overlay, and alias harness pins, without inferring its native provider for unknown models).
    pub target_harness: Option<mars_schema::HarnessId>,
    pub excluded_harnesses: &'a [mars_schema::HarnessId],
    pub effort_override: Option<EffortRequest>,
    pub config_effort: Option<EffortRequest>,
    pub approval_override: Option<&'a str>,
    pub sandbox_override: Option<&'a str>,
    pub inherited: &'a InheritedDefaults,
    pub network_override: Option<&'a NetworkPolicy>,
    pub network_allow: &'a [NetworkHost],
    pub network_deny: &'a [NetworkHost],
    /// The spawning session's model ID, when known (from `--spawner-model`).
    pub spawner_model: Option<&'a str>,
}

/// An agent's effective `cross-family`, and which layer set it.
pub(crate) struct CrossFamily<'a> {
    /// The categories that apply: the layer's list without the unknown ones, which load with a
    /// warning and are ignored.
    pub categories: Vec<String>,
    /// `None` when nothing did: the profile has none and no config file sets one.
    pub layer: Option<PolicyLayer>,
    /// The config file that set it, for `Overlay` and `Settings`.
    pub file: Option<&'a std::path::Path>,
}

/// The agent's `[agents.<name>]` `cross-family` (composed across the config files) when set,
/// else `[settings] cross-family`, else the profile's. `[]` at a layer turns it off.
pub(crate) fn effective_cross_family<'a>(
    profile: &'a AgentProfile,
    overlay: Option<&'a ComposedOverlay>,
    config: &'a EffectiveProjectConfig,
) -> CrossFamily<'a> {
    let (categories, layer, file) = if let Some(overlay) = overlay
        && let Some(categories) = &overlay.cross_family
    {
        (
            categories,
            Some(PolicyLayer::Overlay),
            overlay.cross_family_file.as_deref(),
        )
    } else if let Some(categories) = &config.settings.cross_family {
        (
            categories,
            Some(PolicyLayer::Settings),
            config.cross_family_file.as_deref(),
        )
    } else {
        let profile_set = !profile.cross_family.is_empty();
        (
            &profile.cross_family,
            profile_set.then_some(PolicyLayer::Profile),
            None,
        )
    };
    CrossFamily {
        categories: categories
            .iter()
            .filter(|category| CrossFamilyCategory::parse(category).is_some())
            .cloned()
            .collect(),
        layer,
        file,
    }
}

impl<'a> PolicyInput<'a> {
    /// A launch with no agent, and no `-m`, `--harness` or other setting from the caller.
    pub(crate) fn new(
        profile: &'a AgentProfile,
        runtime_aliases: &'a IndexMap<String, ModelAlias>,
    ) -> Self {
        Self {
            runtime_aliases,
            dependency_aliases: None,
            agent: None,
            profile,
            profile_file: None,
            model_override: None,
            literal_model: false,
            harness_override: None,
            target_harness: None,
            excluded_harnesses: &[],
            effort_override: None,
            config_effort: None,
            approval_override: None,
            sandbox_override: None,
            inherited: &EMPTY_INHERITED,
            network_override: None,
            network_allow: &[],
            network_deny: &[],
            spawner_model: None,
        }
    }

    /// A launch of `agent` with no `-m`, `--harness` or other setting from the caller.
    pub(crate) fn for_agent(
        agent: &'a str,
        profile: &'a AgentProfile,
        runtime_aliases: &'a IndexMap<String, ModelAlias>,
        excluded_harnesses: &'a [mars_schema::HarnessId],
    ) -> Self {
        Self {
            agent: Some(agent),
            excluded_harnesses,
            ..Self::new(profile, runtime_aliases)
        }
    }
}

pub struct ResolvedPolicy {
    pub routing: crate::build::bundle::Routing,
    /// The warning for an effort that moved to a level the model takes.
    pub effort_moved: Option<reasoning::EffortWarning>,
    pub execution_policy: ExecutionPolicy,
    /// Ordered `append_instructions` pieces from alias, agent, and agent's model entry/policy.
    pub append_instructions: Vec<crate::build::bundle::AppendInstructionPiece>,
    /// Pieces replaced by a higher config layer, for `mars agents show`.
    pub replaced_append_instructions: Vec<crate::build::bundle::ReplacedInstructionPiece>,
    pub provenance: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

/// The layers a model or a layered field comes from. Where `Inherited` ranks depends on the
/// launch's `InheritedRank`, so compare layers with `precedence`, the order
/// `resolve_policy_field` lists them in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PolicySource {
    Cli,
    OverlayModelPolicy,
    Overlay,
    ProfileModelPolicy,
    Profile,
    Inherited,
    SettingsModelPolicy,
    Config,
    Project,
    Alias,
    ConfigOrder,
    Provider,
    Unset,
}

impl PolicySource {
    /// Precedence rank (lower beats higher) for the given inherited tier position.
    pub(super) fn precedence(self, rank: InheritedRank) -> u8 {
        match (self, rank) {
            (Self::Cli, _) => 0,
            (Self::Inherited, InheritedRank::AboveProfile) => 1,
            (Self::OverlayModelPolicy, _) => 2,
            (Self::Overlay, _) => 3,
            (Self::ProfileModelPolicy, _) => 4,
            (Self::Profile, _) => 5,
            (Self::Inherited, InheritedRank::BelowProfile) => 6,
            (Self::SettingsModelPolicy, _) => 7,
            (Self::Config, _) => 8,
            (Self::Project, _) => 9,
            (Self::Alias, _) => 10,
            (Self::ConfigOrder, _) => 11,
            (Self::Provider, _) => 12,
            (Self::Unset, _) => 13,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Overlay => "overlay",
            Self::OverlayModelPolicy => "overlay-model-policy",
            Self::Profile => "profile",
            Self::ProfileModelPolicy => "profile-model-policy",
            Self::Inherited => "inherited",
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
            crate::routing::RouteSource::Inherited => Self::Inherited,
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
    /// `overlay`, `profile` or `settings`: how `matched_policy_rule`, `cross_family_source` and
    /// `mars agents show` name the layer.
    pub(crate) fn label(self) -> &'static str {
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
        format!("{}:{}", self.layer.label(), self.index)
    }
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedField<T> {
    pub(super) value: T,
    pub(super) source: PolicySource,
    pub(super) matched_rule: Option<MatchedPolicyRuleRef>,
}

/// One matched entry or `model-policies` rule, with its originating name and config file.
#[derive(Debug, Clone)]
pub(super) struct MatchedRule {
    pub(super) index: usize,
    pub(super) name: String,
    pub(super) file: Option<std::path::PathBuf>,
    pub(super) overrides: mars_schema::model_policy::ModelPolicyOverride,
}

/// The rules of one layer that are about the chosen model, in precedence order.
#[derive(Debug, Clone)]
pub(super) struct MatchedModelPolicy {
    pub(super) layer: PolicyLayer,
    pub(super) rules: Vec<MatchedRule>,
}

impl MatchedModelPolicy {
    /// The first rule that sets `key`, and its value.
    pub(super) fn setting(&self, key: &str) -> Option<(MatchedPolicyRuleRef, &str)> {
        self.rules.iter().find_map(|matched| {
            let rule = MatchedPolicyRuleRef {
                layer: self.layer,
                index: matched.index,
            };
            Some((rule, matched.overrides.get(key)?))
        })
    }

    /// What names the match when no single setting decides: the first rule that sets anything,
    /// else the first rule.
    pub(super) fn matched_rule_ref(&self) -> MatchedPolicyRuleRef {
        let matched = self
            .rules
            .iter()
            .find(|matched| !matched.overrides.is_empty())
            .unwrap_or(&self.rules[0]);
        MatchedPolicyRuleRef {
            layer: self.layer,
            index: matched.index,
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

impl Evaluation<Attempt<'_>, Unrouted> {
    fn row(&self) -> routing::report::ModelAttemptReport {
        match self {
            Evaluation::Routable { value, .. } => routing::report::ModelAttemptReport::from_trace(
                &value.model.model_token,
                &value.model.model,
                value.model.model_source.label(),
                &value.resolution.route_trace,
            ),
            Evaluation::Unroutable { detail, .. } => detail.row.clone(),
        }
    }

    /// What resolving the candidate's model said.
    fn warnings(&self) -> &[String] {
        match self {
            Evaluation::Routable { value, .. } => &value.model.warnings,
            Evaluation::Unroutable { detail, .. } => &detail.warnings,
        }
    }
}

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
    /// The spawning session's model ID, when known. Its lab is resolved lazily on first need so
    /// spawns of agents without `cross-family` never decode the full catalog.
    spawner_model: Option<String>,
    spawner_lab: OnceLock<Option<String>>,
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
        warnings.extend(
            DisabledModels::new(&effective_config.disabled_model_sources, &cache.catalog)
                .unknown_entries(),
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
            spawner_model: None,
            spawner_lab: OnceLock::new(),
            warnings,
        }
    }

    pub(crate) fn with_spawner_model(mut self, spawner_model: Option<String>) -> Self {
        self.spawner_model = spawner_model;
        self.spawner_lab = OnceLock::new();
        self
    }

    fn spawner_lab(&self) -> Option<&str> {
        let model = self.spawner_model.as_deref()?.trim();
        if model.is_empty() {
            return None;
        }
        self.spawner_lab
            .get_or_init(|| models::model_family(model, &self.cache.catalog))
            .as_deref()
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
            spawner_model: None,
            spawner_lab: OnceLock::new(),
            warnings: Vec::new(),
        }
    }

    pub(crate) fn installed_harnesses(&self) -> std::collections::HashSet<String> {
        self.session.installed_harnesses()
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
    /// Why the route is not what the entry looks like: a preferred harness out of reach or
    /// named by the agent but unable to run it, or a route that is not confirmed.
    note: Option<walk::Reason>,
}

/// One agent's walk: the evaluator the walk calls for each candidate, and what finishes the
/// chosen one.
struct Routes<'a> {
    env: &'a mut RouteEnv,
    input: &'a PolicyInput<'a>,
    config: &'a EffectiveProjectConfig,
    overlay: Option<&'a ComposedOverlay>,
    list: &'a ModelList,
    installed: std::collections::HashSet<String>,
}

impl<'a> Routes<'a> {
    fn new(
        env: &'a mut RouteEnv,
        config: &'a EffectiveProjectConfig,
        input: &'a PolicyInput<'a>,
        list: &'a ModelList,
    ) -> Self {
        Self {
            installed: env.installed_harnesses(),
            overlay: input.agent.and_then(|name| config.agents.get(name)),
            env,
            input,
            config,
            list,
        }
    }

    /// The harness the launch asks for and why it is out of reach for this view of the project,
    /// if it is.
    fn preference(&self, asked: Option<(&str, routing::RouteSource)>) -> Option<Preference> {
        let (harness, source) = asked?;
        Some(Preference {
            harness: harness.to_string(),
            named_by_agent: matches!(
                source,
                routing::RouteSource::Cli
                    | routing::RouteSource::Overlay
                    | routing::RouteSource::Profile
            ),
            denial: self.denial(harness),
        })
    }

    /// Why `harness` can't be chosen: the project's targets or the caller's exclusions.
    fn denial(&self, harness: &str) -> Option<walk::Reason> {
        let code = routing::permission_denial(
            &self.env.harness_scope,
            self.input.excluded_harnesses,
            harness,
        )?;
        Some(walk::Reason::new(code, routing::reason_text(code, harness)))
    }

    /// Why no harness offered `model`: the denial of the harness its provider makes it for, when
    /// that harness can't be chosen.
    fn denied_home(&self, model: &model::ResolvedModel<'_>) -> Option<walk::Reason> {
        let provider = model
            .provider_constraint
            .as_deref()
            .or(model.provider_for_order.as_deref())?;
        let home = crate::harness::registry::native_harness_for_provider(provider)?;
        self.denial(home.as_str())
    }

    /// A candidate `disabled-models` keeps from running: asked for, it fails the launch; in a
    /// list, the walk goes on.
    fn disabled<T>(
        &self,
        named: walk::Candidate<'_>,
        message: String,
        row: routing::report::ModelAttemptReport,
        warnings: Vec<String>,
    ) -> Result<Evaluation<T, Unrouted>, MarsError> {
        if matches!(named, walk::Candidate::Asked(_)) {
            return Err(self.failure(walk::MODEL_DISABLED, message, row));
        }
        Ok(Evaluation::Unroutable {
            reason: walk::Reason::new(walk::MODEL_DISABLED, message),
            detail: Unrouted { row, warnings },
        })
    }

    fn evaluate<'m>(
        &mut self,
        named: walk::Candidate<'_>,
    ) -> Result<Evaluation<Attempt<'m>, Unrouted>, MarsError>
    where
        'a: 'm,
    {
        let input = self.input;
        // A model the caller asked for fails the launch; an entry of the list that cannot be
        // resolved is skipped.
        let candidate = match model::resolve_candidate(
            named,
            input.literal_model,
            input.runtime_aliases,
            &self.env.cache,
        ) {
            Ok(candidate) => candidate,
            Err(err)
                if matches!(
                    named,
                    walk::Candidate::Entry(_) | walk::Candidate::Inherited(_)
                ) =>
            {
                return Ok(unrouted(
                    named,
                    "",
                    &[],
                    walk::Reason::new("no_model", reason_of(&err)),
                ));
            }
            Err(err) => return Err(err),
        };
        if self.env.sync && candidate.unresolved_alias {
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
        let disabled =
            DisabledModels::new(&self.config.disabled_model_sources, &self.env.cache.catalog);
        if !candidate.model.trim().is_empty() {
            let by = disabled.of_model(
                &candidate.model,
                candidate
                    .provider_constraint
                    .as_deref()
                    .or(candidate.provider_for_order.as_deref()),
            );
            if !by.is_empty() {
                let row = routing::report::ModelAttemptReport::unassessed(
                    &candidate.model_token,
                    &candidate.model,
                    candidate.model_source.label(),
                );
                let message =
                    models::disabled::message(&format!("model `{}`", candidate.model), &by);
                return self.disabled(named, message, row, candidate.warnings);
            }
        }
        let matched = self.list.match_policies(
            self.config.settings.model_policies(),
            self.config.model_policies_file.as_deref(),
            &candidate.model,
            selected_alias_token(&candidate),
        );
        let default_harness_order = crate::harness::registry::default_harness_order_names();
        let harness_order = self
            .config
            .settings
            .harness_order
            .as_deref()
            .unwrap_or(default_harness_order.as_slice());
        let native_auth = &self.env.native_auth;
        let routed = harness::route_preferred(
            input,
            candidate.alias,
            self.overlay,
            candidate.model_source,
            routing::RoutingEvidence {
                model_id: &candidate.model,
                provider_for_order: candidate.provider_for_order.as_deref(),
                provider_constraint: candidate.provider_constraint.as_deref(),
                settings_provider_order: self.config.settings.provider_order.as_deref(),
                config_default_harness: self.config.settings.default_harness.as_deref(),
                settings_harness_order: Some(harness_order),
                installed_harnesses: &self.installed,
                harness_scope: self.env.harness_scope.clone(),
                excluded_harnesses: input.excluded_harnesses,
                catalog_model_slugs: Some(&self.env.catalog_slugs),
                disabled: Some(disabled),
            },
            &mut self.env.session,
            |harness| native_auth.state(harness),
        );
        let (asked, result) = match routed {
            Ok((asked, attempt)) => (asked, Ok(attempt)),
            Err(err) => (None, Err(err)),
        };
        let preference = self.preference(asked);
        match result {
            Ok(harness::HarnessAttempt::Selected(resolution)) => {
                // Below the profile, an inherited model may not move a new agent off a reachable
                // harness it declared; above the profile (same agent), it may route like `-m`.
                if matches!(named, walk::Candidate::Inherited(_))
                    && self.input.inherited.rank == InheritedRank::BelowProfile
                    && let Some(preferred) = preference.as_ref().filter(|p| p.named_by_agent)
                    && preferred.harness != resolution.harness.value
                    && resolution.route_trace.assessments.iter().any(|assessment| {
                        assessment.harness == preferred.harness
                            && assessment.installed
                            && matches!(
                                assessment.eligibility_reason(),
                                Some(
                                    "no_model_match"
                                        | "incompatible_harness"
                                        | "provider_constraint_unsatisfied"
                                )
                            )
                    })
                {
                    let reason = walk::Reason::new(
                        "other_harness",
                        format!("the agent's `harness: {}` can't run it", preferred.harness),
                    );
                    let row = routing::report::ModelAttemptReport::from_trace(
                        &candidate.model_token,
                        &candidate.model,
                        candidate.model_source.label(),
                        &resolution.route_trace,
                    );
                    return Ok(Evaluation::Unroutable {
                        reason,
                        detail: Unrouted {
                            row,
                            warnings: candidate.warnings,
                        },
                    });
                }
                let selected = resolution.route_trace.selected_assessment();
                let eligible = selected.is_some_and(|assessment| {
                    assessment.eligibility() == routing::Eligibility::Eligible
                });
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
                let note = elsewhere.or_else(|| {
                    if eligible {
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
                    note,
                };
                let same_spawner_lab = matches!(
                    named,
                    walk::Candidate::Entry(_) | walk::Candidate::Inherited(_)
                ) && mars_schema::agent::crosses_lab(
                    &effective_cross_family(self.input.profile, self.overlay, self.config)
                        .categories,
                ) && self.env.spawner_lab().is_some_and(|spawner_lab| {
                    let candidate_lab = (!attempt.model.unresolved_alias)
                        .then(|| {
                            models::model_family(&attempt.model.model, &self.env.cache.catalog)
                        })
                        .flatten();
                    candidate_lab
                        .as_deref()
                        .is_none_or(|lab| lab == spawner_lab)
                });
                Ok(if same_spawner_lab {
                    Evaluation::cross_family_lab(attempt)
                } else {
                    Evaluation::eligible(attempt)
                })
            }
            Ok(harness::HarnessAttempt::Exhausted(trace)) => {
                let row = routing::report::ModelAttemptReport::from_trace(
                    &candidate.model_token,
                    &candidate.model,
                    candidate.model_source.label(),
                    &trace,
                );
                if let Some(message) = trace.disabled_message(&candidate.model) {
                    return self.disabled(named, message, row, candidate.warnings);
                }
                if input.harness_override.is_some()
                    && trace.assessments.iter().any(|assessment| {
                        matches!(
                            assessment.skip_reason,
                            Some("disabled_target" | "excluded_by_caller")
                        )
                    })
                {
                    return Err(self.failure(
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
                        &self.env.cache,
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
            Err(err)
                if matches!(
                    named,
                    walk::Candidate::Entry(_) | walk::Candidate::Inherited(_)
                ) =>
            {
                Ok(unrouted(
                    named,
                    &candidate.model,
                    &candidate.warnings,
                    walk::Reason::new("no_model", reason_of(&err)),
                ))
            }
            Err(err) => Err(self.failure(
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
    let mut env = RouteEnv::load(effective_config, layout, refresh, true)
        .with_spawner_model(input.spawner_model.map(str::to_owned));
    let list = ModelList::for_agent(effective_config, input.agent, input.profile);
    resolve_policy_in(&mut env, effective_config, input, &list)
}

pub(crate) fn resolve_policy_in(
    env: &mut RouteEnv,
    effective_config: &EffectiveProjectConfig,
    input: PolicyInput<'_>,
    list: &ModelList,
) -> Result<ResolvedPolicy, MarsError> {
    if input.literal_model && input.model_override.is_none() {
        return Err(MarsError::Config(ConfigError::Invalid {
            message: "literal model selection requires a model override".into(),
        }));
    }
    let mut routes = Routes::new(env, effective_config, &input, list);
    // A model named on the command line runs alone; otherwise the inherited model (when ranked
    // above the profile, or when the agent sets no default of its own), then the default and
    // backups.
    let walked = walk::walk(
        list,
        input.model_override,
        input
            .inherited
            .model
            .as_deref()
            .map(|model| (model, input.inherited.rank)),
        false,
        |candidate| routes.evaluate(candidate),
    )?;
    let report = routes.report(&walked);
    let first_warnings = first_warnings(&walked);
    let first_was_cross_family_lab =
        walked.first_evaluated_rank() == Some(walk::Rank::CrossFamilyLab);
    let first_reason = first_unroutable_reason(&walked);
    let inherited_model = match walked.first_evaluated() {
        Some((walk::Candidate::Inherited(model), _)) => Some(model),
        _ => None,
    };
    let reasons = exhaustion_reasons(&walked);
    let Some(walk::Selected {
        position,
        value: attempt,
        ..
    }) = walked.into_selected()
    else {
        return Err(routes.exhausted(report, &reasons, inherited_model));
    };
    Ok(routes.chosen(
        attempt,
        report,
        position,
        first_warnings,
        first_was_cross_family_lab,
        inherited_model,
        first_reason.as_ref(),
    ))
}

fn first_unroutable_reason(walked: &Walked<'_, '_>) -> Option<walk::Reason> {
    match walked.first_evaluated()? {
        (_, Evaluation::Unroutable { reason, .. }) => Some(reason.clone()),
        (_, Evaluation::Routable { .. }) => None,
    }
}

fn first_warnings(walked: &Walked<'_, '_>) -> Vec<String> {
    walked
        .evaluations()
        .next()
        .map(|first| first.warnings().to_vec())
        .unwrap_or_default()
}

fn exhaustion_reasons(walked: &Walked<'_, '_>) -> String {
    walked
        .unroutable_reasons()
        .map(|(_, reason)| format!("; {}", reason.message))
        .collect()
}

/// A launch's policy, and every entry of the agent's list as the same walk assesses it.
pub(crate) struct Assessed {
    /// What a launch with no `-m` runs, or why nothing does: the walk's chosen candidate.
    pub launch: Result<ResolvedPolicy, MarsError>,
    pub entries: Vec<(ListEntry, EntryOutcome)>,
    /// Why the first candidate the launch tried cannot run.
    pub first_reason: Option<walk::Reason>,
}

/// How each entry of an agent's list would route, in list order: the harness and effort it runs
/// with and what to note about the route, or why it cannot run. One walk assessing every entry,
/// with the evaluator of a launch, which also gives the launch's own policy.
pub(crate) fn assess_entries(
    env: &mut RouteEnv,
    effective_config: &EffectiveProjectConfig,
    input: PolicyInput<'_>,
    list: &ModelList,
) -> Result<Assessed, MarsError> {
    let mut routes = Routes::new(env, effective_config, &input, list);
    let walked = walk::walk(list, None, None, true, |candidate| {
        routes.evaluate(candidate)
    })?;
    let report = routes.report(&walked);
    let first_warnings = first_warnings(&walked);
    let first_was_cross_family_lab =
        walked.first_evaluated_rank() == Some(walk::Rank::CrossFamilyLab);
    let first_reason = first_unroutable_reason(&walked);
    let reasons = exhaustion_reasons(&walked);
    let chosen = walked.chosen_index();
    let mut launch = None;
    let mut entries = Vec::new();
    // The candidate's index in the route report, which holds only what the launch evaluated.
    let mut position = 0;
    for (index, assessment) in walked.assessments.into_iter().enumerate() {
        let launch_evaluated = matches!(assessment.outcome, walk::Outcome::Evaluated(_));
        let evaluation = assessment
            .outcome
            .into_evaluation()
            .expect("assessing every entry evaluates each");
        let route = match evaluation {
            Evaluation::Unroutable { reason, .. } => Err(reason),
            Evaluation::Routable { value: attempt, .. } => {
                let note = attempt.note.clone();
                let policy = if chosen == Some(index) {
                    routes.chosen(
                        attempt,
                        report.clone(),
                        position,
                        first_warnings.clone(),
                        first_was_cross_family_lab,
                        None,
                        first_reason.as_ref(),
                    )
                } else {
                    routes.finish(attempt, routes.empty_report(), Vec::new(), BTreeMap::new())
                };
                let route = EntryRoute {
                    harness: policy.routing.harness.clone(),
                    effort: policy.execution_policy.effort.clone(),
                    note,
                    append_instructions: policy.append_instructions.clone(),
                    replaced_append_instructions: policy.replaced_append_instructions.clone(),
                };
                if chosen == Some(index) {
                    launch = Some(policy);
                }
                Ok(route)
            }
        };
        if let walk::Candidate::Entry(entry) = assessment.candidate {
            entries.push((entry.clone(), route));
        }
        position += usize::from(launch_evaluated);
    }
    Ok(Assessed {
        launch: launch.ok_or_else(|| routes.exhausted(report, &reasons, None)),
        entries,
        first_reason,
    })
}

/// Where an entry runs, or why it cannot.
pub(crate) type EntryOutcome = Result<EntryRoute, walk::Reason>;

/// An entry that can run: where, and what to say about it.
pub(crate) struct EntryRoute {
    pub harness: String,
    pub effort: Option<String>,
    pub note: Option<walk::Reason>,
    pub append_instructions: Vec<crate::build::bundle::AppendInstructionPiece>,
    pub replaced_append_instructions: Vec<crate::build::bundle::ReplacedInstructionPiece>,
}

impl Routes<'_> {
    /// The model a launch tries first when it inherited none: what the caller asked for, else
    /// the list's default; empty when the harness picks.
    fn primary_token(&self) -> String {
        self.input
            .model_override
            .or_else(|| self.list.default_entry().map(|entry| entry.token.as_str()))
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    /// The launch that ran out of candidates; `reasons` is why each could not run.
    fn exhausted(
        &self,
        report: routing::report::RouteDecisionReport,
        reasons: &str,
        inherited_model: Option<&str>,
    ) -> MarsError {
        let token = self.primary_token();
        let primary = if let Some(model) = inherited_model {
            format!("inherited model `{model}`")
        } else if token.is_empty() {
            "the harness's default model (the agent sets none)".to_string()
        } else {
            format!("`{token}`")
        };
        MarsError::Selection {
            code: "model_candidates_exhausted",
            message: format!("model fallback candidates exhausted for {primary}{reasons}"),
            report: Box::new(report),
        }
    }

    /// The policy of the candidate the walk chose, at `position` in its route report, with what
    /// the launch says when that is not the first one tried.
    #[allow(clippy::too_many_arguments)]
    fn chosen(
        &self,
        attempt: Attempt<'_>,
        mut report: routing::report::RouteDecisionReport,
        position: usize,
        first_warnings: Vec<String>,
        first_was_cross_family_lab: bool,
        inherited_model: Option<&str>,
        first_reason: Option<&walk::Reason>,
    ) -> ResolvedPolicy {
        let mut warnings = self.env.warnings.to_vec();
        warnings.extend(first_warnings);
        report.select(position);
        let mut provenance = BTreeMap::new();
        let fallback = position != 0;
        if fallback {
            let from = inherited_model.map_or_else(|| self.primary_token(), str::to_string);
            warnings.extend(attempt.model.warnings.iter().cloned());
            let reason = if first_was_cross_family_lab {
                "cross_family_lab"
            } else {
                let to_model = if attempt.model.model_token.is_empty() {
                    "the harness's default model".to_string()
                } else {
                    format!("`{}`", attempt.model.model_token)
                };
                let subject = if let Some(model) = inherited_model {
                    format!("inherited model `{model}`")
                } else if from.is_empty() {
                    "the harness's default model (the agent sets none)".to_string()
                } else {
                    format!("model `{from}`")
                };
                let why = first_reason
                    .map(|reason| format!(": {}", reason.message))
                    .unwrap_or_default();
                warnings.push(format!(
                    "skipped {subject}{why}; fell back to {to_model} on `{}`",
                    attempt.resolution.harness.value
                ));
                match first_reason {
                    Some(reason) if reason.is_disabled() => reason.code,
                    _ => "no_route",
                }
            };
            provenance.insert("model_fallback_from".to_string(), from);
            provenance.insert(
                "model_fallback_to".to_string(),
                attempt.model.model_token.clone(),
            );
            provenance.insert("model_fallback_reason".to_string(), reason.to_string());
        }
        provenance.insert("model_fallback_applied".to_string(), fallback.to_string());
        self.finish(attempt, report, warnings, provenance)
    }

    fn empty_report(&self) -> routing::report::RouteDecisionReport {
        routing::report::RouteDecisionReport::new(
            &self.env.harness_scope,
            &self.config.target_source,
            self.input.excluded_harnesses,
        )
    }

    /// The route report of a finished walk: a row for each entry it evaluated, in order.
    fn report(&self, walked: &Walked<'_, '_>) -> routing::report::RouteDecisionReport {
        let mut report = self.empty_report();
        report.model_attempts = walked
            .evaluations()
            .map(|evaluation| evaluation.row())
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
        let cache = &self.env.cache;

        provenance.insert(
            "model_source".to_string(),
            resolved_model.model_source.label().to_string(),
        );
        let cross_family = effective_cross_family(input.profile, overlay, effective_config);
        if let Some(layer) = cross_family.layer {
            provenance.insert("cross_family_source".to_string(), layer.label().to_string());
        }
        if let Some(file) = cross_family.file {
            provenance.insert("cross_family_file".to_string(), file.display().to_string());
        }

        warnings.extend(harness_resolution.warnings);
        if let Some(harness) = mars_schema::harness::parse(&harness_resolution.harness.value) {
            let slug = harness_resolution
                .route_trace
                .selected_assessment()
                .and_then(|assessment| assessment.chosen_slug.as_deref())
                .and_then(routing::slug::parse);
            warnings.extend(
                DisabledModels::new(&effective_config.disabled_model_sources, &cache.catalog)
                    .unchecked(
                        harness,
                        slug.map(|slug| slug.provider)
                            .or(resolved_model.provider_constraint.as_deref()),
                        resolved_model.model.trim(),
                    ),
            );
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
        let resolving_aliases = execution::resolving_alias_names(
            input.runtime_aliases,
            &resolved_model.model,
            cache,
            selected_alias_token(&resolved_model),
        );
        let profile_file = input.profile_file.map(|p| p.display().to_string());
        let empty_aliases = IndexMap::new();
        let append_instructions = execution::resolve_append_instructions(
            input.dependency_aliases.unwrap_or(&empty_aliases),
            &effective_config.alias_instruction_layers,
            &resolving_aliases,
            input.agent,
            profile_file.as_deref(),
            overlay,
            &matched_policy,
        );
        if !append_instructions.pieces.is_empty() {
            let sources = append_instructions
                .pieces
                .iter()
                .map(|piece| match &piece.name {
                    Some(name) => format!("{}:{name}", piece.source),
                    None => piece.source.clone(),
                })
                .collect::<Vec<_>>()
                .join(",");
            provenance.insert("append_instructions_sources".to_string(), sources);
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
                if execution_resolution
                    .effort
                    .source
                    .precedence(self.input.inherited.rank)
                    <= resolved_model
                        .model_source
                        .precedence(self.input.inherited.rank) =>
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
            selected: harness_resolution.route_trace.selected_assessment(),
            route_report: report,
        });

        warnings.extend(routing_resolution.warnings);
        ResolvedPolicy {
            routing: routing_resolution.routing,
            effort_moved: routing_resolution.effort_moved,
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
            append_instructions: append_instructions.pieces,
            replaced_append_instructions: append_instructions.replaced,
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

/// A profile resolved for one model and harness, its lowered `append_instructions` text, and
/// the warning its effort earned.
pub(crate) struct ModelProfile {
    pub profile: AgentProfile,
    /// Resolved `append_instructions` text to append during native/plugin lowering.
    pub append_instructions: Option<String>,
    /// Names the model, both levels and why, when the requested effort moved.
    pub effort_moved: Option<reasoning::EffortWarning>,
}

/// The profile as it launches on one model: effort, approval, sandbox and network resolved
/// through the launch bundle's precedence functions, with every layer known at sync time
/// (overlay scalars, each setting from the first matching rule that sets it across overlay,
/// profile and settings, the profile's top-level fields, the alias default effort); only the CLI
/// layer is absent. A copy of what `meridian spawn` runs reads the launch's own result instead
/// ([`profile_of_launch`]). `model`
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
#[allow(clippy::too_many_arguments)]
pub(crate) fn profile_for_model(
    profile: &AgentProfile,
    overlay: Option<&ComposedOverlay>,
    list: &ModelList,
    aliases: &IndexMap<String, ModelAlias>,
    dependency_aliases: &IndexMap<String, ModelAlias>,
    alias_instruction_layers: &IndexMap<
        String,
        Vec<(
            Option<std::path::PathBuf>,
            mars_schema::append_instructions::AppendInstructions,
        )>,
    >,
    settings_policies: &[ModelPolicyRule],
    settings_policies_file: Option<&std::path::Path>,
    model: Option<ModelRef<'_>>,
    cache: &models::ModelsCache,
    route: &EffortRoute<'_>,
) -> ModelProfile {
    use mars_schema::agent::{ApprovalMode, SandboxMode};
    let resolving_aliases = model
        .as_ref()
        .map(|model| {
            execution::resolving_alias_names(
                aliases,
                model.canonical_id,
                cache,
                model.alias.map(|_| model.token),
            )
        })
        .unwrap_or_default();
    let matched = model
        .as_ref()
        .map(|model| {
            list.match_policies(
                settings_policies,
                settings_policies_file,
                model.canonical_id,
                model.alias.map(|_| model.token),
            )
        })
        .unwrap_or_default();
    let alias = model.as_ref().and_then(|model| model.alias);
    let mut resolved = profile.clone();
    let mut effort_moved = None;
    resolved.effort = execution::effort_layer(
        None,
        None,
        InheritedRank::BelowProfile,
        None,
        profile,
        alias,
        overlay,
        &matched,
    )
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
    resolved.approval = execution::resolve_approval(
        None,
        None,
        InheritedRank::BelowProfile,
        profile,
        overlay,
        &matched,
    )
    .value
    .as_deref()
    .and_then(ApprovalMode::parse);
    resolved.sandbox = execution::resolve_sandbox(
        None,
        None,
        InheritedRank::BelowProfile,
        profile,
        overlay,
        &matched,
    )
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
    let resolved_ai = execution::resolve_append_instructions(
        dependency_aliases,
        alias_instruction_layers,
        &resolving_aliases,
        profile.name.as_deref(),
        None,
        overlay,
        &matched,
    );
    ModelProfile {
        profile: resolved,
        append_instructions: execution::join_instruction_pieces(&resolved_ai.pieces),
        effort_moved,
    }
}

/// The profile as the launch resolved it, for the copy of a launch: `meridian spawn` runs
/// what the profile says here.
pub(crate) fn profile_of_launch(profile: &AgentProfile, launch: &ResolvedPolicy) -> ModelProfile {
    use mars_schema::agent::{ApprovalMode, SandboxMode};
    let execution = &launch.execution_policy;
    let mut resolved = profile.clone();
    resolved.effort = execution.effort.as_deref().and_then(EffortRequest::parse);
    resolved.approval = execution.approval.as_deref().and_then(ApprovalMode::parse);
    resolved.sandbox = execution.sandbox.as_deref().and_then(SandboxMode::parse);
    resolved.network = execution.network.mode.clone();
    resolved.network_allow = PermissionSet::Add(execution.network.allow.clone());
    resolved.network_deny = PermissionSet::Add(execution.network.deny.clone());
    ModelProfile {
        profile: resolved,
        append_instructions: execution::join_instruction_pieces(&launch.append_instructions),
        effort_moved: launch.effort_moved.clone(),
    }
}

pub(crate) use execution::{
    collect_alias_instructions, fold_alias_instructions, join_instruction_pieces,
    resolving_alias_names,
};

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
