//! What each config file says about a launch's rules and `append_instructions`, kept file by file:
//! the launch bundle and the WASM `resolveAppendInstructions` both match and order them here.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde::Deserialize;

use crate::alias::{
    ModelAlias, merged_runtime_aliases, name_literal_model, name_model, overlay_aliases,
    package_alias, resolving_alias_names,
};
use crate::append_instructions::{
    AppendInstructionPiece, AppendInstructions, Layer, ResolvedInstructions,
};
use crate::config::AgentOverlay;
use crate::disabled_models::{DisabledModel, DisabledModelTarget, LabIndex};
use crate::model_policy::{ModelEntry, ModelPolicyRule, ModelsItem};
use crate::model_rules::{
    AliasSettings, MatchedModelPolicy, MatchedPolicies, ModelName, PolicyLayer, rules,
};
use crate::models::{CachedModel, DEFAULT_CATALOG_PROVIDERS, provider_filter};

/// The file a package's text is reported under, unless [`ConfigLayers::packages_in`] names another:
/// the lock holds what the installed packages say about aliases and agents.
const LOCK_FILE: &str = "mars.lock";

#[derive(Debug, Clone, Default)]
struct AgentLines {
    append_instructions: Option<AppendInstructions>,
    entries: Vec<ModelEntry>,
    policies: Vec<ModelPolicyRule>,
}

#[derive(Debug, Clone)]
struct ConfigLayer {
    file: Option<String>,
    append_instructions: Option<AppendInstructions>,
    policies: Option<Vec<ModelPolicyRule>>,
    aliases: IndexMap<String, AppendInstructions>,
    agents: IndexMap<String, AgentLines>,
}

#[derive(Debug, Clone)]
pub struct ConfigLayers {
    /// Lowest first.
    files: Vec<ConfigLayer>,
    packages_file: &'static str,
}

impl Default for ConfigLayers {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            packages_file: LOCK_FILE,
        }
    }
}

/// The agent a launch runs, for the rules its profile holds; the default is no agent.
#[derive(Debug, Clone, Copy, Default)]
pub struct AgentRules<'a> {
    /// The name `[agents.<name>]` goes by.
    pub name: Option<&'a str>,
    /// The profile's file, to say where a text came from.
    pub file: Option<&'a str>,
    /// What the packages' `[package.agents.<name>]` append for it, below every config file's.
    pub package_instructions: Option<&'a AppendInstructions>,
    pub entries: &'a [ModelEntry],
    pub policies: &'a [ModelPolicyRule],
}

/// The aliases a launch resolves against.
#[derive(Debug, Clone, Copy)]
pub struct AliasView<'a> {
    /// The packages', before any config file's.
    pub dependency: &'a IndexMap<String, ModelAlias>,
    /// Every alias, all layers merged.
    pub merged: &'a IndexMap<String, ModelAlias>,
    pub rows: &'a [CachedModel],
}

impl ConfigLayers {
    /// Name the file that holds what the installed packages say.
    pub fn packages_in(&mut self, file: &'static str) {
        self.packages_file = file;
    }

    /// Add a file above the ones already here. `append_instructions` and `policies` are its
    /// `[settings]`' own.
    pub fn push(
        &mut self,
        file: Option<String>,
        append_instructions: Option<&AppendInstructions>,
        policies: Option<&[ModelPolicyRule]>,
        aliases: &IndexMap<String, ModelAlias>,
        agents: &IndexMap<String, AgentOverlay>,
    ) {
        self.files.push(ConfigLayer {
            file,
            append_instructions: append_instructions.cloned(),
            policies: policies.map(<[_]>::to_vec),
            aliases: aliases
                .iter()
                .filter_map(|(name, alias)| {
                    Some((name.clone(), alias.append_instructions.clone()?))
                })
                .collect(),
            agents: agents
                .iter()
                .map(|(name, overlay)| {
                    let lines = AgentLines {
                        append_instructions: overlay.append_instructions.clone(),
                        entries: (overlay.models.iter().flatten())
                            .filter_map(ModelsItem::entry)
                            .cloned()
                            .collect(),
                        policies: overlay.model_policies.clone().unwrap_or_default(),
                    };
                    (name.clone(), lines)
                })
                .collect(),
        });
    }

    fn agent_lines(
        &self,
        agent: Option<&str>,
    ) -> impl DoubleEndedIterator<Item = (Option<&str>, &AgentLines)> {
        self.files
            .iter()
            .filter_map(move |layer| Some((layer.file.as_deref(), layer.agents.get(agent?)?)))
    }

