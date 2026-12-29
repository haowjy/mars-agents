//! Native harness agent surfaces: scan, reconcile, compile, and link materialization.

use crate::layout::Layout;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use super::NativeAgentsPolicy;
use super::agents::opencode_permission;
use super::lossiness::{Lossiness, LossyField, ProjectLoss};
use crate::build::policy::{ModelList, PolicyInput, ResolvedPolicy, RouteEnv};
use crate::compiler::agents::lower::NativeModel;
use crate::compiler::skills::graph::{SkillGraph, SkillGraphs, is_machine_local};
use crate::config::EffectiveProjectConfig;
use crate::diagnostic::{Diagnostic, DiagnosticCollector};
use crate::error::MarsError;
use crate::harness::host::{CapabilityCollectionOptions, CapabilitySession};
use crate::lock::RecordRef;
use crate::models::{Aliases, ModelsCache};
use crate::routing::MatchEvidence;
use crate::routing::acceptance::MatchPolicy;
use crate::target_sync::removal::Removal;
use mars_schema::HarnessId;
use mars_schema::agent::AgentMode;
use mars_schema::alias::name_model;
use mars_schema::append_instructions::AppendInstructions;
use mars_schema::effective_tools::effective_tools;

/// Whether the harness's own agent tool is a route for the agent, wherever a file for it is
/// written (`every_agent = true` writes one for every agent). `mars agents` reads this too.
pub fn is_native_route(name: &str, mode: Option<&AgentMode>, fanout: &[String]) -> bool {
    mode != Some(&AgentMode::Primary) && !fanout.iter().any(|f| f.eq_ignore_ascii_case(name))
}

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

pub use crate::lock::{CompiledNativeOutput, NativeOutputChange};

/// What native agent emission leaves in the targets.
#[derive(Debug, Default)]
pub(crate) struct NativeCompilation {
    /// Every file Mars owns there, for the lock.
    pub outputs: Vec<CompiledNativeOutput>,
    /// The files this run wrote (in a dry run, would), by `(target_root, dest_path)`.
    pub written: BTreeMap<(String, String), NativeOutputChange>,
}

/// Inputs for native harness agent reconcile (removals outside target sync).
pub(crate) struct NativeAgentReconcileCtx<'a> {
    pub layout: &'a Layout,
    pub old_lock: &'a crate::lock::InstalledRecords,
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
    pub old_lock: &'a crate::lock::InstalledRecords,
    /// The canonical paths of the agents this sync installed or changed in `.mars`: a native
    /// file the user edited is replaced only when its package changed it.
    pub changed_canonical: &'a HashSet<String>,
    /// `(target_root, "agents/<file>.md")` pairs left untouched and unowned in the lock:
    /// unstamped target agent files adopted in place.
    pub adopted_paths: &'a HashSet<(String, String)>,
    /// What this work tree's `info/exclude` block lists: unstamped files Mars wrote in an older
    /// release (e.g. after `.mars/` is deleted) still appear there and are treated as Mars's.
    pub facts: &'a crate::sync::machine_local::Facts,
    /// Where an edited file is saved before it is replaced.
    pub saves: &'a crate::conflict_saves::ConflictSaves,
    /// [`loaded_skill_md`] for an agent's canonical path, a skill and a harness.
    pub skill_md: &'a dyn Fn(&str, &str, HarnessId) -> Option<String>,
    pub options: NativeAgentSurfaceCompileOptions,
}

/// The `SKILL.md` that goes into an agent's file on a harness whose files hold the text of loaded
/// skills, or `None` when the file only names the skill.
///
/// It is the copy installed in the target (in a dry run, the one `synced` would install), so it agrees with the folder the file names, on the
/// harness variant and on a local edit. An agent of the project takes only what the project
/// supplies, as in [`crate::sync::rewrite::RenameIndex`]: its checksum is in `mars.lock`, so the
/// file must come out the same whatever this machine's user level or host adds or displaces.
pub(crate) fn loaded_skill_md(
    target: &crate::sync::target::TargetState,
    layout: &Layout,
    synced: &[crate::target_sync::TargetSyncOutcome],
    agent_dest_path: &str,
    skill: &str,
    harness: HarnessId,
) -> Option<String> {
    use mars_schema::item::ItemKind;

    let machine_agent = target
        .agents()
        .any(|item| item.dest_path.as_str() == agent_dest_path && is_machine_local(item));
    let allowed = |item: &&crate::sync::target::TargetItem| {
        item.id.kind == ItemKind::Skill
            && item.id.name.as_str() == skill
            && (machine_agent || !is_machine_local(item))
    };
    if !target.items.values().any(|item| allowed(&item)) {
        if machine_agent {
            return None;
        }
        let displaced = target.displaced_items().iter().find(allowed)?;
        return crate::compiler::variants::native_skill_md(
            &displaced.source_path,
            &displaced.content(),
            harness.as_str(),
        );
    }
    let (target_dir, folder) = (harness.target_dir(), format!("skills/{skill}"));
    if let Some(unwritten) = synced
        .iter()
        .find(|outcome| outcome.target == target_dir)
        .and_then(|outcome| outcome.unwritten_skill_md.get(&folder))
    {
        return Some(unwritten.clone());
    }
    let installed = layout.in_target(&target_dir, format!("{folder}/SKILL.md"));
    std::fs::read_to_string(installed).ok()
}

