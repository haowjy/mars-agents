//! What an agent runs on, for `mars agents list` and `mars agents show`.
//!
//! Both views call the launch's own evaluation (`resolve_policy`) and read its answer: the
//! list with cached data and no harness probe, `show` with the probes a launch runs. Neither builds a list or
//! picks a route of its own.

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::Serialize;

use super::policy::walk::Reason;
use super::policy::{
    ModelList, PolicyInput, PolicyLayer, ResolvedPolicy, RouteEnv, assess_entries,
    model_id_of_token, resolve_policy_in,
};
use crate::build::bundle::ExecutionPolicy;
use crate::cli::MarsContext;
use crate::config::EffectiveProjectConfig;
use crate::error::MarsError;
use crate::models::{self, ModelAlias, ModelsRefreshControl};
use crate::routing::report::RouteDecisionReport;
use mars_schema::HarnessId;
use mars_schema::agent::AgentProfile;

/// The model an agent runs unless told otherwise, as the launch would route it.
#[derive(Debug, Serialize)]
pub(crate) struct Selected {
    /// The alias or model ID as written in the list. `null` when the agent has no default.
    pub model: Option<String>,
    /// What `model` names: `null` for an alias the cached catalog cannot resolve.
    pub model_id: Option<String>,
    /// Where it runs. `null` when no harness can run it.
    pub harness: Option<String>,
    pub effort: Option<String>,
    /// The alias's `note` and `prompting`, for the briefing a caller gives a subagent on it.
    pub note: Option<String>,
    pub prompting: Option<String>,
    /// The file that wrote the entry `model` names.
    pub decided_by: Option<DecidedBy>,
    /// The list's default, when it could not run and `model` is the backup that replaces it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fell_back_from: Option<String>,
    /// Why no route was found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The launch bundle's `routing.route_trace`: every harness tried, and why each lost.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_trace: Option<RouteDecisionReport>,
    /// What the launch bundle's `execution_policy` says: the profile with the config's
    /// `[agents.NAME]` applied. `None` when no route was found.
    #[serde(skip)]
    pub execution: Option<ExecutionPolicy>,
    /// A harness `harness_order` leaves out would have run it, and this one runs it instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness_moved: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DecidedBy {
    /// `overlay` (a `[agents.NAME]` table in a config file), `profile` (the agent's file) or
    /// `settings` (`default_model`, for an agent whose list has none).
    pub layer: &'static str,
    /// The file that wrote the entry: for `settings`, the one that sets `default_model`.
    pub path: Option<PathBuf>,
}

/// One entry of an agent's list, assessed by the walk a launch makes.
#[derive(Debug, Serialize)]
pub(crate) struct Row {
    /// The alias or model ID as written.
    pub model: String,
    pub model_id: Option<String>,
    /// `default`, `backup` or `on-request`.
    pub role: &'static str,
    /// The entry's `when`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// The alias's `description`.
    pub description: Option<String>,
    /// The alias's `note`.
    pub note: Option<String>,
    /// The alias's `prompting`.
    pub prompting: Option<String>,
    /// The harness this row would run on. `null` when it can't run.
    pub harness: Option<String>,
    pub effort: Option<String>,
    /// `false` when no route exists for the row. A row with a `reason` that still runs, on
    /// another harness, is `true`. `reason.code` is one of `harness_excluded`, `not_a_target`,
    /// `not_launched`, `not_installed`, `no_model`, `no_route` (it can't run), or
    /// `other_harness`, `unverified` (it runs); `passed_over` (a list leaves it out: `runs` is
    /// `false` while another entry runs).
    pub runs: bool,
    pub reason: Option<Reason>,
}

pub(crate) struct AgentViews<'a> {
    config: &'a EffectiveProjectConfig,
    aliases: IndexMap<String, ModelAlias>,
    env: RouteEnv,
    excluded: &'a [HarnessId],
}

impl<'a> AgentViews<'a> {
    pub(crate) fn new(
        ctx: &'a MarsContext,
        config: &'a EffectiveProjectConfig,
        excluded: &'a [HarnessId],
        refresh: ModelsRefreshControl,
        probe_auth: bool,
    ) -> Result<Self, MarsError> {
        let lock = crate::lock::load_for_runtime_aliases(&ctx.layout)?;
        let aliases =
            models::merged_runtime_aliases(&lock.dependency_model_aliases, Some(&config.models));
        Ok(Self {
            config,
            aliases,
            env: {
                let env = RouteEnv::load(config, &ctx.layout, refresh);
                if probe_auth {
                    env
                } else {
                    env.without_auth_probe()
                }
            },
            excluded,
        })
    }

    fn evaluate(
        &mut self,
        name: &str,
        profile: &AgentProfile,
    ) -> Result<ResolvedPolicy, MarsError> {
        let input = PolicyInput::for_agent(name, profile, &self.aliases, self.excluded);
        resolve_policy_in(&mut self.env, self.config, input)
    }

