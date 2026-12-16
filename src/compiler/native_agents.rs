//! Native harness agent surfaces: scan, reconcile, compile, and link materialization.

use crate::layout::Layout;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;

use super::agents::opencode_permission;
use super::effective_tools::effective_tools;
use super::lossiness::{Lossiness, LossyField, ProjectLoss};
use super::{AgentSurfaceMode, AgentSurfacePolicy};
use crate::build::policy::walk::{Evaluation, walk};
use crate::build::policy::{ModelList, PolicyInput, ResolvedPolicy, RouteEnv, RoutedModel};
use crate::compiler::agents::lower::NativeModel;
use crate::config::EffectiveProjectConfig;
use crate::config::routing_settings::ResolvedRoutingSettings;
use crate::diagnostic::{Diagnostic, DiagnosticCollector};
use crate::error::MarsError;
use crate::harness::host::{CapabilityCollectionOptions, CapabilitySession};
use crate::lock::RecordRef;
use crate::models::{ModelAlias, ModelsCache};
use crate::routing::MatchEvidence;
use crate::routing::acceptance::MatchPolicy;
use crate::target_sync::removal::Removal;
use mars_schema::HarnessId;

/// What native agent reconcile did to the outputs of agents no longer wanted, as
/// `(target_root, dest_path)`. Both lose their lock record.
#[derive(Debug, Default)]
pub(crate) struct NativeRemovals {
    pub deleted: Vec<(String, String)>,
    /// Changed by the user after Mars wrote them, so left in place.
    pub kept: Vec<(String, String)>,
}

impl NativeRemovals {
    pub(crate) fn dropped_records(&self) -> impl Iterator<Item = &(String, String)> {
        self.deleted.iter().chain(&self.kept)
    }
}

pub use crate::lock::CompiledNativeOutput;

/// Inputs for native harness agent reconcile (removals outside target sync).
pub(crate) struct NativeAgentReconcileCtx<'a> {
    pub layout: &'a Layout,
    pub old_lock: &'a crate::lock::LockFile,
    pub dry_run: bool,
}

pub(crate) struct NativeAgentSurfaceCompileOptions {
    pub force: bool,
    pub dry_run: bool,
    /// `sync --diff`: a dry run that reports what a real sync would change, such as a diverged
    /// native agent it would repair. Every other dry run stays quiet about it.
    pub preview_warnings: bool,
}

/// Shared inputs for native agent compilation.
pub(crate) struct NativeAgentCompileCtx<'a> {
    pub layout: &'a Layout,
    pub old_lock: &'a crate::lock::LockFile,
    pub configured_emit_harnesses: &'a [mars_schema::HarnessId],
    /// The canonical paths of the agents this sync installed or changed in `.mars`: a native
    /// file the user edited is replaced only when its package changed it.
    pub changed_canonical: &'a HashSet<String>,
    /// Where an edited file is saved before it is replaced.
    pub saves: &'a crate::conflict_saves::ConflictSaves,
    pub options: NativeAgentSurfaceCompileOptions,
}

struct NativeAgentEmit<'a> {
    harness: &'a mars_schema::HarnessId,
    profile: &'a mars_schema::agent::AgentProfile,
    body: &'a str,
    agent_name: &'a str,
    canonical_dest_path: &'a str,
    model: &'a crate::compiler::agents::lower::NativeModel,
    /// The warning for an effort that moved to a level the model takes.
    effort_moved: Option<&'a crate::models::reasoning::EffortWarning>,
}

struct NativeAgentEmitCtx<'a> {
    layout: &'a Layout,
    old_lock: &'a crate::lock::LockFile,
    changed_canonical: &'a HashSet<String>,
    saves: &'a crate::conflict_saves::ConflictSaves,
    options: &'a NativeAgentSurfaceCompileOptions,
}

pub(crate) struct MarsCanonicalAgent {
    pub agent_name: String,
    pub canonical_dest_path: String,
    pub profile: mars_schema::agent::AgentProfile,
    /// The consumer's `[agents.<name>]` overlay, already merged into `profile` except for
    /// the scalar layers that outrank model policies.
    pub overlay: Option<crate::config::ComposedOverlay>,
    pub body: String,
}

pub(crate) struct MarsAgentScan {
    agents: Vec<MarsCanonicalAgent>,
    failed_canonical_paths: HashSet<String>,
}

impl MarsAgentScan {
    pub(crate) fn has_agents(&self) -> bool {
        !self.agents.is_empty()
    }

    pub(crate) fn agents(&self) -> &[MarsCanonicalAgent] {
        &self.agents
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NativeModelDecision {
    /// `token` is the profile's model token (alias or model id) that routed to `model_id`.
    Set {
        model_id: String,
        token: String,
    },
    /// No candidate routes, and the first one Mars knows nothing about is `token`: written as
    /// the author spelled it, for the harness to judge.
    Unchecked {
        token: String,
    },
    Clear,
}

/// What routing one model token to one harness found. The last two both mean "no model id for
/// this file", but only `Unknown` is the author's word that may still be valid.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Routed(String),
    /// Mars knows the model but this harness cannot run it.
    Unsupported,
    /// No alias and no catalog model has this name, so Mars cannot say whether it is valid.
    Unknown,
}

/// Command-scoped native model router. Native surfaces must emit one concrete
/// harness model per file, but the accept/reject decision is delegated to the
/// same routing evaluator used by `mars models resolve`.
pub(crate) struct NativeModelRoutingRuntime<'a> {
    aliases: &'a IndexMap<String, ModelAlias>,
    /// The catalog and capability session, with every harness counted as installed.
    env: RouteEnv,
    routing_settings: ResolvedRoutingSettings,
    /// The project's settings and each agent's config-file model lines.
    config: EffectiveProjectConfig,
    installed_for_native_targets: HashSet<String>,
    memo: HashMap<(String, String), Route>,
    /// Agents whose launch route failed to resolve, with the error: they get no native copy.
    route_errors: Vec<(String, String)>,
}

impl<'a> NativeModelRoutingRuntime<'a> {
    pub(crate) fn collect(
        aliases: &'a IndexMap<String, ModelAlias>,
        cache: &ModelsCache,
        config: EffectiveProjectConfig,
    ) -> Self {
        let session = CapabilitySession::collect(&CapabilityCollectionOptions {
            offline: crate::models::is_mars_offline(),
            probe_refresh: crate::models::probes::ProbeRefreshMode::Background,
            ..Default::default()
        });
        Self::with_session(aliases, cache, config, session)
    }

