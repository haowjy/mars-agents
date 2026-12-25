//! What an agent runs on, for `mars agents list` and `mars agents show`.
//!
//! Both views walk the agent's list once with every entry assessed, and read the launch's policy
//! and the rows from that one walk: `list` with cached data and no harness probe, `show` with the
//! probes a launch runs. Neither builds a list or picks a route of its own.

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::Serialize;

use super::policy::walk::Reason;
use super::policy::{
    EntryOutcome, ListEntry, ModelList, PolicyInput, PolicyLayer, ResolvedPolicy, RouteEnv,
    assess_entries, model_id_of_token,
};
use crate::build::bundle::ExecutionPolicy;
use crate::cli::MarsContext;
use crate::config::EffectiveProjectConfig;
use crate::error::MarsError;
use crate::models::{self, ModelAlias, ModelsRefreshControl};
use crate::routing::report::RouteDecisionReport;
use mars_schema::HarnessId;
use mars_schema::agent::AgentProfile;
use mars_schema::append_instructions::{AppendInstructionPiece, ReplacedInstructionPiece};

/// The model an agent runs unless told otherwise, as the launch would route it.
#[derive(Debug, Default, Serialize)]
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
    /// The list's default, when `model` is a backup that replaces it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fell_back_from: Option<String>,
    /// Why the list's default was replaced: `no_route`, `model_disabled` or `cross_family_lab`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fell_back_reason: Option<String>,
    /// For `model_disabled`, the entry and file that disabled the default: `models` has no row
    /// to say it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fell_back_message: Option<String>,
    /// Why no route was found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The launch bundle's `routing.route_trace`: every harness tried, and why each lost.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_trace: Option<RouteDecisionReport>,
    /// Ordered `append_instructions` pieces that apply to the selected model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub append_instructions: Vec<AppendInstructionPiece>,
    /// `append_instructions` pieces replaced by a higher layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaced_append_instructions: Vec<ReplacedInstructionPiece>,
    /// What the launch bundle's `execution_policy` says: the profile with the config's
    /// `[agents.NAME]` applied. `None` when no route was found.
    #[serde(skip)]
    pub execution: Option<ExecutionPolicy>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DecidedBy {
    /// `overlay` (a `[agents.NAME]` table in a config file), `profile` (the agent's file) or
    /// `settings` (a `[settings]` key: `default_model`, for an agent whose list has none).
    pub layer: &'static str,
    /// The file that wrote the value: for `settings`, the one that sets the key.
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
    /// another harness, is `true`. `reason.code` is one of `excluded_by_caller`, `disabled_target`,
    /// `no_model`, `no_route`, `model_disabled` (it can't run), or
    /// `other_harness`, `unverified` (it runs).
    pub runs: bool,
    pub reason: Option<Reason>,
    /// Ordered `append_instructions` pieces that apply when this row's model runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub append_instructions: Vec<AppendInstructionPiece>,
    /// `append_instructions` pieces replaced by a higher layer for this row's model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaced_append_instructions: Vec<ReplacedInstructionPiece>,
}

/// What an agent runs on, and its list.
pub(crate) struct AgentModels {
    pub selected: Selected,
    pub models: Vec<Row>,
    /// The entries `[settings] disabled-models` keeps from running, apart from `models` so that
    /// nobody picks one from there.
    pub disabled: Vec<Row>,
}

pub(crate) struct AgentViews<'a> {
    config: &'a EffectiveProjectConfig,
    aliases: IndexMap<String, ModelAlias>,
    dependency_aliases: IndexMap<String, ModelAlias>,
    env: RouteEnv,
    excluded: &'a [HarnessId],
}

impl<'a> AgentViews<'a> {
    pub(crate) fn new(
        ctx: &'a MarsContext,
        config: &'a EffectiveProjectConfig,
        excluded: &'a [HarnessId],
        spawner_model: Option<&str>,
        refresh: ModelsRefreshControl,
        probe_auth: bool,
    ) -> Result<Self, MarsError> {
        let lock = crate::lock::load_for_runtime_aliases(&ctx.layout)?;
        let aliases =
            models::merged_runtime_aliases(&lock.dependency_model_aliases, Some(&config.models));
        let env = RouteEnv::load(
            config,
            &ctx.layout,
            refresh,
            probe_auth,
            &lock.dependency_model_aliases,
        )
        .with_spawner_model(spawner_model.map(str::to_owned));
        Ok(Self {
            config,
            aliases,
            dependency_aliases: lock.dependency_model_aliases,
            env,
            excluded,
        })
    }

    /// The agent's list, as a launch builds it: what [`Self::assess`] reads.
    pub(crate) fn list(&self, name: &str, profile: &AgentProfile) -> ModelList {
        ModelList::for_agent(self.config, Some(name), profile)
    }

