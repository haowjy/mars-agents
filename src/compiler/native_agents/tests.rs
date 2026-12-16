use super::*;
use crate::diagnostic::DiagnosticCollector;
use crate::harness::host::{
    CapabilityCollectionOptions, CapabilitySession, ExecutableResolver, ExecutableState,
};
use crate::lock::{LockFile, LockedItemV2, OutputRecord};
use crate::models::ModelSpec;
use crate::models::{ModelAlias, ModelsCache};
use indexmap::IndexMap;
use mars_schema::HarnessId;
use mars_schema::agent::EffortRequest;
use mars_schema::item::ItemKind;
use tempfile::TempDir;

fn empty_models_cache() -> ModelsCache {
    ModelsCache::default()
}

struct MissingResolver;

impl ExecutableResolver for MissingResolver {
    fn resolve(&self, _binary: &str) -> ExecutableState {
        ExecutableState::Missing
    }
}

fn test_router<'a>(
    aliases: &'a IndexMap<String, ModelAlias>,
    cache: &'a ModelsCache,
) -> NativeModelRoutingRuntime<'a> {
    let session = CapabilitySession::collect_with_resolver(
        &CapabilityCollectionOptions {
            offline: true,
            probe_refresh: crate::models::probes::ProbeRefreshMode::Skip,
            ..Default::default()
        },
        &MissingResolver,
    );
    NativeModelRoutingRuntime::with_session(
        aliases,
        cache,
        crate::config::EffectiveProjectConfig::default(),
        session,
    )
}

fn lock_with_target_outputs(targets: &[&str], dest: &str, checksum: &str) -> LockFile {
    let mut lock = LockFile::empty();
    let mut outputs: Vec<OutputRecord> = vec![OutputRecord::installed(
        ".mars".to_string(),
        dest.into(),
        checksum.into(),
    )];
    outputs.extend(targets.iter().map(|target| {
        OutputRecord::installed((*target).to_string(), dest.into(), checksum.into())
    }));
    lock.items.insert(
        "agent/coder".to_string(),
        LockedItemV2 {
            source: "test".into(),
            kind: ItemKind::Agent,
            version: None,
            source_checksum: "sha256:src".into(),
            source_path: None,
            outputs,
        },
    );
    lock
}

fn parse_mars_agent(content: &str, stem: &str) -> MarsCanonicalAgent {
    let reading = mars_schema::agent::read(content);
    let (profile, body) = (reading.fields.unwrap(), reading.body.unwrap());
    let agent_name = profile.name.clone().unwrap_or_else(|| stem.to_string());
    MarsCanonicalAgent {
        agent_name,
        canonical_dest_path: format!("agents/{stem}.md"),
        profile,
        overlay: None,
        body,
    }
}

#[test]
fn pending_deletion_does_not_authorize_native_agent_overwrite() {
    let dir = TempDir::new().unwrap();
    let native_path = dir.path().join(".claude/agents/coder.md");
    std::fs::create_dir_all(native_path.parent().unwrap()).unwrap();
    std::fs::write(&native_path, "# User replacement\n").unwrap();

    let agent = parse_mars_agent("---\nname: coder\n---\n# Mars agent\n", "coder");
    let mut lock = lock_with_target_outputs(&[".claude"], "agents/coder.md", "sha256:old");
    lock.items
        .get_mut("agent/coder")
        .unwrap()
        .outputs
        .iter_mut()
        .find(|output| output.target_root == ".claude")
        .unwrap()
        .mark_pending_deletion();

    let models_cache = empty_models_cache();
    let aliases = IndexMap::new();
    let mut router = test_router(&aliases, &models_cache);
    let mut diag = DiagnosticCollector::new();
    let mut effective = crate::config::EffectiveProjectConfig::default();
    effective.settings.targets = Some(vec![".claude".to_string()]);
    let policy = crate::compiler::native_agents_policy(&effective, None, &mut diag);
    let agents = [agent];
    let emitting = agent_emissions(&agents, &policy, &[HarnessId::Claude], &mut router);
    let (records, _) = compile_native_agents(
        &NativeAgentCompileCtx {
            layout: &crate::layout::Layout::project(dir.path()),
            old_lock: &lock,
            configured_emit_harnesses: &[HarnessId::Claude],
            changed_canonical: &HashSet::new(),
            adopted_paths: &HashSet::new(),
            facts: &crate::sync::machine_local::Facts::default(),
            project_targets: &BTreeSet::from([".claude".to_string()]),
            saves: &crate::conflict_saves::ConflictSaves::new(
                &crate::layout::Layout::project(dir.path()),
                false,
            ),
            options: NativeAgentSurfaceCompileOptions {
                force: false,
                dry_run: false,
                preview_warnings: false,
            },
        },
        &emitting,
        &mut router,
        &mut diag,
    );

    assert!(records.is_empty());
    assert_eq!(
        std::fs::read_to_string(native_path).unwrap(),
        "# User replacement\n"
    );
    let diagnostics = diag.drain();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "target-unmanaged-collision")
    );
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != "target-divergent"),
        "a tombstone has no installed claim to diverge from"
    );
}