    /// The agent's model list, with the project's `default_model` as the default when no profile
    /// or layer sets one, as in the bundle.
    pub(crate) fn model_list(
        &self,
        name: &str,
        profile: &mars_schema::agent::AgentProfile,
    ) -> ModelList {
        ModelList::for_agent(&self.config, Some(name), profile)
    }

    fn with_session(
        aliases: &'a IndexMap<String, ModelAlias>,
        cache: &ModelsCache,
        config: EffectiveProjectConfig,
        session: CapabilitySession,
    ) -> Self {
        let env = RouteEnv::for_sync(&config.settings, cache.clone(), session);
        // A copy carries the Agent's own network rules: the project's `[settings]` network is
        // not the Agent's, and sync reports it once per target instead of once per Agent.
        let mut config = config;
        config.settings.default_network = None;
        config.settings.network_allow = Default::default();
        config.settings.network_deny = Default::default();
        Self {
            aliases,
            installed_for_native_targets: env.installed_harnesses(),
            env,
            routing_settings: ResolvedRoutingSettings::from_settings(&config.settings),
            config,
            memo: HashMap::new(),
            route_errors: Vec::new(),
        }
    }

    /// Warns for each agent whose route failed to resolve: it has no native copy.
    pub(crate) fn report_route_errors(&mut self, diag: &mut DiagnosticCollector) {
        for (agent, error) in self.route_errors.drain(..) {
            diag.warn(
                "native-route-failed",
                format!(
                    "agent `{agent}` gets no native copy: its launch route did not resolve: {error}"
                ),
            );
        }
    }

    /// The model a file written for `target_harness` names when the project asks for a file for
    /// every configured harness, whatever Meridian runs: the first entry of the list that
    /// harness can run, or none.
    pub(crate) fn emit_all_decision(
        &mut self,
        list: &ModelList,
        target_harness: &mars_schema::HarnessId,
    ) -> NativeModelDecision {
        let mut known_unsupported = false;
        let walked = walk(list, None, None, false, |candidate| {
            let Some(token) = candidate.token() else {
                return Ok::<Evaluation<_>, std::convert::Infallible>(Evaluation::eligible(None));
            };
            Ok(match self.route_candidate(token, target_harness) {
                routed @ Route::Routed(_) => Evaluation::eligible(Some(routed)),
                // Kept in reserve: a later candidate Mars can route outranks it.
                Route::Unknown => Evaluation::unverified(Some(Route::Unknown)),
                Route::Unsupported => {
                    known_unsupported = true;
                    Evaluation::unroutable(format!("`{token}` cannot run on {target_harness}"))
                }
            })
        })
        .unwrap_or_else(|never| match never {});
        let Some(selected) = walked.into_selected() else {
            return NativeModelDecision::Clear;
        };
        let (Some(token), Some(route)) = (selected.candidate.token(), selected.value) else {
            return NativeModelDecision::Clear;
        };
        let token = token.to_string();
        match route {
            Route::Routed(model_id) => NativeModelDecision::Set { model_id, token },
            // A known model the harness cannot run says the author meant something this
            // harness cannot run, so the unknown token would only make the agent fail. OpenCode
            // skips a whole agent file whose model is not `provider/model`.
            _ if !known_unsupported
                && (*target_harness != mars_schema::HarnessId::OpenCode
                    || crate::models::split_provider_constrained_model_token(&token)
                        .1
                        .is_some()) =>
            {
                NativeModelDecision::Unchecked { token }
            }
            _ => NativeModelDecision::Clear,
        }
    }

    /// What `meridian spawn` runs for the agent: the launch's own policy over the project's
    /// settings, with every harness installed. `None` when nothing routes; a launch that would
    /// fail is reported once and gets no copy.
    pub(crate) fn launch_policy(
        &mut self,
        agent: AgentRef<'_>,
        list: &ModelList,
    ) -> Option<ResolvedPolicy> {
        match crate::build::policy::resolve_policy_in(
            &mut self.env,
            &self.config,
            PolicyInput::for_agent(agent.name, agent.profile, self.aliases, &[]),
            list,
        ) {
            Ok(policy) => Some(policy),
            Err(MarsError::Selection {
                code: "model_candidates_exhausted",
                ..
            }) => None,
            Err(err) => {
                // A selection error's `Display` ends in the empty route report.
                let reason = match err {
                    MarsError::Selection { message, .. } => message,
                    other => other.to_string(),
                };
                self.route_errors.push((agent.name.to_string(), reason));
                None
            }
        }
    }

    /// The profile as it launches on the model `token` routes to for `harness`, or with no model
    /// at all (`None`); see [`crate::build::policy::profile_for_model`].
    pub(crate) fn profile_for_token(
        &mut self,
        agent: AgentRef<'_>,
        list: &ModelList,
        token: Option<&str>,
        harness: mars_schema::HarnessId,
    ) -> crate::build::policy::ModelProfile {
        let resolved =
            token.and_then(|token| RoutedModel::resolve(token, self.aliases, self.env.cache()));
        crate::build::policy::profile_for_model(
            agent.profile,
            agent.overlay,
            list,
            self.config.settings.model_policies(),
            resolved
                .as_ref()
                .map(|resolved| crate::build::policy::ModelRef {
                    token: &resolved.token,
                    canonical_id: &resolved.model_id,
                    alias: self.aliases.get(&resolved.token),
                }),
            &crate::build::policy::EffortRoute {
                harness,
                catalog: &self.env.cache().catalog,
            },
        )
    }

    fn route_candidate(&mut self, token: &str, target_harness: &mars_schema::HarnessId) -> Route {
        let key = (token.to_string(), target_harness.as_str().to_string());
        if let Some(cached) = self.memo.get(&key) {
            return cached.clone();
        }

        let accepted = RoutedModel::resolve(token, self.aliases, self.env.cache())
            .and_then(|resolved| self.accepted_model_id(&resolved, target_harness));
        let route = match accepted {
            Some(model_id) => Route::Routed(model_id),
            None if crate::models::names_no_model(token, self.aliases, self.env.cache()) => {
                Route::Unknown
            }
            None => Route::Unsupported,
        };
        self.memo.insert(key, route.clone());
        route
    }

