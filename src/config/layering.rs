use indexmap::IndexMap;

use super::targets::{LinkSource, TargetOrigin, TargetSource};

use super::{AgentOverlay, Config, LocalConfig, LocalSettings, Settings, SkillOverlay};
use mars_schema::alias::overlay_aliases;
use mars_schema::model_policy::{ModelEntry, ModelsItem};
use mars_schema::permission_set::compose_permission_sets;
use mars_schema::tool_rule_map::ToolRuleMap;

pub fn overlay_agent_overlays(
    base: &IndexMap<String, AgentOverlay>,
    higher_overlays: &IndexMap<String, AgentOverlay>,
) -> IndexMap<String, AgentOverlay> {
    let mut merged = base.clone();
    for (name, higher) in higher_overlays {
        let overlay = match base.get(name) {
            Some(lower) => compose_agent_overlay(lower, higher),
            None => higher.clone(),
        };
        merged.insert(name.clone(), overlay);
    }
    merged
}

pub fn overlay_skill_overlays(
    base: &IndexMap<String, SkillOverlay>,
    local: &IndexMap<String, SkillOverlay>,
) -> IndexMap<String, SkillOverlay> {
    let mut merged = base.clone();
    for (name, higher) in local {
        let overlay = match base.get(name) {
            Some(lower) => compose_skill_overlay(lower, higher),
            None => higher.clone(),
        };
        merged.insert(name.clone(), overlay);
    }
    merged
}

/// The agent's overlay from two layers, field by field: a field the higher layer leaves unset
/// stays what the lower one set. Host sets and tool rules compose by their own rules, and the
/// model fields by [`compose_models`].
fn compose_agent_overlay(lower: &AgentOverlay, higher: &AgentOverlay) -> AgentOverlay {
    let (model, models) = compose_models(lower, higher);
    AgentOverlay {
        description: higher
            .description
            .clone()
            .or_else(|| lower.description.clone()),
        model,
        models,
        harness: higher.harness.clone().or_else(|| lower.harness.clone()),
        effort: higher.effort.or(lower.effort),
        approval: higher.approval.clone().or_else(|| lower.approval.clone()),
        sandbox: higher.sandbox.clone().or_else(|| lower.sandbox.clone()),
        network: higher.network.clone().or_else(|| lower.network.clone()),
        network_allow: compose_permission_sets(&lower.network_allow, &higher.network_allow),
        network_deny: compose_permission_sets(&lower.network_deny, &higher.network_deny),
        model_invocable: higher.model_invocable.or(lower.model_invocable),
        user_invocable: higher.user_invocable.or(lower.user_invocable),
        tools: ToolRuleMap::merge_by_key(&lower.tools, &higher.tools),
        model_policies: higher
            .model_policies
            .clone()
            .or_else(|| lower.model_policies.clone()),
    }
}