    /// What a launch with no `-m` runs on, under `refresh`. `source_path` is the agent's file.
    /// An agent with no default has no `model`, and still the harness its own default runs on.
    pub(crate) fn selected(
        &mut self,
        name: &str,
        profile: &AgentProfile,
        list: &ModelList,
        source_path: &Path,
        with_route: bool,
    ) -> Result<Selected, MarsError> {
        match self.evaluate(name, profile) {
            Ok(policy) => {
                let routing = policy.routing;
                let alias = self.aliases.get(&routing.model_token);
                Ok(Selected {
                    model_id: self.model_id(&routing.model_token).or_else(|| {
                        // Only every provider's catalog resolved the alias.
                        policy
                            .provenance
                            .contains_key("model_every_provider")
                            .then(|| routing.model.clone())
                    }),
                    note: alias.and_then(|alias| alias.note().map(str::to_owned)),
                    prompting: alias.and_then(|alias| alias.prompting().map(str::to_owned)),
                    harness: Some(routing.harness),
                    effort: policy.execution_policy.effort.clone(),
                    decided_by: self.decided_by(name, &routing.model_token, list, source_path),
                    fell_back_from: policy.provenance.get("model_fallback_from").cloned(),
                    error: None,
                    route_trace: with_route.then_some(routing.route_trace),
                    execution: Some(policy.execution_policy),
                    harness_moved: policy.provenance.get("harness_moved").cloned(),
                    model: (!routing.model_token.is_empty()).then_some(routing.model_token),
                })
            }
            Err(MarsError::Selection {
                message, report, ..
            }) => {
                let token = report
                    .model_attempts
                    .first()
                    .map(|attempt| attempt.model_token.clone())
                    .filter(|token| !token.is_empty());
                Ok(Selected {
                    model_id: token.as_deref().and_then(|token| self.model_id(token)),
                    note: None,
                    prompting: None,
                    decided_by: token
                        .as_deref()
                        .and_then(|token| self.decided_by(name, token, list, source_path)),
                    model: token,
                    harness: None,
                    effort: None,
                    fell_back_from: None,
                    error: Some(message),
                    execution: None,
                    harness_moved: None,
                    route_trace: with_route.then_some(*report),
                })
            }
            Err(error) => Err(error),
        }
    }

    fn model_id(&self, token: &str) -> Option<String> {
        if token.is_empty() {
            return None;
        }
        model_id_of_token(token, &self.aliases, self.env.cache())
    }

    /// The file that wrote the list entry `token`, the model the view names.
    fn decided_by(
        &self,
        name: &str,
        token: &str,
        list: &ModelList,
        source_path: &Path,
    ) -> Option<DecidedBy> {
        let entry = list.entries().iter().find(|entry| entry.token == token)?;
        Some(match entry.layer {
            PolicyLayer::Overlay => DecidedBy {
                layer: "overlay",
                path: self
                    .config
                    .agent_model_files
                    .get(name)
                    .and_then(|files| files.get(token))
                    .cloned(),
            },
            PolicyLayer::Profile => DecidedBy {
                layer: "profile",
                path: Some(source_path.to_path_buf()),
            },
            PolicyLayer::Settings => DecidedBy {
                layer: "settings",
                path: self.config.default_model_file.clone(),
            },
        })
    }

    /// Every entry of `list`, as the walk a launch makes assesses it.
    pub(crate) fn rows(
        &mut self,
        name: &str,
        profile: &AgentProfile,
        list: &ModelList,
    ) -> Result<Vec<Row>, MarsError> {
        let routes = assess_entries(
            &mut self.env,
            self.config,
            PolicyInput::for_agent(name, profile, &self.aliases, self.excluded),
        )?;
        Ok(list
            .entries()
            .iter()
            .zip(routes)
            .map(|(entry, route)| {
                let alias = self.aliases.get(&entry.token);
                let (runs, harness, effort, reason, model_id) = match route {
                    Ok(route) => (
                        true,
                        Some(route.harness),
                        route.effort,
                        route.note,
                        route.model_id,
                    ),
                    Err(reason) => (false, None, None, Some(reason), None),
                };
                Row {
                    model: entry.token.clone(),
                    model_id: model_id.or_else(|| self.model_id(&entry.token)),
                    role: entry.role.label(),
                    when: entry.when.clone(),
                    description: alias.and_then(|alias| alias.description.clone()),
                    note: alias.and_then(|alias| alias.note().map(str::to_owned)),
                    prompting: alias.and_then(|alias| alias.prompting().map(str::to_owned)),
                    harness,
                    effort,
                    runs,
                    reason,
                }
            })
            .collect())
    }
}

/// One line per list a project's file replaced whole: the user's pause no longer applies.
pub(crate) fn list_notices(config: &EffectiveProjectConfig) -> Vec<String> {
    [
        ("harness_order", &config.list_sources.harness_order),
        ("catalog_providers", &config.list_sources.catalog_providers),
    ]
    .into_iter()
    .filter_map(|(key, source)| {
        let source = source.as_ref()?;
        let replaces = source.replaces.as_ref()?;
        Some(format!(
            "{key} in {} replaces the list in {}: launches are limited by the project's list, not the user's",
            source.file.display(),
            replaces.display()
        ))
    })
    .collect()
}
