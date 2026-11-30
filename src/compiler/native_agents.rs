//! Native harness agent surfaces: scan, reconcile, compile, and link materialization.

use crate::layout::Layout;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;

use super::agents::opencode_permission;
use super::effective_tools::effective_tools;
use super::lossiness::{Lossiness, LossyField, ProjectLoss};
use super::{AgentSurfaceMode, AgentSurfacePolicy};
use crate::build::policy::Limits;
use crate::build::policy::ModelList;
use crate::build::policy::walk::{Evaluation, Pass, walk};
use crate::compiler::agents::lower::NativeModel;
use crate::config::routing_settings::ResolvedRoutingSettings;
use crate::diagnostic::{Diagnostic, DiagnosticCollector};
use crate::harness::host::{CapabilityCollectionOptions, CapabilitySession};
use crate::lock::RecordRef;
use crate::models::{ModelAlias, ModelSpec, ModelsCache};
use crate::target_sync::removal::Removal;
use mars_schema::tool_rule_map::ToolRuleMap;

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
    options: &'a NativeAgentSurfaceCompileOptions,
}

pub(crate) struct MarsCanonicalAgent {
    pub agent_name: String,
    pub canonical_dest_path: String,
    pub profile: mars_schema::agent::AgentProfile,
    /// The consumer's `[agents.<name>]` overlay, already merged into `profile` except for
    /// the scalar layers that outrank model policies.
    pub overlay: Option<crate::config::AgentOverlay>,
    pub body: String,
}

/// The configured layers that shape an agent's native profile: its `[agents.<name>]`
/// overlay and the project-wide tool rules.
#[derive(Clone, Copy)]
pub(crate) struct ToolConfig<'a> {
    pub agent_overlays: &'a indexmap::IndexMap<String, crate::config::AgentOverlay>,
    pub project_tools: &'a ToolRuleMap,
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
    Skip,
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

#[derive(Debug, Clone)]
struct NativeResolvedModel<'a> {
    model_id: String,
    provider_for_order: Option<String>,
    provider_constraint: Option<String>,
    /// An explicit `provider/model` token is an exact route, unlike a broad
    /// provider constraint supplied by an alias.
    explicit_provider: bool,
    alias: Option<&'a ModelAlias>,
}

impl NativeResolvedModel<'_> {
    /// The agent with no default model: the harness picks, as it does at launch.
    fn unset() -> Self {
        Self {
            model_id: String::new(),
            provider_for_order: None,
            provider_constraint: None,
            explicit_provider: false,
            alias: None,
        }
    }
}

/// Command-scoped native model router. Native surfaces must emit one concrete
/// harness model per file, but the accept/reject decision is delegated to the
/// same routing evaluator used by `mars models resolve`.
pub(crate) struct NativeModelRoutingRuntime<'a> {
    aliases: &'a IndexMap<String, ModelAlias>,
    cache: &'a ModelsCache,
    catalog_model_slugs: Vec<String>,
    routing_settings: ResolvedRoutingSettings,
    /// `[[settings.model-policies]]`, the lowest policy layer, known at sync, and the project's
    /// network settings, which sync reports once per target.
    settings: crate::config::Settings,
    session: CapabilitySession,
    installed_for_native_targets: HashSet<String>,
    memo: HashMap<(String, String), Route>,
}

impl<'a> NativeModelRoutingRuntime<'a> {
    pub(crate) fn collect(
        aliases: &'a IndexMap<String, ModelAlias>,
        cache: &'a ModelsCache,
        routing_settings: ResolvedRoutingSettings,
    ) -> Self {
        let session = CapabilitySession::collect(&CapabilityCollectionOptions {
            offline: crate::models::is_mars_offline(),
            probe_refresh: crate::models::probes::ProbeRefreshMode::Background,
        });
        Self::with_session(aliases, cache, routing_settings, session)
    }

    /// The agent's model list, with the project's `default_model` as the default when no profile
    /// or layer sets one, as in the bundle.
    pub(crate) fn model_list(&self, agent: AgentRef<'_>) -> ModelList {
        ModelList::build(
            agent.profile,
            agent.overlay,
            self.settings.default_model.as_deref(),
        )
    }

