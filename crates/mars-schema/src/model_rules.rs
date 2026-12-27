//! Which `models` entries and `model-policies` rules are about a model, and in what order they
//! count. Approval, sandbox, network, effort and `append_instructions` all read this one match.

use crate::agent::EffortRequest;
use crate::alias::ModelAlias;
use crate::append_instructions::Layer;
use crate::disabled_models::{bare_model_id, tails};
use crate::model_policy::{ModelEntry, ModelPolicyMatchType, ModelPolicyOverride, ModelPolicyRule};
use crate::models::{
    CachedModel, catalog_provider_canonical, glob_match, infer_provider_from_model_id,
    provider_family,
};

/// How an entry or a rule names the model it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matcher {
    /// A name written in a `models` list: an alias of that name, else a model ID.
    Name,
    /// `match: {alias: x}` in `model-policies`.
    Alias,
    /// `match: {model: x}` in `model-policies`.
    Model,
    /// `match: {model-glob: x}`: a rule only, never an entry.
    Glob,
}

impl From<ModelPolicyMatchType> for Matcher {
    fn from(match_type: ModelPolicyMatchType) -> Self {
        match match_type {
            ModelPolicyMatchType::Alias => Self::Alias,
            ModelPolicyMatchType::Model => Self::Model,
            ModelPolicyMatchType::ModelGlob => Self::Glob,
        }
    }
}

/// The model a launch runs, as rules are matched against it. An empty `id` is the harness's own
/// default, which no rule is about.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModelName<'a> {
    pub(crate) id: &'a str,
    /// The provider the launch names; none when it leaves that open.
    provider: Option<&'a str>,
    rows: &'a [CachedModel],
    /// The alias it was chosen by; none when it was named by its ID.
    pub(crate) alias: Option<&'a str>,
}

impl<'a> ModelName<'a> {
    /// `provider` is the one the model's name or alias holds it to
    /// ([`NamedModel::provider_constraint`](crate::alias::NamedModel)), never one Mars worked out.
    pub fn new(
        id: &'a str,
        provider: Option<&'a str>,
        alias: Option<&'a str>,
        rows: &'a [CachedModel],
    ) -> Self {
        Self {
            id,
            provider,
            rows,
            alias,
        }
    }

    /// Whether `value`, an ID, is this model's. One without a provider is the model at any
    /// provider; one with a provider is only the model there. A model a host serves from another
    /// provider (`openrouter/openai/x`) is at both, and so is one on a provider's subscription
    /// (`openai-codex/x`). Where the launch names no provider, it is at the one its ID is known
    /// for, else at every one `rows` list it under.
    pub(crate) fn is(self, value: &str) -> bool {
        self.matches(value, |value, name| value == name)
    }

    /// Whether an alias of `id` at `provider` is one of this model's: as [`Self::is`], but a launch
    /// that names no provider doesn't contradict the alias's, so it takes the alias at any.
    pub(crate) fn is_named_by(self, id: &str, provider: Option<&str>) -> bool {
        match self.provider {
            Some(_) => self.is(&qualified(provider, id)),
            None => self.is(bare_model_id(id)),
        }
    }

    /// As [`Self::is`], with `value` a glob: one without a `/` reads the model's own name alone,
    /// or `o*` would take every model of `openai`.
    fn is_like(self, glob: &str) -> bool {
        self.matches(glob, glob_match)
    }

    fn matches(self, value: &str, takes: impl Fn(&str, &str) -> bool) -> bool {
        if !value.contains('/') {
            return takes(value, bare_model_id(self.id));
        }
        let value = qualified(None, value);
        let provider = (self.provider).or_else(|| infer_provider_from_model_id(self.id));
        let listed = (self.rows.iter())
            .filter(|row| provider.is_none() && row.id == self.id)
            .map(|row| row.provider_key.as_str());
        (provider.into_iter().chain(listed))
            .flat_map(|provider| [provider.to_owned(), provider_family(provider)])
            .map(|provider| qualified(Some(&provider), self.id))
            .chain([qualified(None, self.id)])
            .any(|name| tails(&name).any(|name| takes(&value, name)))
    }
}

/// `provider/id`, each provider in it as Mars spells it. The model's own name keeps its case.
pub(crate) fn qualified(provider: Option<&str>, id: &str) -> String {
    let bare = bare_model_id(id);
    let providers = id[..id.len() - bare.len()].split_terminator('/');
    provider
        .into_iter()
        .chain(providers)
        .map(|provider| catalog_provider_canonical(provider) + "/")
        .chain([bare.to_owned()])
        .collect()
}

/// Where a rule is written: a config file's `[agents.<name>]`, the agent's profile, or
/// `[settings]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyLayer {
    Overlay,
    Profile,
    Settings,
}

