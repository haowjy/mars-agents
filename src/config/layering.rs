use indexmap::IndexMap;

use super::targets::{LinkSource, TargetOrigin, TargetSource};

use super::{AgentOverlay, Config, LocalConfig, LocalSettings, Settings, SkillOverlay};
use mars_schema::alias::overlay_aliases;
use mars_schema::model_policy::{ModelEntry, ModelPolicyOverride, ModelPolicyRule, ModelsItem};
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
        model_policies: compose_rules(
            lower.model_policies.as_deref(),
            higher.model_policies.as_deref(),
        ),
    }
}

/// Settings rules from two layers, matched by what they match: the higher layer's rule for a
/// model wins field by field, and rules it doesn't repeat stay, after its own.
fn compose_rules(
    lower: Option<&[ModelPolicyRule]>,
    higher: Option<&[ModelPolicyRule]>,
) -> Option<Vec<ModelPolicyRule>> {
    let (lower, higher) = match (lower, higher) {
        (None, None) => return None,
        (lower, higher) => (lower.unwrap_or_default(), higher.unwrap_or_default()),
    };
    let same = |a: &ModelPolicyRule, b: &ModelPolicyRule| {
        a.match_type == b.match_type && a.match_value == b.match_value
    };
    let mut composed: Vec<ModelPolicyRule> = Vec::new();
    for rule in higher {
        let mut rule = rule.clone();
        if let Some(below) = lower.iter().find(|below| same(below, &rule)) {
            rule.when = rule.when.take().or_else(|| below.when.clone());
            fill_overrides(&mut rule.overrides, &below.overrides);
        }
        composed.push(rule);
    }
    composed.extend(
        lower
            .iter()
            .filter(|below| !higher.iter().any(|rule| same(below, rule)))
            .cloned(),
    );
    Some(composed)
}

/// `(model, models)` of two layers applied lowest first. The pair is one overlay: `model`
/// replaces the default, then `models` replaces the list or splices around it at `...`.
/// A layer that sets both is applied as two steps in that order.
fn compose_models(
    lower: &AgentOverlay,
    higher: &AgentOverlay,
) -> (Option<String>, Option<Vec<ModelsItem>>) {
    if higher.model.is_some() && higher.models.is_some() {
        let (model, models) = compose_models(
            lower,
            &AgentOverlay {
                models: None,
                ..higher.clone()
            },
        );
        let middle = AgentOverlay {
            model,
            models,
            ..AgentOverlay::default()
        };
        return compose_models(
            &middle,
            &AgentOverlay {
                model: None,
                ..higher.clone()
            },
        );
    }
    let lower_entry = |model: &str| {
        lower.models.iter().flatten().find_map(|item| match item {
            ModelsItem::Entry(entry) if entry.model == model => Some(entry),
            _ => None,
        })
    };
    // What the higher layer's entry for `model` is: its own words, and the lower layer's where
    // it says nothing, as for any rule.
    let entry_over_lower = |mut entry: ModelEntry| {
        if let Some(below) = lower_entry(&entry.model) {
            fill_unset(&mut entry, below);
        }
        ModelsItem::Entry(entry)
    };
    if let Some(items) = &higher.models {
        let names: Vec<&str> = items
            .iter()
            .filter_map(|item| match item {
                ModelsItem::Entry(entry) => Some(entry.model.as_str()),
                ModelsItem::Rest => None,
            })
            .collect();
        let mut spliced = false;
        let mut composed = Vec::new();
        for item in items {
            match item {
                ModelsItem::Entry(entry) => composed.push(entry_over_lower(entry.clone())),
                ModelsItem::Rest if spliced => {}
                ModelsItem::Rest => {
                    spliced = true;
                    match &lower.models {
                        Some(below) => composed.extend(below.iter().filter(|item| {
                            !matches!(item, ModelsItem::Entry(entry) if names.contains(&entry.model.as_str()))
                        }).cloned()),
                        None => composed.push(ModelsItem::Rest),
                    }
                }
            }
        }
        // A line without `...` replaces the list below it, `model` included.
        let model = spliced.then(|| lower.model.clone()).flatten();
        return (model, Some(composed));
    }
    let Some(model) = &higher.model else {
        return (lower.model.clone(), lower.models.clone());
    };
    let Some(below) = &lower.models else {
        return (Some(model.clone()), None);
    };
    match below.first() {
        // The line's first entry is its default: the new one takes its place.
        Some(ModelsItem::Entry(_)) => {
            let first = lower_entry(model).cloned().unwrap_or_else(|| ModelEntry {
                model: model.clone(),
                ..ModelEntry::default()
            });
            let rest = below
                .iter()
                .skip(1)
                .filter(|item| !matches!(item, ModelsItem::Entry(entry) if entry.model == *model));
            let composed = std::iter::once(ModelsItem::Entry(first)).chain(rest.cloned());
            (lower.model.clone(), Some(composed.collect()))
        }
        // The line leaves the default alone, so `model` replaces it first and the line applies to
        // what is left. Settings the line gave `model` itself are not kept.
        _ => (
            Some(model.clone()),
            Some(
                below
                    .iter()
                    .filter(
                        |item| !matches!(item, ModelsItem::Entry(entry) if entry.model == *model),
                    )
                    .cloned()
                    .collect(),
            ),
        ),
    }
}

fn fill_unset(entry: &mut ModelEntry, lower: &ModelEntry) {
    entry.when = entry.when.take().or_else(|| lower.when.clone());
    fill_overrides(&mut entry.overrides, &lower.overrides);
}

fn fill_overrides(overrides: &mut ModelPolicyOverride, lower: &ModelPolicyOverride) {
    overrides.effort = overrides.effort.take().or_else(|| lower.effort.clone());
    overrides.sandbox = overrides.sandbox.take().or_else(|| lower.sandbox.clone());
    overrides.approval = overrides.approval.take().or_else(|| lower.approval.clone());
    overrides.network = overrides.network.take().or_else(|| lower.network.clone());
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