fn pinned_alias_with_harness(
    model: &str,
    harness: &str,
    default_effort: Option<&str>,
) -> ModelAlias {
    ModelAlias {
        harness: Some(harness.to_string()),
        description: None,
        prompting: None,
        note: None,
        default_effort: default_effort.map(|effort| EffortRequest::parse(effort).unwrap()),
        autocompact: None,
        autocompact_pct: None,
        spec: ModelSpec::Pinned {
            model: model.to_string(),
            provider: None,
        },
    }
}

fn compile_emit_all_with_overlays(
    dir: &Path,
    configured_harnesses: &[HarnessId],
    agents: &[MarsCanonicalAgent],
    aliases: &IndexMap<String, ModelAlias>,
    overlays: &IndexMap<String, crate::config::ComposedOverlay>,
) -> Vec<CompiledNativeOutput> {
    let mut effective = crate::config::EffectiveProjectConfig::default();
    effective.settings.targets = Some(
        configured_harnesses
            .iter()
            .map(|harness| harness.target_dir())
            .collect(),
    );
    let mut diag = DiagnosticCollector::new();
    let policy = crate::compiler::native_agents_policy(&effective, None, &mut diag);
    compile_with_policy(
        dir,
        configured_harnesses,
        agents,
        aliases,
        overlays,
        &policy,
    )
}

fn compile_with_policy(
    dir: &Path,
    configured_harnesses: &[HarnessId],
    agents: &[MarsCanonicalAgent],
    aliases: &IndexMap<String, ModelAlias>,
    overlays: &IndexMap<String, crate::config::ComposedOverlay>,
    policy: &NativeAgentsPolicy,
) -> Vec<CompiledNativeOutput> {
    let mut diag = DiagnosticCollector::new();
    let models_cache = empty_models_cache();
    let layout = crate::layout::Layout::project(dir);
    let project_targets: BTreeSet<String> = configured_harnesses
        .iter()
        .map(|h| h.target_dir())
        .collect();
    let facts = crate::sync::machine_local::Facts::default();
    let adopted_paths = HashSet::new();
    let ctx = NativeAgentCompileCtx {
        layout: &layout,
        old_lock: &LockFile::empty(),
        configured_emit_harnesses: configured_harnesses,
        changed_canonical: &HashSet::new(),
        adopted_paths: &adopted_paths,
        facts: &facts,
        project_targets: &project_targets,
        saves: &crate::conflict_saves::ConflictSaves::new(&layout, false),
        options: NativeAgentSurfaceCompileOptions {
            force: false,
            dry_run: false,
            preview_warnings: false,
        },
    };
    // Mirror the lifecycle: resolve overlays before compile (compile no longer merges).
    let resolved = resolve_native_agent_profiles(
        agents,
        &crate::config::EffectiveProjectConfig {
            agents: overlays.clone(),
            ..Default::default()
        },
    );
    let mut router = test_router(aliases, &models_cache);
    let emitting = agent_emissions(
        &resolved,
        policy,
        ctx.configured_emit_harnesses,
        &mut router,
    );
    compile_native_agents(&ctx, &emitting, &mut router, &mut diag).0
}

