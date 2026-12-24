use std::borrow::Cow;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use super::targets::{LinkSource, TargetOrigin, TargetSource};

use super::{
    AgentOverlay, Config, ConfigFile, DisabledModelSource, EffectiveProjectConfig, ListLayer,
    LocalConfig, LocalSettings, NativeAgentsConfig, Settings, SkillOverlay, UserConfig,
};
use crate::layout::{CONFIG_FILE, LOCAL_CONFIG_FILE};
use crate::models::ModelAlias;
use mars_schema::alias::overlay_aliases;
use mars_schema::append_instructions::AppendInstructions;
use mars_schema::network::{NetworkHost, NetworkPolicy};
use mars_schema::permission_set::PermissionSet;
use mars_schema::permission_set::compose_permission_sets;
use mars_schema::tool_rule_map::ToolRuleMap;

/// An agent's overlay composed across the config files: every field but the model lines, which
/// stay with their file ([`super::ListLayer`]) so nothing can read a merged copy of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComposedOverlay {
    pub description: Option<String>,
    /// Per-file `append_instructions` layers for this agent, lowest layer first.
    pub append_instructions_layers: Vec<(Option<PathBuf>, AppendInstructions)>,
    pub harness: Option<String>,
    pub effort: Option<mars_schema::agent::EffortRequest>,
    pub approval: Option<String>,
    pub sandbox: Option<String>,
    pub network: Option<NetworkPolicy>,
    pub network_allow: PermissionSet<NetworkHost>,
    pub network_deny: PermissionSet<NetworkHost>,
    pub model_invocable: Option<bool>,
    pub user_invocable: Option<bool>,
    pub cross_family: Option<Vec<String>>,
    /// The file whose overlay set `cross_family`.
    pub cross_family_file: Option<PathBuf>,
    pub tools: ToolRuleMap,
}

impl ComposedOverlay {
    /// This overlay with a higher layer's on top, field by field: a field the higher layer leaves
    /// unset stays what the lower one set. Host sets and tool rules compose by their own rules.
    /// `file` is the higher layer's.
    fn under(&self, higher: &AgentOverlay, file: Option<&PathBuf>) -> Self {
        let mut append_instructions_layers = self.append_instructions_layers.clone();
        if let Some(ai) = &higher.append_instructions {
            append_instructions_layers.push((file.cloned(), ai.clone()));
        }
        Self {
            description: higher
                .description
                .clone()
                .or_else(|| self.description.clone()),
            append_instructions_layers,
            harness: higher.harness.clone().or_else(|| self.harness.clone()),
            effort: higher.effort.or(self.effort),
            approval: higher.approval.clone().or_else(|| self.approval.clone()),
            sandbox: higher.sandbox.clone().or_else(|| self.sandbox.clone()),
            network: higher.network.clone().or_else(|| self.network.clone()),
            network_allow: compose_permission_sets(&self.network_allow, &higher.network_allow),
            network_deny: compose_permission_sets(&self.network_deny, &higher.network_deny),
            model_invocable: higher.model_invocable.or(self.model_invocable),
            user_invocable: higher.user_invocable.or(self.user_invocable),
            cross_family: higher
                .cross_family
                .clone()
                .or_else(|| self.cross_family.clone()),
            cross_family_file: match higher.cross_family {
                Some(_) => file.cloned(),
                None => self.cross_family_file.clone(),
            },
            tools: ToolRuleMap::merge_by_key(&self.tools, &higher.tools),
        }
    }
}

impl From<&AgentOverlay> for ComposedOverlay {
    /// One file's overlay alone.
    fn from(overlay: &AgentOverlay) -> Self {
        Self::default().under(overlay, None)
    }
}

/// One config file as a layer of the stack: the file it is, so a value can say which file decided it.
pub(crate) struct Layer<'a> {
    pub tier: ConfigFile,
    pub file: Option<PathBuf>,
    pub settings: Cow<'a, LocalSettings>,
    pub models: &'a IndexMap<String, ModelAlias>,
    pub agents: &'a IndexMap<String, AgentOverlay>,
    pub skills: &'a IndexMap<String, SkillOverlay>,
}