impl PolicyLayer {
    /// `overlay`, `profile` or `settings`: how `matched_policy_rule`, `cross_family_source` and
    /// `mars agents show` name the layer.
    pub fn label(self) -> &'static str {
        match self {
            Self::Overlay => "overlay",
            Self::Profile => "profile",
            Self::Settings => "settings",
        }
    }

    /// The source of what one of the layer's rules sets.
    pub fn rule_source(self) -> &'static str {
        match self {
            Self::Overlay => "overlay-model-policy",
            Self::Profile => "profile-model-policy",
            Self::Settings => "settings-model-policy",
        }
    }
}

/// An entry or a rule as it is matched: an entry is a rule that names its model by [`Matcher::Name`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rule<'a> {
    matcher: Matcher,
    value: &'a str,
    overrides: &'a ModelPolicyOverride,
    file: Option<&'a str>,
}

impl Rule<'_> {
    /// Whether the rule is about `model`. `is_alias` says whether a name is an alias of it that
    /// counts for this launch.
    fn is_about(&self, model: ModelName<'_>, is_alias: impl Fn(&str) -> bool) -> bool {
        match self.matcher {
            Matcher::Name => is_alias(self.value) || model.is(self.value),
            Matcher::Alias => is_alias(self.value),
            Matcher::Model => model.is(self.value),
            Matcher::Glob => model.is_like(self.value),
        }
    }
}

/// A file's rules for an agent: its `models` entries, then its `model-policies`.
pub(crate) fn rules<'a>(
    entries: impl IntoIterator<Item = &'a ModelEntry>,
    policies: &'a [ModelPolicyRule],
    file: Option<&'a str>,
) -> impl Iterator<Item = Rule<'a>> {
    entries
        .into_iter()
        .map(move |entry| Rule {
            matcher: Matcher::Name,
            value: &entry.model,
            overrides: &entry.overrides,
            file,
        })
        .chain(policies.iter().map(move |rule| Rule {
            matcher: rule.match_type.into(),
            value: &rule.match_value,
            overrides: &rule.overrides,
            file,
        }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchedPolicyRuleRef {
    layer: PolicyLayer,
    index: usize,
}

impl MatchedPolicyRuleRef {
    pub fn label(self) -> String {
        format!("{}:{}", self.layer.label(), self.index)
    }
}

/// One matched entry or `model-policies` rule, with its originating name and config file.
#[derive(Debug, Clone)]
struct MatchedRule {
    index: usize,
    name: String,
    file: Option<String>,
    overrides: ModelPolicyOverride,
}

/// The rules of one layer that are about the chosen model, in precedence order; never empty.
#[derive(Debug, Clone)]
pub struct MatchedModelPolicy {
    layer: PolicyLayer,
    rules: Vec<MatchedRule>,
}

impl MatchedModelPolicy {
    /// The rules of `layer`, in precedence order, that are about `model`.
    pub(crate) fn of<'a>(
        layer: PolicyLayer,
        rules: impl IntoIterator<Item = Rule<'a>>,
        model: ModelName<'_>,
        is_alias: impl Fn(&str) -> bool,
    ) -> Option<Self> {
        let rules: Vec<MatchedRule> = rules
            .into_iter()
            .enumerate()
            .filter(|(_, rule)| rule.is_about(model, &is_alias))
            .map(|(index, rule)| MatchedRule {
                index,
                name: rule.value.to_owned(),
                file: rule.file.map(str::to_owned),
                overrides: rule.overrides.clone(),
            })
            .collect();
        (!rules.is_empty()).then_some(Self { layer, rules })
    }

    /// The first rule that sets `key`, and its value.
    pub fn setting(&self, key: &str) -> Option<(MatchedPolicyRuleRef, &str)> {
        self.rules.iter().find_map(|matched| {
            let rule = MatchedPolicyRuleRef {
                layer: self.layer,
                index: matched.index,
            };
            Some((rule, matched.overrides.get(key)?))
        })
    }

    /// What names the match when no single setting decides: the first rule that sets anything,
    /// else the first rule.
    pub fn matched_rule_ref(&self) -> MatchedPolicyRuleRef {
        let matched = self
            .rules
            .iter()
            .find(|matched| !matched.overrides.is_empty())
            .unwrap_or(&self.rules[0]);
        MatchedPolicyRuleRef {
            layer: self.layer,
            index: matched.index,
        }
    }
}

/// What a model's aliases themselves set for a launch: the lowest layer of each.
#[derive(Debug, Clone, Default)]
pub struct AliasSettings {
    pub harness: Option<String>,
    pub default_effort: Option<EffortRequest>,
    pub autocompact: Option<u32>,
    pub autocompact_pct: Option<u8>,
}

impl AliasSettings {
    /// Each setting from the first of `aliases` that sets it.
    pub(crate) fn first_of<'a>(aliases: impl IntoIterator<Item = &'a ModelAlias>) -> Self {
        aliases
            .into_iter()
            .fold(Self::default(), |set, alias| Self {
                harness: set.harness.or_else(|| alias.harness.clone()),
                default_effort: set.default_effort.or(alias.default_effort),
                autocompact: set.autocompact.or(alias.autocompact),
                autocompact_pct: set.autocompact_pct.or(alias.autocompact_pct),
            })
    }
}