struct NativeAgentEmit<'a> {
    harness: &'a mars_schema::HarnessId,
    profile: &'a mars_schema::agent::AgentProfile,
    append_instructions: Option<&'a str>,
    body: &'a str,
    agent_name: &'a str,
    canonical_dest_path: &'a str,
    model: &'a crate::compiler::agents::lower::NativeModel,
    /// The warning for an effort that moved to a level the model takes.
    effort_moved: Option<&'a crate::models::reasoning::EffortWarning>,
}

struct NativeAgentEmitCtx<'a> {
    layout: &'a Layout,
    old_lock: &'a crate::lock::InstalledRecords,
    changed_canonical: &'a HashSet<String>,
    adopted_paths: &'a HashSet<(String, String)>,
    facts: &'a crate::sync::machine_local::Facts,
    saves: &'a crate::conflict_saves::ConflictSaves,
    skill_md: &'a dyn Fn(&str, &str, HarnessId) -> Option<String>,
    options: &'a NativeAgentSurfaceCompileOptions,
}

pub(crate) struct MarsCanonicalAgent {
    /// The installed file's stem, which every native file is named after.
    pub agent_name: String,
    pub canonical_dest_path: String,
    /// Raw file bytes read from `.mars/agents/<stem>.md`, to check whether a declared Agent
    /// matches what was scanned without re-routing it.
    pub raw_content: String,
    pub profile: mars_schema::agent::AgentProfile,
    /// The consumer's `[agents.<name>]` overlay, already merged into `profile` except for
    /// the scalar layers that outrank model policies.
    pub overlay: Option<crate::config::ComposedOverlay>,
    /// What the packages append for it.
    pub package_instructions: Option<AppendInstructions>,
    /// Installed by one of this machine's own layers.
    pub machine_local: bool,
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

    /// Give each agent what its file does not hold: what the packages append for it, and whose it
    /// is.
    pub(crate) fn with_installed(mut self, target: &crate::sync::target::TargetState) -> Self {
        for item in target.agents() {
            for agent in &mut self.agents {
                if agent.canonical_dest_path == item.dest_path.as_str() {
                    agent.package_instructions = item.packages_add.append_instructions.clone();
                    agent.machine_local = is_machine_local(item);
                }
            }
        }
        self
    }
}

/// A launch-route resolution failure recorded when planning native agent emissions.
pub(crate) struct RouteWarning {
    agent: String,
    /// `Some(h)` when the unfiltered path wrote a file without a model for `h`; `None` when the
    /// selective path omitted the copy.
    harness: Option<HarnessId>,
    reason: String,
}

impl RouteWarning {
    fn report(&self, diag: &mut DiagnosticCollector) {
        let message = match self.harness {
            Some(harness) => format!(
                "agent `{}` for {harness} written without a model: its launch route did not resolve: {}",
                self.agent, self.reason
            ),
            None => format!(
                "agent `{}` gets no native copy: its launch route did not resolve: {}",
                self.agent, self.reason
            ),
        };
        diag.warn("native-route-failed", message);
    }
}

/// Command-scoped native model router. Both unfiltered and routing-filtered native emissions
/// delegate to `crate::build::policy::resolve_policy_in` and `copy_model`.
pub(crate) struct NativeModelRoutingRuntime<'a> {
    aliases: &'a Aliases,
    /// The catalog and capability session, with every harness counted as installed.
    env: RouteEnv,
    /// The project's settings and each agent's config-file model lines.
    config: EffectiveProjectConfig,
}