/// `(model, models)` of two layers applied lowest first. A layer's `models` replaces the list
/// below it, or is spliced around it at `...`, so the pair stays one layer's worth: a `models`
/// whose own `...` stands for the profile's list. Only `model` over `model` stays `model`, which
/// replaces the profile's own default.
fn compose_models(
    lower: &AgentOverlay,
    higher: &AgentOverlay,
) -> (Option<String>, Option<Vec<ModelsItem>>) {
    let entry = |model: &str| {
        ModelsItem::Entry(ModelEntry {
            model: model.to_string(),
            ..ModelEntry::default()
        })
    };
    let named = |items: &[ModelsItem]| {
        items
            .iter()
            .filter_map(|item| match item {
                ModelsItem::Entry(entry) => Some(entry.model.clone()),
                ModelsItem::Rest => None,
            })
            .collect::<Vec<_>>()
    };
    // What the higher layer's `...` stands for: the lower layer's list, if it set one.
    let below = match (&lower.models, &lower.model) {
        (Some(items), _) => Some(items.clone()),
        (None, Some(model)) => Some(vec![entry(model), ModelsItem::Rest]),
        (None, None) => None,
    };
    let higher_line = match (&higher.models, &higher.model) {
        (Some(items), _) => Some(items.clone()),
        (None, Some(model)) => Some(vec![entry(model), ModelsItem::Rest]),
        (None, None) => None,
    };
    let Some(line) = higher_line else {
        return (lower.model.clone(), lower.models.clone());
    };
    let Some(below) = below else {
        return (higher.model.clone(), higher.models.clone());
    };
    if higher.models.is_none() && lower.models.is_none() {
        return (higher.model.clone(), None);
    }
    let names = named(&line);
    let splices = line.contains(&ModelsItem::Rest);
    let mut composed = Vec::new();
    for item in line {
        match item {
            // A model both layers name keeps what the lower layer said about it where the higher
            // says nothing, as for any rule.
            ModelsItem::Entry(mut entry) if splices => {
                if let Some(ModelsItem::Entry(lower_entry)) = below.iter().find(
                    |item| matches!(item, ModelsItem::Entry(lower) if lower.model == entry.model),
                ) {
                    fill_unset(&mut entry, lower_entry);
                }
                composed.push(ModelsItem::Entry(entry));
            }
            ModelsItem::Rest => {
                for lower_item in &below {
                    match lower_item {
                        ModelsItem::Entry(lower_entry) if names.contains(&lower_entry.model) => {}
                        other => composed.push(other.clone()),
                    }
                }
            }
            entry => composed.push(entry),
        }
    }
    (None, Some(composed))
}

fn fill_unset(entry: &mut ModelEntry, lower: &ModelEntry) {
    let overrides = &mut entry.overrides;
    entry.when = entry.when.take().or_else(|| lower.when.clone());
    overrides.effort = overrides
        .effort
        .take()
        .or_else(|| lower.overrides.effort.clone());
    overrides.sandbox = overrides
        .sandbox
        .take()
        .or_else(|| lower.overrides.sandbox.clone());
    overrides.approval = overrides
        .approval
        .take()
        .or_else(|| lower.overrides.approval.clone());
    overrides.network = overrides
        .network
        .take()
        .or_else(|| lower.overrides.network.clone());
}

fn compose_skill_overlay(_lower: &SkillOverlay, higher: &SkillOverlay) -> SkillOverlay {
    higher.clone()
}

/// Everything the three config files contribute, composed bottom to top:
/// user `config.toml` < `mars.toml` < `mars.local.toml`.
pub(super) struct ComposedLayers {
    pub settings: Settings,
    pub target_source: TargetSource,
    pub models: IndexMap<String, crate::models::ModelAlias>,
    pub agents: IndexMap<String, AgentOverlay>,
    pub skills: IndexMap<String, SkillOverlay>,
}

pub(super) fn compose_layers(
    config: &Config,
    local: &LocalConfig,
    user: &LocalConfig,
) -> ComposedLayers {
    let (settings, target_source) = [
        &user.settings,
        &LocalSettings::from(&config.settings),
        &local.settings,
    ]
    .into_iter()
    .fold(
        (Settings::default(), TargetSource::default()),
        |(settings, _), layer| layer.overlay_settings(&settings),
    );
    // The fold's target source is only right for its last step, which sees the project's targets as the base.
    ComposedLayers {
        settings,
        target_source,
        models: overlay_aliases(
            &overlay_aliases(&user.models, &config.models),
            &local.models,
        ),
        agents: overlay_agent_overlays(
            &overlay_agent_overlays(&user.agents, &config.agents),
            &local.agents,
        ),
        skills: overlay_skill_overlays(
            &overlay_skill_overlays(&user.skills, &config.skills),
            &local.skills,
        ),
    }
}

