//! Preview lossiness diagnostics for source-tree agents/skills without running sync.
//!
//! `mars check` and `mars init` call this after validation/scaffolding to surface
//! field-loss warnings using the same staging, variant projection, and native
//! emission policy as the sync pipeline.
//!
//! Config lens: **publish / consumer view** — `mars.toml` only, with
//! `mars.local.toml` ignored. This matches `mars check` dependency resolution
//! (`resolve::PublishLens`), which strips local dev overrides
//! so validation reflects what downstream consumers see.

use std::collections::HashMap;
use std::path::Path;

use crate::compiler::agents::lower::lower_for_harness_with_model;
use crate::compiler::lossiness;
use crate::compiler::native_agents::{
    AgentRef, NativeEmission, NativeModelRoutingRuntime, qualifying_agent_emissions,
};
use crate::compiler::native_agents_policy;
use crate::compiler::skills::graph::SkillGraph;
use crate::compiler::skills::kept_loadable::KeptLoadable;
use crate::compiler::variants;
use crate::config::Settings;
use crate::config::targets::configured_emit_harnesses;
use crate::diagnostic::{Diagnostic, DiagnosticCollector, LossinessMode};
use crate::error::MarsError;
use crate::models::{Aliases, ModelsCache};
use crate::resolve::PublishLens;
use mars_schema::HarnessId;

/// Native harness variant keys for skill projection on configured managed targets.
fn native_skill_harness_keys(settings: &Settings) -> Vec<String> {
    let mut keys = Vec::new();
    for target in crate::config::targets::managed_targets(settings) {
        if let Some(key) = crate::target::spec(&target).and_then(|spec| spec.skill_variant_key()) {
            keys.push(key.to_string());
        }
    }
    keys
}

/// Lower an already prepared package without rediscovering or restaging it.
pub fn collect_prepared_source_lossiness_diagnostics(
    lens: &PublishLens,
    prepared: &mars_schema::prepare::Prepared,
    authored_root: &Path,
    mode: LossinessMode,
    rerun_verbose: &'static str,
) -> Result<Vec<Diagnostic>, MarsError> {
    let settings = &lens.effective.project.settings;
    let native_skill_keys = native_skill_harness_keys(settings);
    let configured_harnesses = configured_emit_harnesses(settings);
    if native_skill_keys.is_empty() && configured_harnesses.is_empty() {
        return Ok(Vec::new());
    }

    let mut diag = DiagnosticCollector::with_lossiness_mode(mode).rerun_verbose_with(rerun_verbose);
    let mut codex_emitted = false;
    let policy = native_agents_policy(&lens.effective.project, None, &mut diag);
    let models_cache = ModelsCache::default();
    // The package's own aliases are what its consumers get as the packages'.
    let own = lens
        .manifest
        .as_ref()
        .map(|manifest| manifest.models.clone())
        .unwrap_or_default();
    let aliases = Aliases {
        merged: own.clone(),
        dependency: own,
    };
    let mut layers = mars_schema::config_layers::ConfigLayers::default();
    layers.push(
        None,
        None,
        settings.model_policies.as_deref(),
        &indexmap::IndexMap::new(),
        &indexmap::IndexMap::new(),
    );
    let mut model_router = NativeModelRoutingRuntime::collect(
        &aliases,
        &models_cache,
        crate::config::EffectiveProjectConfig {
            settings: settings.clone(),
            layers,
            ..Default::default()
        },
    );

    let mut preview_agents: HashMap<String, (String, Vec<NativeEmission>)> = HashMap::new();
    for definition in &prepared.definitions {
        if definition.kind != mars_schema::item::DefinitionKind::Agent {
            continue;
        }
        let content = String::from_utf8_lossy(&definition.normalized_bytes);
        let Ok(mars_schema::read::Valid {
            fields: profile,
            body,
            ..
        }) = mars_schema::agent::read(&content).into_valid()
        else {
            continue;
        };
        let emissions = qualifying_agent_emissions(
            AgentRef {
                name: &definition.slug,
                profile: &profile,
                overlay: None,
                package_instructions: None,
            },
            &policy,
            &configured_harnesses,
            &mut model_router,
        )
        .emissions;
        preview_agents.insert(definition.slug.clone(), (body, emissions));
    }

    let contents = |kind: mars_schema::item::DefinitionKind| {
        prepared
            .definitions
            .iter()
            .filter(move |definition| definition.kind == kind)
            .map(|definition| {
                let content = String::from_utf8_lossy(&definition.normalized_bytes).into_owned();
                (definition.slug.clone(), content)
            })
    };
    let kept_loadable = KeptLoadable::for_package(
        &SkillGraph::new(
            contents(mars_schema::item::DefinitionKind::Skill)
                .map(|(name, content)| (name, content, false)),
        ),
        contents(mars_schema::item::DefinitionKind::Agent)
            .filter_map(|(name, content)| Some((name, mars_schema::agent::read(&content).fields?))),
        &configured_harnesses,
        |name| {
            preview_agents
                .get(name)
                .map(|(_, emissions)| emissions.iter().map(|emission| emission.harness).collect())
                .unwrap_or_default()
        },
    );
    kept_loadable.report(&mut diag);

    for definition in &prepared.definitions {
        match definition.kind {
            mars_schema::item::DefinitionKind::Agent => {
                if let Some((body, emissions)) = preview_agents.get(&definition.slug) {
                    codex_emitted |= collect_agent_emissions_lossiness(
                        &definition.slug,
                        body,
                        emissions,
                        &mut diag,
                    );
                }
            }
            mars_schema::item::DefinitionKind::Skill => {
                let content = String::from_utf8_lossy(&definition.normalized_bytes);
                let source_path = authored_root.join(&definition.source_path);
                let skill_dir = source_path.parent().unwrap_or(authored_root);
                variants::validate_skill_variants(skill_dir, &definition.slug, &mut diag);
                for harness_key in &native_skill_keys {
                    let kept_loadable = mars_schema::harness::parse(harness_key)
                        .is_some_and(|harness| kept_loadable.keeps(&definition.slug, harness));
                    variants::emit_prepared_skill_lossiness_for_harness(
                        skill_dir,
                        &content,
                        harness_key,
                        kept_loadable,
                        &definition.slug,
                        &mut diag,
                    )?;
                }
            }
        }
    }

    // As in sync: the project's network settings reach no native Codex file.
    if codex_emitted {
        lossiness::record_project_network_loss(&settings.network_keys(), "Codex", &[], &mut diag);
    }
    Ok(diag.drain())
}

fn collect_agent_emissions_lossiness(
    agent_name: &str,
    body: &str,
    emissions: &[NativeEmission],
    diag: &mut DiagnosticCollector,
) -> bool {
    let mut codex_emitted = false;
    for NativeEmission {
        harness,
        model,
        profile,
        effort_moved,
        ..
    } in emissions
    {
        codex_emitted |= *harness == HarnessId::Codex;
        let lowered = lower_for_harness_with_model(*harness, agent_name, profile, body, model);
        diag.record_lossy_fields("agent", agent_name, &lowered.lossy_fields, &[]);
        if let Some(moved) = effort_moved {
            diag.record_effort_move(agent_name, harness.as_str(), moved, &[]);
        }
    }
    codex_emitted
}