impl<'a> NativeModelRoutingRuntime<'a> {
    pub(crate) fn collect(
        aliases: &'a Aliases,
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
        self.config.model_list(Some(name), profile)
    }

    fn with_session(
        aliases: &'a Aliases,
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
            env,
            config,
        }
    }

    fn resolve_policy(
        &mut self,
        agent: AgentRef<'_>,
        list: &ModelList,
        target_harness: Option<HarnessId>,
    ) -> Result<ResolvedPolicy, MarsError> {
        let mut input = PolicyInput::for_agent(agent.name, agent.profile, self.aliases, &[]);
        input.target_harness = target_harness;
        input.package_instructions = agent.package_instructions;
        crate::build::policy::resolve_policy_in(&mut self.env, &self.config, input, list)
    }

    /// Whether `disabled-models` covers a token the catalog does not know.
    fn disabled(&self, token: &str) -> bool {
        let (model, provider) = crate::models::split_provider_constrained_model_token(token);
        !crate::models::disabled::DisabledModels::new(
            &self.config,
            &self.env.cache().catalog,
            self.aliases,
        )
        .of_model(&model, provider.as_deref())
        .is_empty()
    }

    /// Shared tail turning a resolved launch into a native emission:
    /// - When `copy_model` names a model (or `Clear` for an unset default), emit it with the
    ///   launch's resolved profile.
    /// - When `copy_model` returns `None`, `clear_fallback = true` (unfiltered path) writes the
    ///   file without a model field; `clear_fallback = false` (routing-filtered path) emits
    ///   nothing so a selective copy never runs a different model than `meridian spawn`.
    fn emission_from_launch(
        &mut self,
        agent: AgentRef<'_>,
        harness: HarnessId,
        launch: &ResolvedPolicy,
        clear_fallback: bool,
    ) -> Option<NativeEmission> {
        if let Some(model) = copy_model(harness, &launch.routing) {
            Some(NativeEmission::new(
                harness,
                model,
                crate::build::policy::profile_of_launch(agent.profile, launch),
            ))
        } else if clear_fallback {
            Some(NativeEmission::new(
                harness,
                NativeModel::Clear,
                self.profile_for_token(agent, None, harness),
            ))
        } else {
            None
        }
    }

    /// Resolve a native emission for one unfiltered harness (always produces a file).
    pub(crate) fn resolve_for_harness(
        &mut self,
        agent: AgentRef<'_>,
        list: &ModelList,
        harness: HarnessId,
    ) -> (NativeEmission, Option<RouteWarning>) {
        match self.resolve_policy(agent, list, Some(harness)) {
            Ok(launch) => (
                self.emission_from_launch(agent, harness, &launch, true)
                    .expect("clear_fallback = true always yields an emission"),
                None,
            ),
            Err(MarsError::Selection {
                code: "model_candidates_exhausted",
                ..
            }) => {
                let entries = list.entries();
                let first_unchecked = entries
                    .first()
                    .filter(|_| {
                        entries.iter().all(|entry| {
                            crate::models::names_no_model(
                                &entry.token,
                                &self.aliases.merged,
                                self.env.cache(),
                            )
                        })
                    })
                    .map(|entry| entry.token.as_str())
                    .filter(|token| !self.disabled(token))
                    .filter(|token| {
                        harness != HarnessId::OpenCode
                            || crate::models::split_provider_constrained_model_token(token)
                                .1
                                .is_some()
                    });
                let emission = if let Some(token) = first_unchecked {
                    NativeEmission::new(
                        harness,
                        NativeModel::Unchecked(token.to_string()),
                        self.profile_for_token(agent, Some(token), harness),
                    )
                } else {
                    NativeEmission::new(
                        harness,
                        NativeModel::Clear,
                        self.profile_for_token(agent, None, harness),
                    )
                };
                (emission, None)
            }
            Err(err) => {
                // Any router error on the write-to-every-harness path still writes the file
                // without a model field, plus a warning.
                let reason = match err {
                    MarsError::Selection { message, .. } => message,
                    other => other.to_string(),
                };
                (
                    NativeEmission::new(
                        harness,
                        NativeModel::Clear,
                        self.profile_for_token(agent, None, harness),
                    ),
                    Some(RouteWarning {
                        agent: agent.name.to_string(),
                        harness: Some(harness),
                        reason,
                    }),
                )
            }
        }
    }

    /// Resolve a routing-filtered native copy for `selected` harnesses: one copy for the harness
    /// `meridian spawn` runs the agent on, if it is in `selected` and `copy_model` can name it.
    pub(crate) fn resolve_selective(
        &mut self,
        agent: AgentRef<'_>,
        list: &ModelList,
        selected: &[HarnessId],
    ) -> (Option<NativeEmission>, Option<RouteWarning>) {
        if selected.is_empty() {
            return (None, None);
        }
        match self.resolve_policy(agent, list, None) {
            Ok(launch) => (
                mars_schema::harness::parse(&launch.routing.harness)
                    .filter(|harness| selected.contains(harness))
                    .and_then(|harness| self.emission_from_launch(agent, harness, &launch, false)),
                None,
            ),
            Err(MarsError::Selection {
                code: "model_candidates_exhausted",
                ..
            }) => (None, None),
            Err(err) => {
                // A selection error's `Display` ends in the empty route report.
                let reason = match err {
                    MarsError::Selection { message, .. } => message,
                    other => other.to_string(),
                };
                (
                    None,
                    Some(RouteWarning {
                        agent: agent.name.to_string(),
                        harness: None,
                        reason,
                    }),
                )
            }
        }
    }

    /// The profile as it launches on the model `token` routes to for `harness`, or with no model
    /// at all (`None`); see [`crate::build::policy::profile_for_model`].
    pub(crate) fn profile_for_token(
        &mut self,
        agent: AgentRef<'_>,
        token: Option<&str>,
        harness: mars_schema::HarnessId,
    ) -> crate::build::policy::ModelProfile {
        let rows = &self.env.cache().models;
        let named = token.and_then(|token| {
            let named = name_model(token, &self.aliases.merged, rows).ok()?;
            (!named.unresolved && !named.id.trim().is_empty()).then_some((token, named))
        });
        crate::build::policy::profile_for_model(
            agent.profile,
            agent.overlay,
            &self.config.layers,
            &crate::build::policy::agent_rules(
                Some(agent.name),
                agent.profile,
                None,
                agent.package_instructions,
            ),
            &self.aliases.view(rows),
            named
                .as_ref()
                .map(|(token, named)| crate::build::policy::ModelRef::new(token, named, rows)),
            &crate::build::policy::EffortRoute {
                harness,
                catalog: &self.env.cache().catalog,
            },
        )
    }
}