    fn accepted_model_id(
        &mut self,
        resolved: &RoutedModel,
        target_harness: &mars_schema::HarnessId,
    ) -> Option<String> {
        let scope =
            crate::config::targets::HarnessScope::Only([*target_harness].into_iter().collect());
        let trace = self.evaluate_route(resolved, scope);
        if trace.selected_harness() != target_harness.as_str() {
            return None;
        }
        crate::routing::acceptance::accept_route(
            &trace,
            &self.installed_for_native_targets,
            native_acceptance_policy(*target_harness),
        )
        .ok()?;

        native_model_id(target_harness, resolved, &trace)
    }

    fn evaluate_route(
        &mut self,
        resolved: &RoutedModel,
        harness_scope: crate::config::targets::HarnessScope,
    ) -> crate::routing::RoutingTrace {
        // An explicit `provider/model` token is an exact route, unlike a broad provider
        // constraint supplied by an alias.
        let explicit_provider =
            crate::models::split_provider_constrained_model_token(&resolved.token)
                .1
                .is_some();
        let provider_order = self.routing_settings.provider_order_names();
        let harness_order = self.routing_settings.harness_order_names();
        let default_harness = self.routing_settings.default_harness_name();
        let (session, slugs) = self.env.session_and_slugs();
        let input = crate::routing::RoutingInput {
            preferred_harness: None,
            model_id: &resolved.model_id,
            provider_for_order: if explicit_provider {
                None
            } else {
                resolved.provider_for_order.as_deref()
            },
            provider_constraint: resolved.provider_constraint.as_deref(),
            settings_provider_order: provider_order.as_deref(),
            settings_harness_order: harness_order.as_deref(),
            config_default_harness: default_harness.as_deref(),
            installed_harnesses: &self.installed_for_native_targets,
            excluded_harnesses: &[],
            harness_scope,
            catalog_model_slugs: Some(slugs),
        };
        crate::routing::evaluate_candidates(&input, session, |_| {
            crate::harness::host::AuthState::Assumed
        })
    }
}

/// Lock-recorded native agent paths to keep until native-agent reconciliation runs.
pub fn native_agent_orphan_preserve_paths(
    old_lock: &crate::lock::LockFile,
    targets: &[String],
) -> std::collections::HashMap<String, std::collections::HashSet<String>> {
    use std::collections::{HashMap, HashSet};

    let mut preserved: HashMap<String, HashSet<String>> = HashMap::new();
    for target in targets {
        if crate::harness::registry::harness_for_target(target).is_none() {
            continue;
        }
        for dest_path in old_lock.output_dest_paths_for_target(target) {
            if is_native_agent_dest_path(&dest_path) {
                preserved
                    .entry(target.clone())
                    .or_default()
                    .insert(dest_path.to_string());
            }
        }
    }
    preserved
}

fn is_native_agent_dest_path(dest_rel: &str) -> bool {
    let Some(name) = dest_rel.strip_prefix("agents/") else {
        return false;
    };
    name.ends_with(".md") || name.ends_with(".toml")
}

pub(crate) fn scan_mars_agents(mars_dir: &Path, diag: &mut DiagnosticCollector) -> MarsAgentScan {
    let agents_dir = mars_dir.join("agents");
    let Ok(entries) = std::fs::read_dir(&agents_dir) else {
        return MarsAgentScan {
            agents: Vec::new(),
            failed_canonical_paths: HashSet::new(),
        };
    };

    let mut agents = Vec::new();
    let mut failed_canonical_paths = HashSet::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let canonical_file_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        let canonical_dest_path = format!("agents/{canonical_file_stem}.md");

        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                diag.warn(
                    "native-agent-read",
                    format!("could not read {}: {e}", path.display()),
                );
                failed_canonical_paths.insert(canonical_dest_path);
                continue;
            }
        };

        let reading = mars_schema::agent::read(&content);
        let (Some(mut profile), Some(body)) = (reading.fields, reading.body) else {
            diag.warn(
                "native-agent-parse",
                format!(
                    "could not parse {}: {}",
                    path.display(),
                    reading
                        .diagnostics
                        .first()
                        .map_or("unreadable", |d| d.message())
                ),
            );
            failed_canonical_paths.insert(canonical_dest_path);
            continue;
        };

        // Every native file carries this name: Claude does not load an Agent whose file has none.
        let agent_name = profile
            .name
            .get_or_insert_with(|| canonical_file_stem.clone())
            .clone();
        agents.push(MarsCanonicalAgent {
            agent_name,
            canonical_dest_path,
            profile,
            overlay: None,
            body,
        });
    }

    MarsAgentScan {
        agents,
        failed_canonical_paths,
    }
}

/// Reconcile native harness agent artifacts written outside target sync. An output the user
/// changed stays and loses its record, as in `remove_recorded`.
pub(crate) fn reconcile_native_agent_surfaces(
    ctx: &NativeAgentReconcileCtx<'_>,
    desired: &HashSet<(String, String)>,
    diag: &mut DiagnosticCollector,
) -> NativeRemovals {
    let mut removed = NativeRemovals::default();
    for item in ctx
        .old_lock
        .items
        .values()
        .filter(|item| item.kind == mars_schema::item::ItemKind::Agent)
    {
        for output in &item.outputs {
            if crate::harness::registry::harness_for_target(&output.target_root).is_none() {
                continue;
            }
            if !is_native_agent_dest_path(output.dest_path.as_str())
                || desired.contains(&(
                    output.target_root.clone(),
                    output.dest_path.as_str().to_string(),
                ))
            {
                continue;
            }
            let dest_rel = output.dest_path.as_str().to_string();
            let native_path = ctx.layout.in_target(&output.target_root, &dest_rel);
            if ctx.dry_run && native_path.symlink_metadata().is_ok() {
                continue;
            }
            match crate::target_sync::removal::remove_recorded(&native_path, item.kind, output) {
                Removal::Absent | Removal::Removed => {
                    removed.deleted.push((output.target_root.clone(), dest_rel));
                }
                Removal::Kept => {
                    crate::target_sync::removal::report_kept(&output.target_root, &dest_rel, diag);
                    removed.kept.push((output.target_root.clone(), dest_rel));
                }
                Removal::Failed(error) => diag.warn(
                    "native-agent-remove",
                    format!("could not remove {}: {error}", native_path.display()),
                ),
            }
        }
    }
    removed.deleted.sort();
    removed.deleted.dedup();
    removed.kept.sort();
    removed.kept.dedup();
    removed
}