    /// The rules of each layer that are about `model`, ordered by precedence: higher file first,
    /// and within each file its entries before its `model-policies`. The highest file that sets
    /// `[settings] model-policies` replaces the ones below it. A model chosen by an alias takes the
    /// rules for that alias and what it sets itself, never another's of the same model; one named
    /// by its ID takes those of every alias that resolves to it.
    pub fn match_policies(
        &self,
        agent: &AgentRules<'_>,
        model: ModelName<'_>,
        aliases: &AliasView<'_>,
    ) -> MatchedPolicies {
        let names = resolving_alias_names(aliases.merged, model, aliases.rows);
        let own: Vec<&str> = match model.alias {
            Some(alias) => vec![alias],
            None => names.iter().map(String::as_str).collect(),
        };
        let alias_settings =
            AliasSettings::first_of(own.iter().filter_map(|name| aliases.merged.get(*name)));
        if model.id.is_empty() {
            return MatchedPolicies {
                alias_settings,
                aliases: names,
                ..Default::default()
            };
        }
        let overlay = self
            .agent_lines(agent.name)
            .rev()
            .flat_map(|(file, lines)| rules(&lines.entries, &lines.policies, file));
        let profile = rules(agent.entries, agent.policies, agent.file);
        let settings = self
            .files
            .iter()
            .rev()
            .find_map(|layer| Some((layer.policies.as_deref()?, layer.file.as_deref())))
            .into_iter()
            .flat_map(|(policies, file)| rules([], policies, file));
        let is_alias = |name: &str| own.contains(&name);
        MatchedPolicies {
            overlay: MatchedModelPolicy::of(PolicyLayer::Overlay, overlay, model, is_alias),
            profile: MatchedModelPolicy::of(PolicyLayer::Profile, profile, model, is_alias),
            settings: MatchedModelPolicy::of(PolicyLayer::Settings, settings, model, is_alias),
            alias_settings,
            aliases: names,
        }
    }

    /// The `append_instructions` of a launch of `agent` on the model `matched` is for, in the order
    /// they are appended: `[settings]`, every alias that resolves to the model (by name, a text two
    /// of them hold once), the agent, then the matched entries and rules. `dependency` is
    /// [`AliasView::dependency`].
    pub fn instructions(
        &self,
        agent: &AgentRules<'_>,
        dependency: &IndexMap<String, ModelAlias>,
        matched: &MatchedPolicies,
    ) -> ResolvedInstructions {
        let mut resolved = ResolvedInstructions::fold(self.files.iter().filter_map(|layer| {
            Some(Layer {
                source: "settings",
                name: None,
                file: layer.file.as_deref(),
                value: layer.append_instructions.as_ref()?,
            })
        }));
        let mut seen = HashSet::new();
        for name in &matched.aliases {
            let mut alias = self.alias_instructions(name, dependency);
            alias.pieces.retain(|piece| seen.insert(piece.text.clone()));
            resolved.extend(alias);
        }
        let package = agent.package_instructions.map(|value| Layer {
            source: "package",
            name: agent.name,
            file: Some(self.packages_file),
            value,
        });
        let overlays = self.agent_lines(agent.name).filter_map(|(file, lines)| {
            Some(Layer {
                source: PolicyLayer::Overlay.label(),
                name: agent.name,
                file,
                value: lines.append_instructions.as_ref()?,
            })
        });
        resolved.extend(ResolvedInstructions::fold(
            package.into_iter().chain(overlays),
        ));
        resolved.extend(ResolvedInstructions::fold(matched.instruction_layers()));
        resolved
    }

    /// One alias's own text: its package's, under each config file's.
    pub fn alias_instructions(
        &self,
        name: &str,
        dependency: &IndexMap<String, ModelAlias>,
    ) -> ResolvedInstructions {
        let package = dependency.get(name).and_then(|alias| {
            Some((
                Some(self.packages_file),
                alias.append_instructions.as_ref()?,
            ))
        });
        let files = self
            .files
            .iter()
            .filter_map(|layer| Some((layer.file.as_deref(), layer.aliases.get(name)?)));
        ResolvedInstructions::fold(package.into_iter().chain(files).map(|(file, value)| Layer {
            source: "alias",
            name: Some(name),
            file,
            value,
        }))
    }
}

/// The argument of the WASM `resolveAppendInstructions`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Launch {
    /// Lowest first.
    pub layers: Vec<LaunchLayer>,
    /// An alias or a model ID; none is the harness's own default.
    #[serde(default)]
    pub model: Option<String>,
    /// `model` is an ID even where an alias has its name.
    #[serde(default)]
    pub literal_model: bool,
    #[serde(default)]
    pub agent: Option<LaunchAgent>,
    /// The aliases of the installed packages.
    #[serde(default)]
    pub dependency_aliases: IndexMap<String, ModelAlias>,
    /// The `append-instructions` of the installed packages' `[package.agents]`, by the name the
    /// agent is installed under ([`crate::selection::ExtendedAgent::append_instructions`]).
    #[serde(default)]
    pub dependency_agent_instructions: IndexMap<String, AppendInstructions>,
}

/// A config file as `read` returns it, and what to call it; its other keys are not read.
#[derive(Debug, Deserialize)]
pub struct LaunchLayer {
    pub file: Option<String>,
    #[serde(default)]
    pub settings: LaunchSettings,
    #[serde(default)]
    pub models: IndexMap<String, ModelAlias>,
    #[serde(default)]
    pub agents: IndexMap<String, AgentOverlay>,
}