/// The rules each layer has for one model. A setting comes from the highest layer with a rule
/// that sets it; within a layer, the entry comes first and then its rules in order, and a rule
/// that leaves a setting unset leaves it to the next.
#[derive(Debug, Clone, Default)]
pub struct MatchedPolicies {
    /// Every alias of the model, by name: whose own `append_instructions` apply.
    pub(crate) aliases: Vec<String>,
    /// From the alias the model was chosen by, else from [`Self::aliases`] in their order.
    pub alias_settings: AliasSettings,
    pub(crate) overlay: Option<MatchedModelPolicy>,
    pub(crate) profile: Option<MatchedModelPolicy>,
    pub(crate) settings: Option<MatchedModelPolicy>,
}

impl MatchedPolicies {
    pub fn layer(&self, layer: PolicyLayer) -> Option<&MatchedModelPolicy> {
        match layer {
            PolicyLayer::Overlay => self.overlay.as_ref(),
            PolicyLayer::Profile => self.profile.as_ref(),
            PolicyLayer::Settings => self.settings.as_ref(),
        }
    }

    /// The highest layer's rule: what names the match when no single setting decides.
    pub fn first(&self) -> Option<&MatchedModelPolicy> {
        self.overlay
            .as_ref()
            .or(self.profile.as_ref())
            .or(self.settings.as_ref())
    }

    /// Every matched rule that sets `append_instructions`, lowest first, so that folding them
    /// gives the highest rule the last word, as it has for every other setting.
    pub(crate) fn instruction_layers(&self) -> Vec<Layer<'_>> {
        [&self.settings, &self.profile, &self.overlay]
            .into_iter()
            .flatten()
            .flat_map(|matched| {
                matched.rules.iter().rev().filter_map(|rule| {
                    Some(Layer {
                        source: matched.layer.rule_source(),
                        name: Some(&rule.name),
                        file: rule.file.as_deref(),
                        value: rule.overrides.append_instructions.as_ref()?,
                    })
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_with_a_provider_needs_it_and_one_without_takes_any() {
        let rows = ["azure", "xai"].map(|provider| CachedModel {
            id: "grok-4".into(),
            provider_key: provider.into(),
            ..Default::default()
        });
        // A launch as `name_literal_model` splits it, and which of the rules are about it.
        let rules = [
            (Matcher::Model, "foo"),
            (Matcher::Model, "openai/foo"),
            (Matcher::Model, "openrouter/OpenAI/foo"),
            (Matcher::Glob, "f*"),
            (Matcher::Glob, "openai/*"),
            (Matcher::Glob, "openrouter/*"),
            (Matcher::Glob, "o*"),
            (Matcher::Model, "gpt-6"),
            (Matcher::Model, "openai/gpt-6"),
            (Matcher::Model, "azure/gpt-6"),
            (Matcher::Model, "openai-codex/gpt-6"),
            (Matcher::Model, "xai/grok-4"),
        ];
        for (provider, id, about) in [
            (None, "foo", vec!["foo", "f*"]),
            (
                Some("openai"),
                "foo",
                vec!["foo", "openai/foo", "f*", "openai/*"],
            ),
            (Some("azure"), "foo", vec!["foo", "f*"]),
            (
                Some("openrouter"),
                "openai/foo",
                vec![
                    "foo",
                    "openai/foo",
                    "openrouter/OpenAI/foo",
                    "f*",
                    "openai/*",
                    "openrouter/*",
                ],
            ),
            // The ID alone tells the provider, or the catalog lists some.
            (None, "gpt-6", vec!["openai/*", "gpt-6", "openai/gpt-6"]),
            (Some("azure"), "gpt-6", vec!["gpt-6", "azure/gpt-6"]),
            (
                Some("openai-codex"),
                "gpt-6",
                vec!["openai/*", "gpt-6", "openai/gpt-6", "openai-codex/gpt-6"],
            ),
            (None, "grok-4", vec!["xai/grok-4"]),
            (Some("azure"), "grok-4", vec![]),
        ] {
            let model = ModelName::new(id, provider, None, &rows);
            let overrides = ModelPolicyOverride::default();
            let matched: Vec<&str> = rules
                .iter()
                .filter(|(matcher, value)| {
                    let rule = Rule {
                        matcher: *matcher,
                        value,
                        overrides: &overrides,
                        file: None,
                    };
                    rule.is_about(model, |_| false)
                })
                .map(|(_, value)| *value)
                .collect();
            assert_eq!(matched, about, "{provider:?} {id}");
        }
    }
}