/// The config files, lowest first: user `config.toml` < `mars.toml` < `mars.local.toml`. `root` is
/// the project root; with none, the project's two layers have no file and hold nothing.
pub(crate) fn stack<'a>(
    config: &'a Config,
    local: &'a LocalConfig,
    user: &'a UserConfig,
    root: Option<&Path>,
) -> [Layer<'a>; 3] {
    let local_layer = |tier, file: Option<PathBuf>, local: &'a LocalConfig| Layer {
        tier,
        file,
        settings: Cow::Borrowed(&local.settings),
        models: &local.models,
        agents: &local.agents,
        skills: &local.skills,
    };
    [
        local_layer(
            ConfigFile::User,
            Some(user.path.clone()).filter(|path| !path.as_os_str().is_empty()),
            &user.local,
        ),
        Layer {
            tier: ConfigFile::Project,
            file: root.map(|root| root.join(CONFIG_FILE)),
            settings: Cow::Owned(LocalSettings::from(&config.settings)),
            models: &config.models,
            agents: &config.agents,
            skills: &config.skills,
        },
        local_layer(
            ConfigFile::Local,
            root.map(|root| root.join(LOCAL_CONFIG_FILE)),
            local,
        ),
    ]
}

/// The layers composed bottom to top, once: settings, aliases, each agent's overlay and model
/// lines, skills, and the files that set `default_model` and `cross-family`. A prefix of the
/// stack composes what the layers up to it leave for the ones above. `target_source.path` and `diagnostics` are left for
/// the caller, which knows the project.
pub(crate) fn fold(layers: &[Layer<'_>]) -> EffectiveProjectConfig {
    let mut composed = EffectiveProjectConfig::default();
    for layer in layers {
        composed.files[layer.tier as usize] = layer.file.clone();
        (composed.settings, composed.target_source) =
            layer.settings.overlay_settings(&composed.settings);
        if layer.settings.default_model.is_some() && layer.file.is_some() {
            composed.default_model_file = layer.file.clone();
        }
        if layer.settings.cross_family.is_some() && layer.file.is_some() {
            composed.cross_family_file = layer.file.clone();
        }
        if layer.settings.model_policies.is_some() && layer.file.is_some() {
            composed.model_policies_file = layer.file.clone();
        }
        for entry in &layer.settings.disabled_models {
            composed.disabled_model_sources.push(DisabledModelSource {
                entry: entry.clone(),
                tier: layer.tier,
                file: layer.file.clone(),
            });
        }
        if layer.settings.agent_emission.is_some() {
            composed
                .agent_emission_sources
                .push((layer.tier, layer.file.clone()));
        }
        if layer.settings.meridian.agent_copy.is_some() {
            composed
                .agent_copy_sources
                .push((layer.tier, layer.file.clone()));
        }
        composed.models = overlay_aliases(&composed.models, layer.models);
        for (name, alias) in layer.models {
            if let Some(ai) = &alias.append_instructions {
                composed
                    .alias_instruction_layers
                    .entry(name.clone())
                    .or_default()
                    .push((layer.file.clone(), ai.clone()));
            }
        }
        for (name, overlay) in layer.agents {
            let entry = composed.agents.entry(name.clone()).or_default();
            *entry = entry.under(overlay, layer.file.as_ref());
            if let Some(list) = ListLayer::of(layer.tier, layer.file.clone(), overlay) {
                composed
                    .agent_list_layers
                    .entry(name.clone())
                    .or_default()
                    .push(list);
            }
        }
        // A skill overlay replaces the one below it whole.
        for (name, overlay) in layer.skills {
            composed.skills.insert(name.clone(), overlay.clone());
        }
    }
    composed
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
            native_agents,
            agent_emission,
            meridian,
            model_policies,
            cross_family,
            disabled_models,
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
            native_agents,
            agent_emission,
            meridian,
            model_policies,
            cross_family,
            disabled_models,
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
            && self.native_agents.is_none()
            && self.agent_emission.is_none()
            && self.meridian.is_empty()
            && self.model_policies.is_none()
            && self.cross_family.is_none()
            && self.disabled_models.is_empty()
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
        if let Some(value) = &self.native_agents {
            let target = merged
                .native_agents
                .get_or_insert_with(NativeAgentsConfig::default);
            if let Some(harnesses) = &value.harnesses {
                target.harnesses = Some(harnesses.clone());
            }
            if let Some(every_agent) = value.every_agent {
                target.every_agent = Some(every_agent);
            }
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
        if let Some(value) = &self.cross_family {
            merged.cross_family = Some(value.clone());
        }
        for entry in &self.disabled_models {
            if !merged.disabled_models.contains(entry) {
                merged.disabled_models.push(entry.clone());
            }
        }

        (merged, target_source)
    }
}