impl From<&Settings> for LocalSettings {
    /// A project's `[settings]` as a layer: every field it sets, no more.
    fn from(project: &Settings) -> Self {
        let Settings {
            managed_root,
            targets,
            models_cache_ttl_hours,
            min_mars_version,
            default_harness,
            default_model,
            default_network,
            network_allow,
            network_deny,
            tools,
            harness_order,
            provider_order,
            catalog_providers,
            agent_emission,
            meridian,
            model_policies,
        } = project.clone();
        LocalSettings {
            managed_root,
            targets,
            models_cache_ttl_hours,
            min_mars_version,
            default_harness,
            default_model,
            default_network,
            network_allow: Some(network_allow),
            network_deny: Some(network_deny),
            tools: Some(tools),
            harness_order,
            provider_order,
            catalog_providers,
            agent_emission,
            meridian,
            model_policies,
        }
    }
}

impl LocalSettings {
    pub(crate) fn is_empty(&self) -> bool {
        self.managed_root.is_none()
            && self.targets.is_none()
            && self.models_cache_ttl_hours.is_none()
            && self.min_mars_version.is_none()
            && self.default_harness.is_none()
            && self.default_model.is_none()
            && self.default_network.is_none()
            && self.network_allow.is_none()
            && self.network_deny.is_none()
            && self.tools.is_none()
            && self.harness_order.is_none()
            && self.provider_order.is_none()
            && self.catalog_providers.is_none()
            && self.agent_emission.is_none()
            && self.meridian.is_empty()
            && self.model_policies.is_none()
    }

    pub(crate) fn overlay_settings(&self, base: &Settings) -> (Settings, TargetSource) {
        let mut merged = base.clone();
        let field = crate::config::targets::effective_links(base).source;
        let mut target_source = TargetSource {
            field,
            origin: if field == LinkSource::None {
                TargetOrigin::Unset
            } else {
                TargetOrigin::Project
            },
            path: None,
        };

        // A layer's `targets` adds to the layers below it: `mars link --local .agy` must not stop
        // the machine syncing the project's `.claude`. An empty list adds nothing; with no list
        // below it, it says there are none on purpose. The layer is the source when it adds or
        // says that.
        if let Some(value) = &self.targets {
            let stated_none = value.is_empty() && merged.targets.is_none();
            let all = merged.targets.get_or_insert_with(Vec::new);
            let before = all.len();
            for target in value {
                if !all.contains(target) {
                    all.push(target.clone());
                }
            }
            if all.len() > before || stated_none {
                target_source.field = LinkSource::Targets;
                target_source.origin = TargetOrigin::Local;
            }
        }
        if let Some(value) = self.models_cache_ttl_hours {
            merged.models_cache_ttl_hours = Some(value);
        }
        if let Some(value) = &self.min_mars_version {
            merged.min_mars_version = Some(value.clone());
        }
        if let Some(value) = &self.default_harness {
            merged.default_harness = Some(value.clone());
        }
        if let Some(value) = &self.default_model {
            merged.default_model = Some(value.clone());
        }
        if let Some(value) = &self.default_network {
            merged.default_network = Some(value.clone());
        }
        if let Some(value) = &self.network_allow {
            merged.network_allow = compose_permission_sets(&merged.network_allow, value);
        }
        if let Some(value) = &self.network_deny {
            merged.network_deny = compose_permission_sets(&merged.network_deny, value);
        }
        if let Some(value) = &self.tools {
            merged.tools = ToolRuleMap::merge_by_key(&merged.tools, value);
        }
        if let Some(value) = &self.harness_order {
            merged.harness_order = Some(value.clone());
        }
        if let Some(value) = &self.provider_order {
            merged.provider_order = Some(value.clone());
        }
        if let Some(value) = &self.catalog_providers {
            merged.catalog_providers = Some(value.clone());
        }
        if let Some(value) = &self.agent_emission {
            merged.agent_emission = Some(value.clone());
        }
        if let Some(value) = &self.meridian.agent_copy {
            merged.meridian.agent_copy = Some(value.clone());
        }
        if let Some(value) = &self.meridian.fanout {
            merged.meridian.fanout = Some(value.clone());
        }
        if let Some(value) = &self.model_policies {
            merged.model_policies = Some(value.clone());
        }

        (merged, target_source)
    }
}