    /// Settings model policies join the native precedence chain, as in the bundle.
    pub(crate) fn with_settings(mut self, settings: crate::config::Settings) -> Self {
        self.settings = settings;
        self
    }

    fn with_session(
        aliases: &'a IndexMap<String, ModelAlias>,
        cache: &'a ModelsCache,
        routing_settings: ResolvedRoutingSettings,
        mut session: CapabilitySession,
    ) -> Self {
        let mut installed_for_native_targets = session.installed_harnesses();
        installed_for_native_targets.extend(
            mars_schema::harness::ALL
                .iter()
                .map(|harness| harness.as_str().to_string()),
        );
        session.extend_installed_harnesses(installed_for_native_targets.iter().cloned());
        Self {
            aliases,
            cache,
            catalog_model_slugs: crate::models::catalog_model_slugs(cache),
            routing_settings,
            settings: crate::config::Settings::default(),
            session,
            installed_for_native_targets,
            memo: HashMap::new(),
        }
    }

    /// The model a native file for `target_harness` names.
    ///
    /// `emit_all` writes a file for every configured harness, whatever Meridian runs: the first
    /// entry of the list that harness can run, or none. Otherwise the file is a copy of what
    /// `meridian spawn` would run, so it exists only when that model runs on `target_harness`.
    pub(crate) fn decision_for_profile(
        &mut self,
        agent: AgentRef<'_>,
        list: &ModelList,
        target_harness: &mars_schema::HarnessId,
        emit_all: bool,
    ) -> NativeModelDecision {
        if !emit_all {
            let Some((harness, token)) = self.spawn_route(agent, list) else {
                return NativeModelDecision::Skip;
            };
            if harness != *target_harness {
                return NativeModelDecision::Skip;
            }
            // With no model to run, spawn leaves the choice to the harness: so does the file.
            let Some(token) = token else {
                return NativeModelDecision::Clear;
            };
            return match self.accepted_model_id(&token, target_harness) {
                Some(model_id) => NativeModelDecision::Set { model_id, token },
                None => NativeModelDecision::Skip,
            };
        }
        let mut known_unsupported = false;
        let walked = walk(list, None, false, false, |_, candidate, _| {
            let Some(token) = candidate.token() else {
                return Ok::<_, std::convert::Infallible>(Evaluation::eligible(None));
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

    /// The harness and token `meridian spawn` runs for the agent: the first model of its list
    /// that routes anywhere, with the overlay's, profile's or alias's harness ahead of the
    /// harness order, inside the project's targets. The token is `None` when the agent has no
    /// default and the harness picks. Whether a native file can carry that model is a later
    /// question: spawn runs it either way. Sync cannot see which harnesses the machine has, so
    /// every one counts as installed.
    fn spawn_route(
        &mut self,
        agent: AgentRef<'_>,
        list: &ModelList,
    ) -> Option<(mars_schema::HarnessId, Option<String>)> {
        let scope = crate::config::targets::effective_links(&self.settings).harness_scope();
        let limits = Limits::new(&self.settings, &crate::config::ListSources::default());
        let (aliases, base_cache) = (self.aliases, self.cache);
        // Pass 2 resolves over every provider's rows, decoded when it first runs.
        let every_provider = std::cell::OnceCell::new();
        let walked = walk(
            list,
            None,
            false,
            limits.limits_harnesses(),
            |_, candidate, pass| {
                // Pass 2 resolves a pattern alias that matched nothing over every provider's rows.
                let widened = pass == Pass::Any
                    && crate::build::policy::pattern_miss(candidate, false, aliases, base_cache)
                        .is_some();
                let (cache, slugs) = if widened {
                    let (every, slugs) = every_provider.get_or_init(|| {
                        let every = base_cache.with_every_provider();
                        let slugs = crate::models::catalog_model_slugs(&every);
                        (every, slugs)
                    });
                    (every, Some(slugs.as_slice()))
                } else {
                    (base_cache, None)
                };
                let limits = (pass == Pass::Listed).then_some(&limits);
                let resolved = match candidate.token() {
                    None => NativeResolvedModel::unset(),
                    Some(token) => match Self::resolve_candidate(aliases, cache, token) {
                        Some(resolved) => resolved,
                        None => {
                            let miss = limits.and_then(|limits| {
                                crate::build::policy::pattern_miss(candidate, false, aliases, cache)
                                    .map(|outside| limits.pattern_outside(outside))
                            });
                            return Ok::<_, std::convert::Infallible>(match miss {
                                Some(outside) => Evaluation::passed_over(outside),
                                None => Evaluation::unroutable(format!("`{token}` names no model")),
                            });
                        }
                    },
                };
                let preferred = crate::build::policy::preferred_harness(
                    agent.overlay.and_then(|overlay| overlay.harness.as_deref()),
                    agent
                        .profile
                        .harness
                        .as_ref()
                        .map(|harness| harness.as_str()),
                    resolved.alias.and_then(|alias| alias.harness.as_deref()),
                );
                if let Some(limits) = limits
                    && let Some(outside) = preferred
                        .and_then(|(harness, _)| limits.harness_outside(harness))
                        .or_else(|| {
                            limits.provider_outside(
                                resolved
                                    .provider_constraint
                                    .as_deref()
                                    .or(resolved.provider_for_order.as_deref()),
                            )
                        })
                {
                    return Ok(Evaluation::passed_over(outside));
                }
                let trace = self.evaluate_route(
                    &resolved,
                    scope.clone(),
                    preferred,
                    limits.is_some_and(Limits::limits_harnesses),
                    slugs,
                );
                Ok(
                    match mars_schema::harness::parse(trace.selected_harness()) {
                        Some(harness) => {
                            Evaluation::eligible((harness, candidate.token().map(str::to_string)))
                        }
                        None => Evaluation::unroutable("no harness can run it"),
                    },
                )
            },
        )
        .unwrap_or_else(|never| match never {});
        walked.into_selected().map(|selected| selected.value)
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
        let resolved = token.and_then(|token| {
            Some((
                token,
                Self::resolve_candidate(self.aliases, self.cache, token)?,
            ))
        });
        crate::build::policy::profile_for_model(
            agent.profile,
            agent.overlay,
            list,
            self.settings.model_policies(),
            resolved
                .as_ref()
                .map(|(token, resolved)| crate::build::policy::ModelRef {
                    token,
                    canonical_id: &resolved.model_id,
                    alias: resolved.alias,
                }),
            &crate::build::policy::EffortRoute {
                harness,
                catalog: &self.cache.catalog,
            },
        )
    }

    fn route_candidate(&mut self, token: &str, target_harness: &mars_schema::HarnessId) -> Route {
        let key = (token.to_string(), target_harness.as_str().to_string());
        if let Some(cached) = self.memo.get(&key) {
            return cached.clone();
        }

        let route = match self.accepted_model_id(token, target_harness) {
            Some(model_id) => Route::Routed(model_id),
            None if crate::models::names_no_model(token, self.aliases, self.cache) => {
                Route::Unknown
            }
            None => Route::Unsupported,
        };
        self.memo.insert(key, route.clone());
        route
    }

    fn accepted_model_id(
        &mut self,
        token: &str,
        target_harness: &mars_schema::HarnessId,
    ) -> Option<String> {
        let resolved = Self::resolve_candidate(self.aliases, self.cache, token)?;
        let scope =
            crate::config::targets::HarnessScope::Only([*target_harness].into_iter().collect());
        let trace = self.evaluate_route(&resolved, scope, None, false, None);
        if trace.selected_harness() != target_harness.as_str() {
            return None;
        }
        crate::routing::acceptance::accept_route(
            &trace,
            &self.installed_for_native_targets,
            native_acceptance_policy(*target_harness),
        )
        .ok()?;

        native_model_id(target_harness, &resolved, &trace)
    }

    fn evaluate_route(
        &mut self,
        resolved: &NativeResolvedModel<'_>,
        harness_scope: crate::config::targets::HarnessScope,
        preferred_harness: Option<(&str, crate::routing::RouteSource)>,
        limit_to_order: bool,
        catalog_slugs: Option<&[String]>,
    ) -> crate::routing::RoutingTrace {
        let provider_order = self.routing_settings.provider_order_names();
        let harness_order = self.routing_settings.harness_order_names();
        let default_harness = self.routing_settings.default_harness_name();
        let input = crate::routing::RoutingInput {
            preferred_harness,
            model_id: &resolved.model_id,
            provider_for_order: if resolved.explicit_provider {
                None
            } else {
                resolved.provider_for_order.as_deref()
            },
            provider_constraint: resolved.provider_constraint.as_deref(),
            settings_provider_order: provider_order.as_deref(),
            settings_harness_order: harness_order.as_deref(),
            limit_to_order,
            config_default_harness: default_harness.as_deref(),
            installed_harnesses: &self.installed_for_native_targets,
            excluded_harnesses: &[],
            harness_scope,
            catalog_model_slugs: Some(catalog_slugs.unwrap_or(self.catalog_model_slugs.as_slice())),
        };
        crate::routing::evaluate_candidates(&input, &mut self.session, |_| {
            crate::harness::host::AuthState::Unchecked
        })
    }

    fn resolve_candidate(
        aliases: &'a IndexMap<String, ModelAlias>,
        cache: &ModelsCache,
        token: &str,
    ) -> Option<NativeResolvedModel<'a>> {
        let alias = aliases.get(token);
        let (raw_model_token, token_provider_constraint) =
            crate::models::split_provider_constrained_model_token(token);
        let explicit_provider = token_provider_constraint.is_some();
        let model_id = match alias {
            Some(alias) => crate::models::resolve_model_id_for_alias(alias, cache)?,
            None => raw_model_token.clone(),
        };
        if model_id.trim().is_empty() {
            return None;
        }

        let provider_constraint = alias
            .and_then(provider_constraint_for_alias)
            .or(token_provider_constraint.clone());
        let provider_for_order = alias
            .and_then(|alias| crate::models::resolve_provider_for_alias(alias, cache))
            .or_else(|| {
                token_provider_constraint.or_else(|| {
                    crate::models::infer_provider_from_model_id(&model_id).map(str::to_string)
                })
            });

        Some(NativeResolvedModel {
            model_id,
            provider_for_order,
            provider_constraint,
            explicit_provider,
            alias,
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
    policy: &AgentSurfacePolicy,
    mars_agents: &[MarsCanonicalAgent],
    failed_canonical_paths: &HashSet<String>,
    previous_lock: &crate::lock::LockFile,
    ctx: &NativeAgentCompileCtx<'_>,
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> HashSet<(String, String)> {
    let mut desired = HashSet::new();
    for agent in mars_agents.iter().filter(|agent| {
        ctx.old_lock.contains_output(
            crate::lock::CANONICAL_TARGET_ROOT,
            &agent.canonical_dest_path,
        )
    }) {
        for NativeEmission { harness, .. } in qualifying_agent_emissions(
            AgentRef {
                name: &agent.agent_name,
                profile: &agent.profile,
                overlay: agent.overlay.as_ref(),
            },
            policy,
            ctx.configured_emit_harnesses,
            model_router,
        ) {
            let extension = crate::compiler::lowering::lowering(harness)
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
pub(crate) fn compile_native_agents<'a>(
    ctx: &NativeAgentCompileCtx<'_>,
    policy: &AgentSurfacePolicy,
    mars_agents: impl IntoIterator<Item = &'a MarsCanonicalAgent>,
    model_router: &mut NativeModelRoutingRuntime<'_>,
    diag: &mut DiagnosticCollector,
) -> Vec<CompiledNativeOutput> {
    let emit_ctx = NativeAgentEmitCtx {
        layout: ctx.layout,
        old_lock: ctx.old_lock,
        options: &ctx.options,
    };
    let mut records = Vec::new();
    let mut project_losses = ProjectLosses::default();
    let mut undescribed = BTreeSet::new();
    let mut codex_emitted = false;
    let mut codex_concerns = Vec::new();
    let mut overriding_never: BTreeMap<mars_schema::HarnessId, Vec<RecordRef>> = BTreeMap::new();

    // `mars_agents` carry already overlay-resolved profiles (resolved once in
    // run_native_agent_post_sync_lifecycle for both reconcile and compile).
    for agent in mars_agents {
        let effective_profile = &agent.profile;
        let mut unchecked = UncheckedModel::default();
        for emission in qualifying_agent_emissions(
            AgentRef {
                name: &agent.agent_name,
                profile: effective_profile,
                overlay: agent.overlay.as_ref(),
            },
            policy,
            ctx.configured_emit_harnesses,
            model_router,
        ) {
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
            "agent_emission = \"never\" does not apply to {dir}: Meridian does not launch {harness}, \
             which can only run an agent from {dir}/agents/, so Mars writes them there",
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
    project_losses.record(ctx.layout, diag);
    if !undescribed.is_empty() {
        let names = undescribed.into_iter().collect::<Vec<_>>().join(", ");
        diag.warn(
            "native-agent-no-description",
            format!("Claude does not load an Agent without a `description`; add one to: {names}"),
        );
    }

    // Native Codex files carry no network setting, and a project default is not any one
    // Agent's, so it is recorded once for the target.
    if codex_emitted {
        crate::compiler::lossiness::record_project_network_loss(
            &model_router.settings.network_keys(),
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
/// The model list is not merged here: [`ModelList::build`] reads the profile and the overlay.
///
/// Content/policy: optional overlay fields replace the corresponding profile values;
/// absent/`None`/empty overlay slots leave the profile unchanged.
pub(crate) fn effective_native_profile(
    profile: &mars_schema::agent::AgentProfile,
    overlay: Option<&crate::config::AgentOverlay>,
    project_tools: &ToolRuleMap,
) -> mars_schema::agent::AgentProfile {
    let mut effective = profile.clone();
    effective.tools = effective_tools(
        project_tools,
        &profile.tools,
        overlay.map(|overlay| &overlay.tools),
    );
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
    pub overlay: Option<&'a crate::config::AgentOverlay>,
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

/// Harnesses and native model fields that would receive lowered agent artifacts.
pub(crate) fn qualifying_agent_emissions(
    agent: AgentRef<'_>,
    policy: &AgentSurfacePolicy,
    configured_emit_harnesses: &[mars_schema::HarnessId],
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> Vec<NativeEmission> {
    use mars_schema::HarnessId;

    let list = model_router.model_list(agent);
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
        let (model, resolved) = match model_router.decision_for_profile(agent, &list, harness, true)
        {
            NativeModelDecision::Set { model_id, token } => (
                crate::compiler::agents::lower::NativeModel::Set(model_id),
                model_router.profile_for_token(agent, &list, Some(&token), *harness),
            ),
            NativeModelDecision::Unchecked { token } => (
                crate::compiler::agents::lower::NativeModel::Unchecked(token.clone()),
                model_router.profile_for_token(agent, &list, Some(&token), *harness),
            ),
            NativeModelDecision::Clear | NativeModelDecision::Skip => (
                crate::compiler::agents::lower::NativeModel::Clear,
                model_router.profile_for_token(agent, &list, None, *harness),
            ),
        };
        emissions.push(NativeEmission::new(*harness, model, resolved));
    }
    if let AgentSurfaceMode::EmitSelective(spec) = &policy.delivered
        && spec.copies(agent.name, agent.profile.mode.as_ref())
    {
        for harness in spec
            .harnesses
            .iter()
            .filter(|harness| policy.delivered_by_meridian(**harness))
        {
            let (model, token) =
                match model_router.decision_for_profile(agent, &list, harness, false) {
                    NativeModelDecision::Set { model_id, token } => (
                        crate::compiler::agents::lower::NativeModel::Set(model_id),
                        Some(token),
                    ),
                    // The agent has no default: spawn leaves the choice to the harness, as the copy does.
                    NativeModelDecision::Clear => {
                        (crate::compiler::agents::lower::NativeModel::Clear, None)
                    }
                    NativeModelDecision::Unchecked { .. } | NativeModelDecision::Skip => continue,
                };
            emissions.push(NativeEmission::new(
                *harness,
                model,
                model_router.profile_for_token(agent, &list, token.as_deref(), *harness),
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
    undescribed: &mut BTreeSet<String>,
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
    if !surface_ownership::resolve_copy(
        ctx.old_lock,
        target_dir,
        &dest_rel,
        surface_ownership::DestState::new(dest_exists, unchanged),
        ctx.options.force,
        diag,
    ) {
        return None;
    }

    let checksum = crate::types::ContentHash::from(crate::hash::hash_bytes(&lowered.bytes));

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
        undescribed.insert(agent.agent_name.to_string());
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

    // `--diff` reports an edit a real sync would overwrite, as the real sync does.
    if (!ctx.options.dry_run || ctx.options.preview_warnings)
        && !ctx.options.force
        && let Some(existing_bytes) = existing_bytes
        && let Some(recorded_checksum) = ctx
            .old_lock
            .installed_checksum_for_output(target_dir, &dest_rel)
        && crate::hash::hash_bytes(&existing_bytes) != recorded_checksum.as_ref()
    {
        diag.warn(
            "native-agent-projection-repaired",
            format!(
                "{} diverged native agent: {target_dir}/{dest_rel}",
                if ctx.options.dry_run {
                    "would repair"
                } else {
                    "repaired"
                }
            ),
        );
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

fn provider_constraint_for_alias(alias: &ModelAlias) -> Option<String> {
    match &alias.spec {
        ModelSpec::Pinned { provider, .. } | ModelSpec::PinnedWithMatch { provider, .. } => {
            provider.clone()
        }
        ModelSpec::AutoResolve { provider, .. } => provider.clone(),
        ModelSpec::Inherit => None,
    }
    .map(|provider| provider.trim().to_ascii_lowercase())
    .filter(|provider| !provider.is_empty())
}

/// The model id a native agent file carries on `target_harness`, or `None` when the harness
/// cannot name the model.
fn native_model_id(
    target_harness: &mars_schema::HarnessId,
    resolved: &NativeResolvedModel<'_>,
    trace: &crate::routing::RoutingTrace,
) -> Option<String> {
    if *target_harness != mars_schema::HarnessId::OpenCode {
        return Some(resolved.model_id.clone());
    }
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
    // Routing acceptance can succeed without a usable OpenCode probe.
    // Never emit a bare model id in that case: OpenCode requires a
    // provider/model slug, so skip this native projection instead.
    (!launch.harness_model_id.is_empty() && launch.harness_model_id.contains('/'))
        .then_some(launch.harness_model_id)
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
    tool_config: ToolConfig<'_>,
    compile_ctx: &NativeAgentCompileCtx<'_>,
    model_router: &mut NativeModelRoutingRuntime<'_>,
    diag: &mut DiagnosticCollector,
) -> (Vec<CompiledNativeOutput>, NativeRemovals) {
    // Resolve per-agent overlays into effective profiles ONCE here, so reconcile and
    // compile qualify against identical state without each re-deriving it (and without
    // threading the overlay map through their contexts).
    let resolved = resolve_native_agent_profiles(&scan.agents, tool_config);
    let desired = desired_native_agent_outputs(
        policy,
        &resolved,
        &scan.failed_canonical_paths,
        reconcile_ctx.old_lock,
        compile_ctx,
        model_router,
    );
    let removed_native_outputs = reconcile_native_agent_surfaces(reconcile_ctx, &desired, diag);
    let compiled_native_outputs = compile_native_agents(
        compile_ctx,
        policy,
        resolved.iter().filter(|agent| {
            compile_ctx.old_lock.contains_output(
                crate::lock::CANONICAL_TARGET_ROOT,
                &agent.canonical_dest_path,
            )
        }),
        model_router,
        diag,
    );
    (compiled_native_outputs, removed_native_outputs)
}

/// Each installed agent's name and effective tool rules, for `mars validate`.
pub(crate) fn installed_agent_tools(
    mars_dir: &Path,
    config: ToolConfig<'_>,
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
    config: ToolConfig<'_>,
) -> Vec<MarsCanonicalAgent> {
    let ToolConfig {
        agent_overlays,
        project_tools,
    } = config;
    mars_agents
        .iter()
        .map(|agent| {
            let profile = effective_native_profile(
                &agent.profile,
                agent_overlays.get(&agent.agent_name),
                project_tools,
            );
            MarsCanonicalAgent {
                agent_name: agent.agent_name.clone(),
                canonical_dest_path: agent.canonical_dest_path.clone(),
                profile,
                overlay: agent_overlays.get(&agent.agent_name).cloned(),
                body: agent.body.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