/// A plugin-hosted harness (`agy`) keeps native agents unless Meridian delivers them,
/// whatever `agent_emission` says.
#[test]
fn native_agents_under_meridian_go_only_to_plugin_hosted_harnesses() {
    let agent = parse_mars_agent("---\nname: worker\n---\n# Worker\n", "worker");
    let emitted = |emission: crate::config::AgentEmission| {
        let dir = TempDir::new().unwrap();
        let mut effective = crate::config::EffectiveProjectConfig::default();
        effective.settings.targets = Some(vec![".claude".to_string(), ".agy".to_string()]);
        effective.settings.agent_emission = Some(emission);
        let mut diag = DiagnosticCollector::new();
        let policy = crate::compiler::native_agents_policy(
            &effective,
            Some(&crate::types::MeridianManaged::default()),
            &mut diag,
        );
        compile_with_policy(
            dir.path(),
            &[HarnessId::Claude, HarnessId::Agy],
            std::slice::from_ref(&agent),
            &IndexMap::new(),
            &IndexMap::new(),
            &policy,
        )
        .len()
    };
    assert_eq!(emitted(crate::config::AgentEmission::Auto), 1);
    assert_eq!(emitted(crate::config::AgentEmission::Never), 1);
    assert_eq!(emitted(crate::config::AgentEmission::Always), 2);
}

#[test]
fn emit_all_consumes_overlay_description_and_tools_disallowed() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join(".claude/agents")).unwrap();

    let mut aliases = IndexMap::new();
    aliases.insert(
        "opus".to_string(),
        pinned_alias_with_harness("claude-opus-4-6", "claude", None),
    );

    let agent = parse_mars_agent(
        "---\nname: worker\ndescription: Profile desc\nmodel: opus\ntools:\n  '*': deny\n  Bash: allow\n---\n# Worker\n",
        "worker",
    );
    let mut overlays: IndexMap<String, crate::config::ComposedOverlay> = IndexMap::new();
    overlays.insert(
        "worker".to_string(),
        crate::config::ComposedOverlay {
            description: Some("Overlay description".to_string()),
            tools: toml::from_str("Write = 'deny'").unwrap(),
            ..Default::default()
        },
    );

    let records = compile_emit_all_with_overlays(
        dir.path(),
        &[HarnessId::Claude],
        std::slice::from_ref(&agent),
        &aliases,
        &overlays,
    );
    assert_eq!(records.len(), 1);
    let native = std::fs::read_to_string(dir.path().join(".claude/agents/worker.md")).unwrap();
    assert!(
        native.contains("description: Overlay description"),
        "overlay.description must replace profile description: {native}"
    );
    assert!(
        native.contains("disallowedTools:") && native.contains("Write"),
        "overlay tool rules must appear in lowered output: {native}"
    );
    assert!(
        !native.contains("Profile desc"),
        "profile description must be replaced: {native}"
    );
}

#[test]
fn an_agent_with_no_default_names_no_model_in_every_native_copy() {
    let profile = mars_schema::agent::read(
        "---\nname: a\nmodel-policies:\n  - {match: {alias: sonnet}}\n---\nbody\n",
    )
    .fields
    .unwrap();
    let aliases = IndexMap::from([(
        "sonnet".to_string(),
        pinned_alias_with_harness("claude-sonnet-4-6", "claude", None),
    )]);
    let cache = empty_models_cache();
    let mut router = test_router(&aliases, &cache);
    let agent = AgentRef {
        name: "a",
        profile: &profile,
        overlay: None,
    };
    let list = router.model_list(agent.name, agent.profile);
    // Spawn leaves the model to the harness, so neither kind of copy takes the backup's.
    assert!(matches!(
        router
            .resolve_for_harness(agent, &list, HarnessId::Claude)
            .model,
        crate::compiler::agents::lower::NativeModel::Clear
    ));
    let selective = router
        .resolve_selective(agent, &list, &[HarnessId::Claude])
        .unwrap();
    assert!(matches!(
        selective.model,
        crate::compiler::agents::lower::NativeModel::Clear
    ));
}