    /// What a launch with no `-m` runs on and every entry of the list, from one walk over the
    /// list. `source_path` is the agent's file. An agent with no default has no `model`, and
    /// still the harness its own default runs on. `detailed` keeps the launch's route report and
    /// resolved `append_instructions` pieces (used by `agents show`, omitted from bulk `list`).
    pub(crate) fn assess(
        &mut self,
        name: &str,
        profile: &AgentProfile,
        list: &ModelList,
        source_path: &Path,
        detailed: bool,
    ) -> Result<AgentModels, MarsError> {
        let mut input = PolicyInput::for_agent(
            name,
            profile,
            &self.aliases,
            &self.dependency_aliases,
            self.excluded,
        );
        let profile_file = source_path.display().to_string();
        input.profile_file = Some(&profile_file);
        let assessed = assess_entries(&mut self.env, self.config, input, list)?;
        let mut selected = self.selected_of(assessed.launch, list, source_path, detailed)?;
        if selected.fell_back_from.is_some() {
            selected.fell_back_message = assessed
                .first_reason
                .filter(Reason::is_disabled)
                .map(|reason| reason.message);
        }
        let (disabled, models) = assessed
            .entries
            .into_iter()
            .map(|(entry, route)| self.row(entry, route, detailed))
            .partition(|row| row.reason.as_ref().is_some_and(Reason::is_disabled));
        Ok(AgentModels {
            selected,
            models,
            disabled,
        })
    }

    fn selected_of(
        &self,
        launch: Result<ResolvedPolicy, MarsError>,
        list: &ModelList,
        source_path: &Path,
        detailed: bool,
    ) -> Result<Selected, MarsError> {
        match launch {
            Ok(policy) => {
                let routing = policy.routing;
                let alias = self.aliases.get(&routing.model_token);
                Ok(Selected {
                    model_id: self.model_id(&routing.model_token),
                    note: alias.and_then(|alias| alias.note().map(str::to_owned)),
                    prompting: alias.and_then(|alias| alias.prompting().map(str::to_owned)),
                    harness: Some(routing.harness),
                    effort: policy.execution_policy.effort.clone(),
                    decided_by: self.decided_by(&routing.model_token, list, source_path),
                    fell_back_from: policy.provenance.get("model_fallback_from").cloned(),
                    fell_back_reason: policy.provenance.get("model_fallback_reason").cloned(),
                    fell_back_message: None,
                    error: None,
                    route_trace: detailed.then_some(routing.route_trace),
                    append_instructions: if detailed {
                        policy.append_instructions
                    } else {
                        Vec::new()
                    },
                    replaced_append_instructions: if detailed {
                        policy.replaced_append_instructions
                    } else {
                        Vec::new()
                    },
                    execution: Some(policy.execution_policy),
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
                    decided_by: token
                        .as_deref()
                        .and_then(|token| self.decided_by(token, list, source_path)),
                    model: token,
                    error: Some(message),
                    route_trace: detailed.then_some(*report),
                    ..Selected::default()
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
    fn decided_by(&self, token: &str, list: &ModelList, source_path: &Path) -> Option<DecidedBy> {
        let entry = list.entries().iter().find(|entry| entry.token == token)?;
        let path = match entry.layer {
            PolicyLayer::Overlay => entry.file.clone(),
            PolicyLayer::Profile => Some(source_path.to_path_buf()),
            PolicyLayer::Settings => self.config.default_model_file.clone(),
        };
        Some(DecidedBy {
            layer: entry.layer.label(),
            path,
        })
    }

    fn row(&self, entry: ListEntry, route: EntryOutcome, detailed: bool) -> Row {
        let alias = self.aliases.get(&entry.token);
        let (runs, harness, effort, reason, append_instructions, replaced_append_instructions) =
            match route {
                Ok(route) => (
                    true,
                    Some(route.harness),
                    route.effort,
                    route.note,
                    if detailed {
                        route.append_instructions
                    } else {
                        Vec::new()
                    },
                    if detailed {
                        route.replaced_append_instructions
                    } else {
                        Vec::new()
                    },
                ),
                Err(reason) => (false, None, None, Some(reason), Vec::new(), Vec::new()),
            };
        Row {
            model_id: self.model_id(&entry.token),
            role: entry.role.label(),
            when: entry.when,
            model: entry.token,
            description: alias.and_then(|alias| alias.description.clone()),
            note: alias.and_then(|alias| alias.note().map(str::to_owned)),
            prompting: alias.and_then(|alias| alias.prompting().map(str::to_owned)),
            harness,
            effort,
            runs,
            reason,
            append_instructions,
            replaced_append_instructions,
        }
    }
}