fn desired_native_agent_outputs(
    emitting: &[AgentEmissions<'_>],
    failed_canonical_paths: &HashSet<String>,
    previous_lock: &crate::lock::LockFile,
    ctx: &NativeAgentCompileCtx<'_>,
) -> HashSet<(String, String)> {
    let mut desired = HashSet::new();
    for AgentEmissions { agent, emissions } in emitting {
        for NativeEmission { harness, .. } in emissions {
            let extension = crate::compiler::lowering::lowering(*harness)
                .agent
                .extension();
            desired.insert((
                harness.target_dir(),
                format!("agents/{}.{extension}", agent.agent_name),
            ));
        }
    }
    // A failed scan does not prove removal. Carry prior native claims only while
    // the post-apply ownership view still owns the same canonical path, so a
    // canonical delete or rename continues to prune the old native files.
    for item in previous_lock
        .items
        .values()
        .filter(|item| item.kind == mars_schema::item::ItemKind::Agent)
    {
        let Some(canonical_path) = item.outputs.iter().find_map(|output| {
            (output.target_root == crate::lock::CANONICAL_TARGET_ROOT
                && failed_canonical_paths.contains(output.dest_path.as_str()))
            .then_some(output.dest_path.as_str())
        }) else {
            continue;
        };
        if !ctx
            .old_lock
            .contains_output(crate::lock::CANONICAL_TARGET_ROOT, canonical_path)
        {
            continue;
        }
        for output in &item.outputs {
            if crate::harness::registry::harness_for_target(&output.target_root).is_some()
                && is_native_agent_dest_path(output.dest_path.as_str())
            {
                desired.insert((output.target_root.clone(), output.dest_path.to_string()));
            }
        }
    }
    desired
}

/// Compile native harness agents from a pre-scanned canonical store.
pub(crate) fn compile_native_agents(
    ctx: &NativeAgentCompileCtx<'_>,
    policy: &AgentSurfacePolicy,
    emitting: &[AgentEmissions<'_>],
    model_router: &mut NativeModelRoutingRuntime<'_>,
    diag: &mut DiagnosticCollector,
) -> Vec<CompiledNativeOutput> {
    let emit_ctx = NativeAgentEmitCtx {
        layout: ctx.layout,
        old_lock: ctx.old_lock,
        changed_canonical: ctx.changed_canonical,
        saves: ctx.saves,
        options: &ctx.options,
    };
    let mut records = Vec::new();
    let mut project_losses = ProjectLosses::default();
    let mut undescribed: BTreeMap<mars_schema::HarnessId, BTreeSet<String>> = BTreeMap::new();
    let mut codex_emitted = false;
    let mut codex_concerns = Vec::new();
    let mut overriding_never: BTreeMap<mars_schema::HarnessId, Vec<RecordRef>> = BTreeMap::new();

    for AgentEmissions { agent, emissions } in emitting {
        let mut unchecked = UncheckedModel::default();
        for emission in emissions {
            let concerns = emit_lowered_native_agent(
                &NativeAgentEmit {
                    harness: &emission.harness,
                    profile: &emission.profile,
                    body: &agent.body,
                    agent_name: &agent.agent_name,
                    canonical_dest_path: &agent.canonical_dest_path,
                    model: &emission.model,
                    effort_moved: emission.effort_moved.as_ref(),
                },
                &emit_ctx,
                diag,
                &mut records,
                &mut project_losses,
                &mut undescribed,
            );
            if policy.emission_never
                && !policy.delivered_by_meridian(emission.harness)
                && let Some(concerns) = &concerns
            {
                overriding_never
                    .entry(emission.harness)
                    .or_default()
                    .extend(concerns.clone());
            }
            if emission.harness == mars_schema::HarnessId::Codex
                && let Some(concerns) = &concerns
            {
                codex_emitted = true;
                codex_concerns.extend(concerns.iter().cloned());
            }
            if let (NativeModel::Unchecked(token), Some(concerns)) = (&emission.model, concerns)
                && crate::compiler::lowering::lowering(emission.harness)
                    .agent
                    .has_model_field()
            {
                unchecked.add(token, emission.harness.target_dir(), concerns);
            }
        }
        unchecked.record(&agent.agent_name, diag);
    }
    for (harness, concerns) in overriding_never {
        let dir = harness.target_dir();
        let message = format!(
            "agent_emission = \"never\" does not apply to {dir}: Meridian does not deliver its agents; \
             {harness} needs {dir}/agents/, so Mars writes them there",
            harness = harness.as_str(),
        );
        // A dry run has no lock to compare, so a file it would change has no record to wait for.
        if concerns.is_empty() {
            diag.warn_advisory("agent-emission-never-overridden", message);
        } else {
            diag.hold_warning(
                RecordRef::Any(concerns),
                "agent-emission-never-overridden",
                message,
            );
        }
    }
    model_router.report_route_errors(diag);
    project_losses.record(ctx.layout, diag);
    for (harness, agents) in undescribed {
        let names = agents.into_iter().collect::<Vec<_>>().join(", ");
        diag.warn(
            "native-agent-no-description",
            format!(
                "{} does not load an Agent without a `description`; add one to: {names}",
                harness.display_name()
            ),
        );
    }

    // Native Codex files carry no network setting, and a project default is not any one
    // Agent's, so it is recorded once for the target.
    if codex_emitted {
        crate::compiler::lossiness::record_project_network_loss(
            &model_router.config.settings.network_keys(),
            "Codex",
            &codex_concerns,
            diag,
        );
    }

    records
}

/// The files of one agent that carry a model token Mars could not check.
#[derive(Default)]
struct UncheckedModel {
    token: String,
    targets: Vec<String>,
    concerns: Vec<RecordRef>,
    /// A dry run would change one of the files, so there is no lock to compare.
    news_now: bool,
}

impl UncheckedModel {
    fn add(&mut self, token: &str, target_dir: String, concerns: Vec<RecordRef>) {
        // Every emission of an agent falls back to the same first unknown candidate.
        self.token = token.to_string();
        self.targets.push(target_dir);
        self.news_now |= concerns.is_empty();
        self.concerns.extend(concerns);
    }

    fn record(self, agent_name: &str, diag: &mut DiagnosticCollector) {
        if self.targets.is_empty() {
            return;
        }
        let Self {
            token,
            targets,
            concerns,
            news_now,
        } = self;
        let message = format!(
            "{agent_name} asks for model \"{token}\", which Mars doesn't know; it is written as is \
             to {}, where the harness decides. Define an alias with `mars models alias {token} \
             <model-id>` to translate it.",
            targets.join(", ")
        );
        let concerns = if news_now { Vec::new() } else { concerns };
        diag.hold_any(
            concerns,
            Diagnostic::warning("agent.model-unchecked", message),
        );
    }
}

/// Merge a per-agent overlay over the canonical profile for native emission.
///
/// The model list is not merged here: [`ModelList::build`] reads the profile and each config
/// file's model lines.
///
/// Content/policy: optional overlay fields replace the corresponding profile values;
/// absent/`None`/empty overlay slots leave the profile unchanged. `config` adds the project-wide
/// tool rules and `[settings] cross-family`.
pub(crate) fn effective_native_profile(
    profile: &mars_schema::agent::AgentProfile,
    overlay: Option<&crate::config::ComposedOverlay>,
    config: &crate::config::EffectiveProjectConfig,
) -> mars_schema::agent::AgentProfile {
    let mut effective = profile.clone();
    effective.tools = effective_tools(
        &config.settings.tools,
        &profile.tools,
        overlay.map(|overlay| &overlay.tools),
    );
    effective.cross_family =
        crate::build::policy::effective_cross_family(profile, overlay, config).categories;
    let Some(overlay) = overlay else {
        return effective;
    };
    if let Some(description) = &overlay.description {
        effective.description = Some(description.clone());
    }

    // Overlay-provided invocation axes must flip the profile presence bits: lowering
    // keys off `had_*_invocable_field` to decide explicit false is warn-dropped vs
    // omitted-by-default, and those bits only reflect YAML authorship otherwise.
    if let Some(model_invocable) = overlay.model_invocable {
        effective.model_invocable = model_invocable;
        effective.had_model_invocable_field = true;
    }
    if let Some(user_invocable) = overlay.user_invocable {
        effective.user_invocable = user_invocable;
        effective.had_user_invocable_field = true;
    }

    effective
}

/// An agent's native profile with the consumer overlay whose scalar layers apply beside its
/// model list.
#[derive(Clone, Copy)]
pub(crate) struct AgentRef<'a> {
    pub name: &'a str,
    pub profile: &'a mars_schema::agent::AgentProfile,
    pub overlay: Option<&'a crate::config::ComposedOverlay>,
}

/// One native artifact to lower: the harness, its model field, and the profile as it
/// launches on that model.
pub(crate) struct NativeEmission {
    pub harness: mars_schema::HarnessId,
    pub model: crate::compiler::agents::lower::NativeModel,
    pub profile: mars_schema::agent::AgentProfile,
    /// The warning for an effort that moved to a level the model takes.
    pub effort_moved: Option<crate::models::reasoning::EffortWarning>,
}

impl NativeEmission {
    fn new(
        harness: mars_schema::HarnessId,
        model: crate::compiler::agents::lower::NativeModel,
        resolved: crate::build::policy::ModelProfile,
    ) -> Self {
        Self {
            harness,
            model,
            profile: resolved.profile,
            effort_moved: resolved.effort_moved,
        }
    }
}

/// An agent and the files it gets, worked out once per sync for both reconcile and compile: a
/// second routing pass would warn a second time and could drift.
pub(crate) struct AgentEmissions<'a> {
    pub agent: &'a MarsCanonicalAgent,
    pub emissions: Vec<NativeEmission>,
}