/// Lock-recorded native agent paths to keep until native-agent reconciliation runs.
pub fn native_agent_orphan_preserve_paths(
    old_lock: &crate::lock::InstalledRecords,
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

/// Read the canonical agents `is_installed` accepts, by their path in `.mars/`, from the `files` of
/// `.mars/agents/`. Any other file there is the user's: it is not emitted, and one Mars cannot read fails nothing.
pub(crate) fn scan_mars_agents(
    files: Vec<std::path::PathBuf>,
    is_installed: impl Fn(&str) -> bool,
    diag: &mut DiagnosticCollector,
) -> MarsAgentScan {
    let mut agents = Vec::new();
    let mut failed_canonical_paths = HashSet::new();
    for path in files {
        if path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let canonical_file_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        let canonical_dest_path = format!("agents/{canonical_file_stem}.md");
        if !is_installed(&canonical_dest_path) {
            continue;
        }

        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                // The user replaced the file with a folder, which sync reports as an edit.
                if !path.is_dir() {
                    diag.error(
                        "native-agent-read",
                        format!("could not read {}: {e}", path.display()),
                    );
                }
                failed_canonical_paths.insert(canonical_dest_path);
                continue;
            }
        };

        let reading = mars_schema::agent::read(&content);
        let (Some(profile), Some(body)) = (reading.fields, reading.body) else {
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

        agents.push(MarsCanonicalAgent {
            agent_name: canonical_file_stem,
            canonical_dest_path,
            raw_content: content,
            profile,
            overlay: None,
            package_instructions: None,
            machine_local: false,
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
            match crate::target_sync::removal::remove_recorded(
                &native_path,
                item.kind,
                output,
                ctx.dry_run,
            ) {
                Removal::Absent | Removal::Removed => {
                    removed.deleted.push((output.target_root.clone(), dest_rel));
                }
                Removal::Kept => {
                    crate::target_sync::removal::report_kept(&output.target_root, &dest_rel, diag);
                    removed.kept.push((output.target_root.clone(), dest_rel));
                }
                Removal::Failed(error) => {
                    crate::target_sync::removal::report_failed(&output.target_root, &error, diag);
                }
            }
        }
    }
    removed.deleted.sort();
    removed.kept.sort();
    removed
}

fn desired_native_agent_outputs(
    emitting: &[AgentEmissions],
    failed_canonical_paths: &HashSet<String>,
    previous_lock: &crate::lock::InstalledRecords,
    ctx: &NativeAgentCompileCtx<'_>,
) -> HashSet<(String, String)> {
    let mut desired = HashSet::new();
    for AgentEmissions { agent, planned } in emitting {
        for NativeEmission { harness, .. } in &planned.emissions {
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
    emitting: &[AgentEmissions],
    model_router: &NativeModelRoutingRuntime<'_>,
    diag: &mut DiagnosticCollector,
) -> NativeCompilation {
    let emit_ctx = NativeAgentEmitCtx {
        layout: ctx.layout,
        old_lock: ctx.old_lock,
        changed_canonical: ctx.changed_canonical,
        adopted_paths: ctx.adopted_paths,
        facts: ctx.facts,
        saves: ctx.saves,
        skill_md: ctx.skill_md,
        options: &ctx.options,
    };
    let mut compiled = NativeCompilation::default();
    let mut project_losses = ProjectLosses::default();
    let mut undescribed: BTreeMap<mars_schema::HarnessId, BTreeSet<String>> = BTreeMap::new();
    let mut codex_emitted = false;
    let mut codex_concerns = Vec::new();

    for AgentEmissions { agent, planned } in emitting {
        let mut unchecked = UncheckedModel::default();
        for emission in &planned.emissions {
            let concerns = emit_lowered_native_agent(
                &NativeAgentEmit {
                    harness: &emission.harness,
                    profile: &emission.profile,
                    append_instructions: emission.append_instructions.as_deref(),
                    body: &agent.body,
                    agent_name: &agent.agent_name,
                    canonical_dest_path: &agent.canonical_dest_path,
                    model: &emission.model,
                    effort_moved: emission.effort_moved.as_ref(),
                },
                &emit_ctx,
                diag,
                &mut compiled,
                &mut project_losses,
                &mut undescribed,
            );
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
    for AgentEmissions { planned, .. } in emitting {
        for warning in &planned.route_warnings {
            warning.report(diag);
        }
    }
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

    compiled
}

/// The files of one agent that carry a model token Mars could not check.
#[derive(Default)]
struct UncheckedModel {
    token: String,
    targets: Vec<String>,
    concerns: Vec<RecordRef>,
}

impl UncheckedModel {
    fn add(&mut self, token: &str, target_dir: String, concerns: Vec<RecordRef>) {
        // Every emission of an agent falls back to the same first unknown candidate.
        self.token = token.to_string();
        self.targets.push(target_dir);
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
        } = self;
        let message = format!(
            "{agent_name} asks for model \"{token}\", which Mars doesn't know; it is written as is \
             to {}, where the harness decides. Define an alias with `{}` to translate it.",
            targets.join(", "),
            crate::types::managed_cmd(&format!("mars models alias {token} <model-id>"))
        );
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
/// tool rules and `[settings] cross-family`, and `skills` what the skills the agent loads bring in.
pub(crate) fn effective_native_profile(
    profile: &mars_schema::agent::AgentProfile,
    overlay: Option<&crate::config::ComposedOverlay>,
    config: &crate::config::EffectiveProjectConfig,
    skills: &SkillGraph,
) -> mars_schema::agent::AgentProfile {
    let mut effective = profile.clone();
    effective.tools = effective_tools(
        &config.settings.tools,
        &profile.tools,
        overlay.map(|overlay| &overlay.tools),
    );
    effective.cross_family =
        crate::build::policy::effective_cross_family(profile, overlay, config).categories;
    let no_overlay = crate::config::ComposedOverlay::default();
    let overlay = overlay.unwrap_or(&no_overlay);
    if let Some(description) = &overlay.description {
        effective.description = Some(description.clone());
    }
    overlay.apply_lists(&mut effective, &[], |skill| skills.declared(skill));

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
    pub package_instructions: Option<&'a AppendInstructions>,
}

/// One native artifact to lower: the harness, its model field, and the profile as it
/// launches on that model.
pub(crate) struct NativeEmission {
    pub harness: mars_schema::HarnessId,
    pub model: crate::compiler::agents::lower::NativeModel,
    pub profile: mars_schema::agent::AgentProfile,
    pub append_instructions: Option<String>,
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
            append_instructions: resolved.append_instructions,
            effort_moved: resolved.effort_moved,
        }
    }
}

/// The native files planned for one agent, plus any route failures found while deciding them.
pub(crate) struct PlannedEmissions {
    pub emissions: Vec<NativeEmission>,
    pub route_warnings: Vec<RouteWarning>,
}

impl PlannedEmissions {
    pub(crate) fn harnesses(&self) -> Vec<HarnessId> {
        self.emissions.iter().map(|e| e.harness).collect()
    }
}

/// An agent and the files it gets, worked out once per sync for `KeptLoadable`, reconcile,
/// and compile: a second routing pass would warn a second time and could drift.
pub(crate) struct AgentEmissions {
    pub agent: MarsCanonicalAgent,
    pub planned: PlannedEmissions,
}

/// Route each managed Agent in `.mars/agents/` once.
pub(crate) fn plan_agent_emissions(
    scan: &MarsAgentScan,
    policy: &NativeAgentsPolicy,
    harnesses: &[HarnessId],
    config: &EffectiveProjectConfig,
    skills: &SkillGraphs,
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> Vec<AgentEmissions> {
    let agents = resolve_native_agent_profiles(&scan.agents, config, skills);
    agent_emissions(agents, policy, harnesses, model_router)
}

/// Harnesses the plan gives a declared Agent a file in, or `None` when `.mars/agents/` does not
/// hold what is declared: a kept edit, a displaced project Agent.
pub(crate) fn planned_harnesses(
    planned: &[AgentEmissions],
    item: &crate::sync::target::TargetItem,
    content: &str,
) -> Option<Vec<HarnessId>> {
    planned
        .iter()
        .find(|planned| {
            planned.agent.canonical_dest_path == item.dest_path.as_str()
                && planned.agent.raw_content == content
        })
        .map(|same| same.planned.harnesses())
}

/// Harnesses a declared Agent the plan does not cover would get a file in. A route that fails is
/// not reported, because no file is written from it. Skills decide no route, so none are read.
pub(crate) fn route_declared(
    item: &crate::sync::target::TargetItem,
    profile: &mars_schema::agent::AgentProfile,
    policy: &NativeAgentsPolicy,
    harnesses: &[HarnessId],
    config: &EffectiveProjectConfig,
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> Vec<HarnessId> {
    let name = item.id.name.as_str();
    let overlay = config.agents.get(name);
    let profile = &effective_native_profile(profile, overlay, config, &SkillGraph::default());
    let agent = AgentRef {
        name,
        profile,
        overlay,
        package_instructions: item.packages_add.append_instructions.as_ref(),
    };
    qualifying_agent_emissions(agent, policy, harnesses, model_router).harnesses()
}

fn agent_emissions(
    agents: Vec<MarsCanonicalAgent>,
    policy: &NativeAgentsPolicy,
    configured_emit_harnesses: &[mars_schema::HarnessId],
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> Vec<AgentEmissions> {
    agents
        .into_iter()
        .map(|agent| {
            let planned = qualifying_agent_emissions(
                AgentRef {
                    name: &agent.agent_name,
                    profile: &agent.profile,
                    overlay: agent.overlay.as_ref(),
                    package_instructions: agent.package_instructions.as_ref(),
                },
                policy,
                configured_emit_harnesses,
                model_router,
            );
            AgentEmissions { agent, planned }
        })
        .collect()
}

/// Harnesses and native model fields that would receive lowered agent artifacts.
pub(crate) fn qualifying_agent_emissions(
    agent: AgentRef<'_>,
    policy: &NativeAgentsPolicy,
    configured_emit_harnesses: &[mars_schema::HarnessId],
    model_router: &mut NativeModelRoutingRuntime<'_>,
) -> PlannedEmissions {
    let (unconditional, selective) = policy.partition_harnesses(configured_emit_harnesses);
    let list = model_router.model_list(agent.name, agent.profile);
    let mut emissions =
        Vec::with_capacity(unconditional.len() + usize::from(!selective.is_empty()));
    let mut route_warnings = Vec::new();
    for harness in unconditional {
        let (emission, warning) = model_router.resolve_for_harness(agent, &list, harness);
        emissions.push(emission);
        if let Some(warning) = warning {
            route_warnings.push(warning);
        }
    }
    if !selective.is_empty()
        && is_native_route(agent.name, agent.profile.mode.as_ref(), &policy.fanout)
    {
        let (emission, warning) = model_router.resolve_selective(agent, &list, &selective);
        if let Some(emission) = emission {
            emissions.push(emission);
        }
        if let Some(warning) = warning {
            route_warnings.push(warning);
        }
    }
    PlannedEmissions {
        emissions,
        route_warnings,
    }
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
    compiled: &mut NativeCompilation,
    project_losses: &mut ProjectLosses,
    undescribed: &mut BTreeMap<mars_schema::HarnessId, BTreeSet<String>>,
) -> Option<Vec<RecordRef>> {
    use crate::compiler::agents::lower::{AgentSource, InstalledSkills, lower_for_harness};
    use crate::compiler::agents::stamp;
    use crate::compiler::lowering::AgentFormat;
    use crate::surface_ownership;

    let harness_dir = ctx.layout.target(&agent.harness.target_dir());
    let native_agents_dir = harness_dir.join("agents");
    let format = crate::compiler::lowering::lowering(*agent.harness).agent;
    let is_toml = matches!(format, AgentFormat::CodexToml);
    let extension = format.extension();
    let file_name = format!("{}.{extension}", agent.agent_name);
    let native_path = native_agents_dir.join(&file_name);
    let dest_rel = format!("agents/{file_name}");
    let target_dir = &agent.harness.target_dir();

    // An unstamped target agent file adopted in place is left untouched and unowned in the lock.
    if ctx
        .adopted_paths
        .contains(&(target_dir.to_string(), dest_rel.clone()))
    {
        return None;
    }

    let recorded = ctx
        .old_lock
        .installed_checksum_for_output(target_dir, &dest_rel);

    let mut lowered = lower_for_harness(
        *agent.harness,
        AgentSource {
            name: agent.agent_name,
            profile: agent.profile,
            body: agent.body,
            model: agent.model,
            append_instructions: agent.append_instructions,
            installed_skills: Some(InstalledSkills {
                skill_md: &|skill| (ctx.skill_md)(agent.canonical_dest_path, skill, *agent.harness),
                shown_dir: &format!("{target_dir}/skills"),
                root: "the project root",
            }),
        },
    );
    let unstamped = std::mem::take(&mut lowered.bytes);
    lowered.bytes = if is_toml {
        stamp::apply_toml(&unstamped)
    } else {
        stamp::apply_markdown(&unstamped)
    };

    let dest_exists = surface_ownership::target_dest_exists(&native_path);
    let existing_bytes = native_path
        .symlink_metadata()
        .ok()
        .filter(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        .and_then(|_| std::fs::read(&native_path).ok());
    let existing_stamped = existing_bytes
        .as_deref()
        .is_some_and(|bytes| stamp::has_stamp(bytes, is_toml));
    let unchanged = existing_bytes.as_deref() == Some(lowered.bytes.as_slice());
    let checksum = crate::types::ContentHash::from(crate::hash::hash_bytes(&lowered.bytes));
    let actual = existing_bytes
        .as_deref()
        .map(|bytes| crate::types::ContentHash::from(crate::hash::hash_bytes(bytes)));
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
    // A file Mars wrote whose lock record is lost (`.mars/` or `mars.lock` deleted, an
    // interrupted sync) is known by its stamp, or, for one an older Mars wrote before stamping,
    // by its listing in Mars's `info/exclude` block. Without the record a hand edit looks like
    // older output, so only what Mars would write now (with or without the stamp) is replaced
    // as is; anything else is saved first.
    let lost_record = recorded.is_none()
        && dest_exists
        && (existing_stamped || ctx.facts.is_listed(&native_path));
    let action = if lost_record {
        if unchanged {
            TargetAction::Record
        } else if existing_bytes.as_deref() == Some(unstamped.as_slice()) {
            TargetAction::Write
        } else {
            TargetAction::ReplaceEdit
        }
    } else {
        state.action(package_changed, ctx.options.force)
    };
    let keeps_edit = match action {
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
        if let Some(recorded) = recorded {
            compiled.outputs.push(CompiledNativeOutput {
                owner_canonical_dest_path: agent.canonical_dest_path.to_string(),
                target_root: target_dir.to_string(),
                dest_path: dest_rel,
                installed_checksum: recorded.clone(),
            });
        }
        return None;
    }

    // Reported only for a file Mars writes: a preserved user file has no loss to report. A
    // file this run leaves as it was reports it only under `--verbose`.
    let concerns = vec![RecordRef::output(target_dir, &dest_rel)];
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

    let written = if unchanged || ctx.options.dry_run {
        Ok(())
    } else {
        std::fs::create_dir_all(&native_agents_dir)
            .map_err(|error| MarsError::io("create directory", &native_agents_dir, error))
            .and_then(|()| crate::fs::atomic_write(&native_path, &lowered.bytes))
    };
    if let Err(error) = written {
        diag.error_each(
            crate::diagnostic::ItemGroup {
                code: "native-agent-write",
                subject: target_dir,
                describe: crate::target_sync::describe_failed,
            },
            error.to_string(),
        );
        return Some(concerns);
    }
    if !unchanged {
        let change = if dest_exists {
            NativeOutputChange::Updated
        } else {
            NativeOutputChange::Added
        };
        compiled
            .written
            .insert((target_dir.to_string(), dest_rel.clone()), change);
    }
    compiled.outputs.push(CompiledNativeOutput {
        owner_canonical_dest_path: agent.canonical_dest_path.to_string(),
        target_root: target_dir.to_string(),
        dest_path: dest_rel,
        installed_checksum: checksum,
    });
    Some(concerns)
}

pub(crate) fn model_aliases_for_native_agents(resolved: &crate::sync::ResolvedState) -> Aliases {
    Aliases::new(
        crate::models::dependency_aliases(&resolved.graph, &resolved.loaded.effective),
        Some(&resolved.loaded.effective.project.models),
    )
}

/// The model a copy of the launch carries on `harness`: what the launch runs, or none when the
/// agent sets none and the harness picks. `None` when the file cannot name the launch's model: a
/// harness that proves its models with a listing needs the evidence, and OpenCode skips a file
/// whose model is not `provider/model`.
fn copy_model(
    harness: mars_schema::HarnessId,
    routing: &mars_schema::launch_bundle::Routing,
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

/// Reconcile native harness agents, then compile from the pre-planned emissions.
pub(crate) fn run_native_agent_post_sync_lifecycle(
    reconcile_ctx: &NativeAgentReconcileCtx<'_>,
    scan: &MarsAgentScan,
    emitting: &[AgentEmissions],
    compile_ctx: &NativeAgentCompileCtx<'_>,
    model_router: &NativeModelRoutingRuntime<'_>,
    diag: &mut DiagnosticCollector,
) -> (NativeCompilation, NativeRemovals) {
    let desired = desired_native_agent_outputs(
        emitting,
        &scan.failed_canonical_paths,
        reconcile_ctx.old_lock,
        compile_ctx,
    );
    // `--diff` reports what a real sync would do to the files, as the real sync does.
    let mut muted = DiagnosticCollector::new();
    let reports = !compile_ctx.options.dry_run || compile_ctx.options.preview_warnings;
    let removed_native_outputs = reconcile_native_agent_surfaces(
        reconcile_ctx,
        &desired,
        if reports { &mut *diag } else { &mut muted },
    );
    let compiled = compile_native_agents(compile_ctx, emitting, model_router, diag);
    (compiled, removed_native_outputs)
}

/// Each installed agent's name and effective tool rules, for `mars validate`.
pub(crate) fn installed_agent_tools(
    mars_dir: &Path,
    config: &crate::config::EffectiveProjectConfig,
    diag: &mut DiagnosticCollector,
) -> Vec<(String, mars_schema::tool_policy::EffectiveToolPolicy)> {
    let scan = scan_mars_agents(
        crate::sync::apply::files_in(&mars_dir.join("agents")),
        |_| true,
        diag,
    );
    let mut agents: Vec<_> =
        resolve_native_agent_profiles(&scan.agents, config, &SkillGraphs::default())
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
    skills: &SkillGraphs,
) -> Vec<MarsCanonicalAgent> {
    mars_agents
        .iter()
        .map(|agent| {
            let overlay = config.agents.get(&agent.agent_name);
            let profile = effective_native_profile(
                &agent.profile,
                overlay,
                config,
                skills.settling(agent.machine_local),
            );
            MarsCanonicalAgent {
                agent_name: agent.agent_name.clone(),
                canonical_dest_path: agent.canonical_dest_path.clone(),
                raw_content: agent.raw_content.clone(),
                profile,
                overlay: overlay.cloned(),
                package_instructions: agent.package_instructions.clone(),
                machine_local: agent.machine_local,
                body: agent.body.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