#[derive(Debug, Default, Deserialize)]
pub struct LaunchSettings {
    #[serde(default, alias = "append-instructions")]
    append_instructions: Option<AppendInstructions>,
    #[serde(default, rename = "model-policies")]
    model_policies: Option<Vec<ModelPolicyRule>>,
    #[serde(default)]
    catalog_providers: Option<Vec<String>>,
    #[serde(default, rename = "disabled-models")]
    disabled_models: Vec<DisabledModel>,
}

/// An agent: its name, its profile's file, and the `fields` `read` returns for the profile.
#[derive(Debug, Deserialize)]
pub struct LaunchAgent {
    pub name: String,
    pub file: Option<String>,
    #[serde(default)]
    pub fields: Option<LaunchProfile>,
}

#[derive(Debug, Default, Deserialize)]
pub struct LaunchProfile {
    #[serde(default)]
    models: Option<Vec<ModelsItem>>,
    #[serde(default, rename = "model-policies")]
    model_policies: Vec<ModelPolicyRule>,
}

/// The `append_instructions` a launch with these config files appends, in order: what
/// `mars build launch-bundle` puts in `append_instructions`. `rows` is every models.dev row.
/// Empty for a model a layer's `disabled-models` covers; `Err` for an alias that names no model.
pub fn resolve_append_instructions(
    launch: &Launch,
    rows: Vec<CachedModel>,
) -> Result<Vec<AppendInstructionPiece>, String> {
    let mut layers = ConfigLayers::default();
    let mut consumer = IndexMap::new();
    let mut providers = None;
    let mut disabled = Vec::new();
    for (index, layer) in launch.layers.iter().enumerate() {
        let settings = &layer.settings;
        layers.push(
            layer.file.clone(),
            settings.append_instructions.as_ref(),
            settings.model_policies.as_deref(),
            &layer.models,
            &layer.agents,
        );
        consumer = overlay_aliases(&consumer, &layer.models);
        providers = settings.catalog_providers.clone().or(providers);
        let own_and_below = &launch.layers[..=index];
        disabled.extend((settings.disabled_models.iter()).map(|entry| (entry, own_and_below)));
    }
    let labs = (!disabled.is_empty()).then(|| {
        LabIndex::from_rows(
            rows.iter()
                .map(|row| (row.id.as_str(), row.canonical_model_id.as_deref())),
        )
    });
    let providers = providers.unwrap_or_else(|| {
        DEFAULT_CATALOG_PROVIDERS
            .iter()
            .map(|p| (*p).into())
            .collect()
    });
    let allowed = provider_filter(&providers);
    let rows: Vec<CachedModel> = rows
        .into_iter()
        .filter(|row| allowed(&row.provider_key))
        .collect();
    let merged = merged_runtime_aliases(&launch.dependency_aliases, Some(&consumer));

    let token = launch.model.as_deref().unwrap_or_default();
    let named = if launch.literal_model {
        name_literal_model(token)
    } else {
        name_model(token, &merged, &rows)?
    };
    if let Some(labs) = labs
        && !named.id.is_empty()
    {
        let maker = named
            .provider_constraint
            .as_deref()
            .or(named.provider.as_deref());
        let lab = labs.lab_of_made_by(&named.id, maker);
        let target = DisabledModelTarget {
            id: &named.id,
            lab: lab.as_deref(),
            provider: None,
            maker,
        };
        if disabled.iter().any(|(entry, files)| {
            let name = entry.value();
            let aliases = package_alias(name, &launch.dependency_aliases)
                .into_iter()
                .chain(files.iter().filter_map(|file| file.models.get(name)));
            entry.matches(&target, aliases)
        }) {
            return Ok(Vec::new());
        }
    }
    let model = ModelName::new(
        &named.id,
        named.provider_constraint.as_deref(),
        named.alias.map(|_| token),
        &rows,
    );
    let agent = launch.agent.as_ref();
    let profile = agent.and_then(|agent| agent.fields.as_ref());
    let entries: Vec<ModelEntry> = profile
        .iter()
        .flat_map(|profile| profile.models.iter().flatten())
        .filter_map(ModelsItem::entry)
        .cloned()
        .collect();
    let agent = AgentRules {
        name: agent.map(|agent| agent.name.as_str()),
        file: agent.and_then(|agent| agent.file.as_deref()),
        package_instructions: agent
            .and_then(|agent| launch.dependency_agent_instructions.get(&agent.name)),
        entries: &entries,
        policies: profile.map_or(&[], |profile| &profile.model_policies),
    };
    let aliases = AliasView {
        dependency: &launch.dependency_aliases,
        merged: &merged,
        rows: &rows,
    };
    Ok(layers
        .instructions(
            &agent,
            aliases.dependency,
            &layers.match_policies(&agent, model, &aliases),
        )
        .pieces)
}