#[cfg(test)]
pub(crate) fn agent_emissions<'a>(
    agents: impl IntoIterator<Item = &'a MarsCanonicalAgent>,
    policy: &AgentSurfacePolicy,
    configured_emit_harnesses: &[mars_schema::HarnessId],
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> Vec<AgentEmissions<'a>> {
    agents
        .into_iter()
        .map(|agent| AgentEmissions {
            agent,
            emissions: qualifying_agent_emissions(
                AgentRef {
                    name: &agent.agent_name,
                    profile: &agent.profile,
                    overlay: agent.overlay.as_ref(),
                },
                policy,
                configured_emit_harnesses,
                model_router,
            ),
        })
        .collect()
}

/// Harnesses and native model fields that would receive lowered agent artifacts.
pub(crate) fn qualifying_agent_emissions(
    agent: AgentRef<'_>,
    policy: &AgentSurfacePolicy,
    configured_emit_harnesses: &[mars_schema::HarnessId],
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> Vec<NativeEmission> {
    let list = model_router.model_list(agent.name, agent.profile);
    let mut emissions = Vec::new();
    // Every configured harness the policy emits for, in configured order.
    let emits_all = |harness: &HarnessId| match &policy.delivered {
        AgentSurfaceMode::EmitAll => true,
        AgentSurfaceMode::EmitSelective(_) | AgentSurfaceMode::SuppressAll => {
            !policy.delivered_by_meridian(*harness)
        }
    };
    for harness in configured_emit_harnesses {
        if !emits_all(harness) {
            continue;
        }
        let (model, resolved) = match model_router.emit_all_decision(&list, harness) {
            NativeModelDecision::Set { model_id, token } => (
                crate::compiler::agents::lower::NativeModel::Set(model_id),
                model_router.profile_for_token(agent, &list, Some(&token), *harness),
            ),
            NativeModelDecision::Unchecked { token } => (
                crate::compiler::agents::lower::NativeModel::Unchecked(token.clone()),
                model_router.profile_for_token(agent, &list, Some(&token), *harness),
            ),
            NativeModelDecision::Clear => (
                crate::compiler::agents::lower::NativeModel::Clear,
                model_router.profile_for_token(agent, &list, None, *harness),
            ),
        };
        emissions.push(NativeEmission::new(*harness, model, resolved));
    }
    if let AgentSurfaceMode::EmitSelective(spec) = &policy.delivered
        && spec.copies(agent.name, agent.profile.mode.as_ref())
    {
        let targets: Vec<HarnessId> = spec
            .harnesses
            .iter()
            .copied()
            .filter(|harness| policy.delivered_by_meridian(*harness))
            .collect();
        // One copy, for the harness `meridian spawn` runs the agent on.
        if !targets.is_empty()
            && let Some(launch) = model_router.launch_policy(agent, &list)
            && let Some(harness) = mars_schema::harness::parse(&launch.routing.harness)
            && targets.contains(&harness)
            && let Some(model) = copy_model(harness, &launch.routing)
        {
            emissions.push(NativeEmission::new(
                harness,
                model,
                crate::build::policy::profile_of_launch(agent.profile, &launch),
            ));
        }
    }
    emissions
}

/// What each target's files leave out of the project-wide tool rules, found across all agents
/// and recorded once per target and rule. A loss any agent suffers loudly stays loud, so a
/// read-only agent that covers a lost `edit` deny quietly does not hide the others.
#[derive(Default)]
struct ProjectLosses(BTreeMap<(String, String), (LossyField, Vec<RecordRef>)>);

impl ProjectLosses {
    /// `concerns` are the lock records of the Agent's native file; the loss is news when any
    /// Agent's file changes.
    fn add(&mut self, loss: ProjectLoss, concerns: &[RecordRef]) {
        let (seen, seen_concerns) = self
            .0
            .entry((loss.field.target.clone(), loss.key))
            .or_insert((loss.field.clone(), Vec::new()));
        seen_concerns.extend_from_slice(concerns);
        if matches!(seen.classification, Lossiness::Quiet { .. })
            && matches!(loss.field.classification, Lossiness::Dropped(_))
        {
            *seen = loss.field;
        }
    }

    fn record(self, layout: &Layout, diag: &mut DiagnosticCollector) {
        // Only a project whose `opencode.json` sets `permission` has something the agents' rules
        // take over.
        let outside = opencode_permission::project_sets_permission(layout);
        for ((_, key), (field, concerns)) in self.0 {
            if key == opencode_permission::OUTSIDE_RULES_KEY && !outside {
                continue;
            }
            diag.record_lossy_fields("project", &key, &[field], &concerns);
        }
    }
}

fn emit_lowered_native_agent(
    agent: &NativeAgentEmit<'_>,
    ctx: &NativeAgentEmitCtx<'_>,
    diag: &mut DiagnosticCollector,
    records: &mut Vec<CompiledNativeOutput>,
    project_losses: &mut ProjectLosses,
    undescribed: &mut BTreeMap<mars_schema::HarnessId, BTreeSet<String>>,
) -> Option<Vec<RecordRef>> {
    use crate::compiler::agents::lower::lower_for_harness_with_model;
    use crate::surface_ownership;

    let lowered =
        lower_for_harness_with_model(*agent.harness, agent.profile, agent.body, agent.model);

    let harness_dir = ctx.layout.target(&agent.harness.target_dir());
    let native_agents_dir = harness_dir.join("agents");
    let extension = crate::compiler::lowering::lowering(*agent.harness)
        .agent
        .extension();
    let file_name = format!("{}.{extension}", agent.agent_name);
    let native_path = native_agents_dir.join(&file_name);
    let dest_rel = format!("agents/{file_name}");
    let target_dir = &agent.harness.target_dir();
    let dest_exists = surface_ownership::target_dest_exists(&native_path);
    let existing_bytes = native_path
        .symlink_metadata()
        .ok()
        .filter(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        .and_then(|_| std::fs::read(&native_path).ok());
    let unchanged = existing_bytes.as_deref() == Some(lowered.bytes.as_slice());
    let checksum = crate::types::ContentHash::from(crate::hash::hash_bytes(&lowered.bytes));
    let actual = existing_bytes
        .as_deref()
        .map(|bytes| crate::types::ContentHash::from(crate::hash::hash_bytes(bytes)));
    let recorded = ctx
        .old_lock
        .installed_checksum_for_output(target_dir, &dest_rel);
    let state = crate::target_sync::classify::TargetDest::of_whole(
        dest_exists,
        actual.as_ref(),
        &checksum,
        recorded,
    );
    let package_changed = ctx.changed_canonical.contains(agent.canonical_dest_path);
    // `--diff` reports what a real sync would do, as the real sync does.
    let reports = !ctx.options.dry_run || ctx.options.preview_warnings;
    use crate::target_sync::classify::TargetAction;
    let keeps_edit = match state.action(package_changed, ctx.options.force) {
        TargetAction::Record | TargetAction::Write => false,
        TargetAction::Adopt { matches } => {
            if !surface_ownership::resolve_copy(
                ctx.old_lock,
                target_dir,
                &dest_rel,
                surface_ownership::DestState::new(true, matches),
                ctx.options.force,
                diag,
            ) {
                return None;
            }
            false
        }
        TargetAction::ReplaceEdit => {
            reports
                && !ctx
                    .saves
                    .save_or_keep(target_dir, &dest_rel, &native_path, diag)
        }
        TargetAction::KeepEdit => {
            if reports {
                surface_ownership::warn_diverged(target_dir, &dest_rel, diag);
            }
            true
        }
    };
    if keeps_edit {
        if !ctx.options.dry_run
            && let Some(recorded) = recorded
        {
            records.push(CompiledNativeOutput {
                owner_canonical_dest_path: agent.canonical_dest_path.to_string(),
                target_root: target_dir.to_string(),
                dest_path: dest_rel,
                installed_checksum: recorded.clone(),
            });
        }
        return None;
    }

    // Reported only for a file Mars writes: a preserved user file has no loss to report. A
    // file this run leaves as it was reports it only under `--verbose`. A dry run has no lock
    // to compare, so a file it would change is news at once.
    let concerns = if ctx.options.dry_run && !unchanged {
        Vec::new()
    } else {
        vec![RecordRef::output(target_dir, &dest_rel)]
    };
    diag.record_lossy_fields("agent", agent.agent_name, &lowered.lossy_fields, &concerns);
    if let Some(moved) = agent.effort_moved {
        diag.record_effort_move(agent.agent_name, agent.harness.as_str(), moved, &concerns);
    }
    for loss in lowered.project_losses {
        project_losses.add(loss, &concerns);
    }
    if crate::compiler::lowering::lowering(*agent.harness).needs_description
        && agent.profile.description.is_none()
    {
        undescribed
            .entry(*agent.harness)
            .or_default()
            .insert(agent.agent_name.to_string());
    }

    if unchanged {
        if !ctx.options.dry_run {
            records.push(CompiledNativeOutput {
                owner_canonical_dest_path: agent.canonical_dest_path.to_string(),
                target_root: target_dir.to_string(),
                dest_path: dest_rel,
                installed_checksum: checksum,
            });
        }
        return Some(concerns);
    }

    if ctx.options.dry_run {
        return Some(concerns);
    }

    if let Err(e) = std::fs::create_dir_all(&native_agents_dir) {
        diag.warn(
            "dual-surface-mkdir",
            format!("could not create {}: {e}", native_agents_dir.display()),
        );
        return Some(concerns);
    }

    if let Err(e) = crate::fs::atomic_write(&native_path, &lowered.bytes) {
        diag.warn(
            "dual-surface-write",
            format!("could not write {}: {e}", native_path.display()),
        );
    } else {
        records.push(CompiledNativeOutput {
            owner_canonical_dest_path: agent.canonical_dest_path.to_string(),
            target_root: target_dir.to_string(),
            dest_path: dest_rel,
            installed_checksum: checksum,
        });
    }
    Some(concerns)
}

pub(crate) fn merged_model_aliases_for_native_agents(
    resolved: &crate::sync::ResolvedState,
) -> IndexMap<String, ModelAlias> {
    let mut local_diag = DiagnosticCollector::new();
    crate::models::merged_model_aliases(
        &resolved.graph,
        &resolved.loaded.effective,
        &mut local_diag,
    )
}

/// The model id a native agent file carries on `target_harness`, or `None` when the harness
/// cannot name the model.
fn native_model_id(
    target_harness: &mars_schema::HarnessId,
    resolved: &RoutedModel,
    trace: &crate::routing::RoutingTrace,
) -> Option<String> {
    let selected = trace
        .assessments
        .iter()
        .find(|assessment| assessment.harness == target_harness.as_str());
    let launch = crate::models::harness_model::resolve_harness_model(
        *target_harness,
        &resolved.model_id,
        selected.and_then(|assessment| assessment.chosen_slug.as_deref()),
        selected.and_then(|assessment| assessment.chosen_model.as_deref()),
        resolved.provider_constraint.as_deref(),
        resolved.provider_for_order.as_deref(),
    );
    // The ID the launch passes, so a copy names what the launch would run. Routing acceptance can
    // succeed without a usable OpenCode probe, and OpenCode skips a file whose model is a bare
    // ID: skip the projection instead.
    (*target_harness != mars_schema::HarnessId::OpenCode || launch.harness_model_id.contains('/'))
        .then_some(launch.harness_model_id)
}

/// The model a copy of the launch carries on `harness`: what the launch runs, or none when the
/// agent sets none and the harness picks. `None` when the file cannot name the launch's model: a
/// harness that proves its models with a listing needs the evidence, and OpenCode skips a file
/// whose model is not `provider/model`.
fn copy_model(
    harness: mars_schema::HarnessId,
    routing: &crate::build::bundle::Routing,
) -> Option<crate::compiler::agents::lower::NativeModel> {
    use crate::compiler::agents::lower::NativeModel;
    if routing.model_token.is_empty() {
        return Some(NativeModel::Clear);
    }
    let proven = [MatchEvidence::Confirmed, MatchEvidence::Constrained]
        .iter()
        .any(|evidence| evidence.label() == routing.match_evidence);
    let named = (proven || native_acceptance_policy(harness) == MatchPolicy::AllowPassthrough)
        && (harness != HarnessId::OpenCode || routing.harness_model.contains('/'));
    named.then(|| NativeModel::Set(routing.harness_model.clone()))
}

/// A native harness serves its provider's models directly; a probe-backed one proves a slug
/// with its own listing.
fn native_acceptance_policy(
    target_harness: mars_schema::HarnessId,
) -> crate::routing::acceptance::MatchPolicy {
    use crate::harness::registry::{self, HarnessClass};
    match registry::descriptor(target_harness).class {
        HarnessClass::Native { .. } => crate::routing::acceptance::MatchPolicy::AllowPassthrough,
        HarnessClass::ProbeBacked(_) => {
            crate::routing::acceptance::MatchPolicy::RequireSlugEvidence
        }
    }
}

/// Reconcile native harness agents, then compile when policy allows .
pub(crate) fn run_native_agent_post_sync_lifecycle(
    reconcile_ctx: &NativeAgentReconcileCtx<'_>,
    policy: &AgentSurfacePolicy,
    scan: &MarsAgentScan,
    config: &crate::config::EffectiveProjectConfig,
    compile_ctx: &NativeAgentCompileCtx<'_>,
    model_router: &mut NativeModelRoutingRuntime<'_>,
    diag: &mut DiagnosticCollector,
) -> (Vec<CompiledNativeOutput>, NativeRemovals) {
    // Resolve per-agent overlays into effective profiles ONCE here, so reconcile and
    // compile qualify against identical state without each re-deriving it (and without
    // threading the overlay map through their contexts).
    let resolved = resolve_native_agent_profiles(&scan.agents, config);
    let lock_index = crate::lock::LockIndex::new(compile_ctx.old_lock);
    let emitting: Vec<AgentEmissions<'_>> = resolved
        .iter()
        .filter_map(|agent| {
            let dest = crate::types::DestPath::from(agent.canonical_dest_path.as_str());
            let (_, locked_item, _) =
                lock_index.item_for_output(crate::lock::CANONICAL_TARGET_ROOT, &dest)?;
            let offered_harnesses: Vec<HarnessId> = compile_ctx
                .configured_emit_harnesses
                .iter()
                .copied()
                .filter(|harness| {
                    crate::layer::offered_to(
                        locked_item.source.as_ref(),
                        mars_schema::item::ItemKind::Agent,
                        &harness.target_dir(),
                    )
                })
                .collect();
            Some(AgentEmissions {
                agent,
                emissions: qualifying_agent_emissions(
                    AgentRef {
                        name: &agent.agent_name,
                        profile: &agent.profile,
                        overlay: agent.overlay.as_ref(),
                    },
                    policy,
                    &offered_harnesses,
                    model_router,
                ),
            })
        })
        .collect();
    let desired = desired_native_agent_outputs(
        &emitting,
        &scan.failed_canonical_paths,
        reconcile_ctx.old_lock,
        compile_ctx,
    );
    let removed_native_outputs = reconcile_native_agent_surfaces(reconcile_ctx, &desired, diag);
    let compiled_native_outputs =
        compile_native_agents(compile_ctx, policy, &emitting, model_router, diag);
    (compiled_native_outputs, removed_native_outputs)
}

/// Build the committed `mars.lock` records for project-package items and hooks displaced on this
/// machine by a host bundle, so `mars.lock` stays byte-identical with and without the host.
pub(crate) fn displaced_committed_items(
    target: &crate::sync::target::TargetState,
    graph: &crate::resolve::ResolvedGraph,
    project_targets: &BTreeSet<String>,
    configured_emit_harnesses: &[HarnessId],
    policy: &AgentSurfacePolicy,
    config: &crate::config::EffectiveProjectConfig,
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> Result<IndexMap<String, crate::lock::LockedItemV2>, MarsError> {
    use crate::compiler::agents::lower::lower_for_harness_with_model;
    use crate::lock::{CANONICAL_TARGET_ROOT, LockedItemV2, OutputRecord};
    use mars_schema::item::ItemKind;

    let mut displaced = IndexMap::new();
    let project_harnesses: Vec<HarnessId> = configured_emit_harnesses
        .iter()
        .copied()
        .filter(|harness| project_targets.contains(&harness.target_dir()))
        .collect();

    for item in target.displaced_items() {
        let installed_checksum = item.expected_installed_hash()?;
        let mut outputs = vec![OutputRecord::installed(
            CANONICAL_TARGET_ROOT.to_string(),
            item.dest_path.clone(),
            installed_checksum.clone(),
        )];
        match item.id.kind {
            ItemKind::Agent => {
                let content = match &item.rewritten_content {
                    Some(content) => Some(content.clone()),
                    None => std::fs::read_to_string(&item.source_path).ok(),
                };
                if let Some(content) = content {
                    let reading = mars_schema::agent::read(&content);
                    if let (Some(mut profile), Some(body)) = (reading.fields, reading.body) {
                        let agent_name = profile
                            .name
                            .get_or_insert_with(|| item.id.name.to_string())
                            .clone();
                        let overlay = config.agents.get(&agent_name);
                        let effective = effective_native_profile(&profile, overlay, config);
                        let emissions = qualifying_agent_emissions(
                            AgentRef {
                                name: &agent_name,
                                profile: &effective,
                                overlay,
                            },
                            policy,
                            &project_harnesses,
                            model_router,
                        );
                        for emission in emissions {
                            let lowered = lower_for_harness_with_model(
                                emission.harness,
                                &emission.profile,
                                &body,
                                &emission.model,
                            );
                            let checksum = crate::types::ContentHash::from(
                                crate::hash::hash_bytes(&lowered.bytes),
                            );
                            let ext = crate::compiler::lowering::lowering(emission.harness)
                                .agent
                                .extension();
                            outputs.push(OutputRecord::installed(
                                emission.harness.target_dir(),
                                crate::types::DestPath::from(format!("agents/{agent_name}.{ext}")),
                                checksum,
                            ));
                        }
                    }
                }
                if policy.delivered == AgentSurfaceMode::EmitAll {
                    for target_root in project_targets {
                        if crate::harness::registry::harness_for_target(target_root).is_some() {
                            continue;
                        }
                        let takes_copy = crate::target::spec(target_root).is_none_or(|spec| {
                            spec.default_dest_path(ItemKind::Agent, "__mars_probe__")
                                .is_some()
                        });
                        if takes_copy {
                            outputs.push(OutputRecord::installed(
                                target_root.clone(),
                                item.dest_path.clone(),
                                installed_checksum.clone(),
                            ));
                        }
                    }
                }
            }
            ItemKind::Skill => {
                for target_root in project_targets {
                    outputs.push(OutputRecord::installed(
                        target_root.clone(),
                        item.dest_path.clone(),
                        installed_checksum.clone(),
                    ));
                }
            }
            _ => {}
        }
        let version = graph
            .nodes
            .get(&item.source_name)
            .and_then(|node| node.resolved_ref.version_tag.clone());
        displaced.insert(
            crate::lock::item_key(&item.id),
            LockedItemV2 {
                source: item.source_name.clone(),
                kind: item.id.kind,
                version,
                source_checksum: item.source_hash.clone(),
                source_path: None,
                outputs,
            },
        );
    }

    for hook in target.displaced_hooks() {
        if !project_targets.contains(&hook.target_name) {
            continue;
        }
        let installed_checksum = hook.item.expected_installed_hash()?;
        let Some(dir) = crate::sync::package_dir::PackageDir::new(
            ItemKind::Hook,
            &hook.target_name,
            &hook.parsed.def.name,
        ) else {
            continue;
        };
        let version = graph
            .nodes
            .get(&hook.item.source_name)
            .and_then(|node| node.resolved_ref.version_tag.clone());
        let source_path = graph.nodes.get(&hook.item.source_name).and_then(|node| {
            crate::sync::kept_hooks::lock_source_path(
                &node.rooted_ref.package_root,
                &hook.parsed.hook_dir,
            )
        });
        displaced.insert(
            crate::lock::item_key(&hook.item.id),
            LockedItemV2 {
                source: hook.item.source_name.clone(),
                kind: ItemKind::Hook,
                version,
                source_checksum: hook.item.source_hash.clone(),
                source_path,
                outputs: vec![
                    OutputRecord::installed(
                        CANONICAL_TARGET_ROOT.to_string(),
                        dir.canonical(),
                        installed_checksum.clone(),
                    ),
                    OutputRecord::installed(
                        hook.target_name.clone(),
                        crate::types::DestPath::from(dir.native()),
                        installed_checksum,
                    ),
                ],
            },
        );
    }

    Ok(displaced)
}

/// Each installed agent's name and effective tool rules, for `mars validate`.
pub(crate) fn installed_agent_tools(
    mars_dir: &Path,
    config: &crate::config::EffectiveProjectConfig,
    diag: &mut DiagnosticCollector,
) -> Vec<(String, mars_schema::tool_policy::EffectiveToolPolicy)> {
    let scan = scan_mars_agents(mars_dir, diag);
    let mut agents: Vec<_> = resolve_native_agent_profiles(&scan.agents, config)
        .into_iter()
        .map(|agent| (agent.agent_name, agent.profile.tools))
        .collect();
    agents.sort_by(|a, b| a.0.cmp(&b.0));
    agents
}

/// Apply each agent's overlay over its canonical profile, yielding agents whose
/// `profile` is the effective native profile. Single source of overlay merging
/// for the native lifecycle (routing, description, invocation axes, tool policy).
fn resolve_native_agent_profiles(
    mars_agents: &[MarsCanonicalAgent],
    config: &crate::config::EffectiveProjectConfig,
) -> Vec<MarsCanonicalAgent> {
    mars_agents
        .iter()
        .map(|agent| {
            let overlay = config.agents.get(&agent.agent_name);
            let profile = effective_native_profile(&agent.profile, overlay, config);
            MarsCanonicalAgent {
                agent_name: agent.agent_name.clone(),
                canonical_dest_path: agent.canonical_dest_path.clone(),
                profile,
                overlay: overlay.cloned(),
                body: agent.body.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
