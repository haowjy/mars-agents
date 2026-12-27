//! Which `models` entries and `model-policies` rules are about a model, and in what order they
//! count. Approval, sandbox, network, effort and `append_instructions` all read this one match.

use std::collections::BTreeSet;

use crate::append_instructions::Layer;
use crate::disabled_models::bare_model_id;
use crate::model_policy::{ModelEntry, ModelPolicyMatchType, ModelPolicyOverride, ModelPolicyRule};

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

impl Matcher {
    /// Whether a rule with this matcher and `value` is about `model`.
    fn matches(self, value: &str, model: ModelName<'_>) -> bool {
        match self {
            Self::Name => model.alias == Some(value) || same_model(value, model.id),
            Self::Alias => model.alias == Some(value),
            Self::Model => same_model(value, model.id),
            Self::Glob => {
                let takes = |id| crate::models::glob_match(value, id);
                takes(model.id) || takes(bare_model_id(model.id))
            }
        }
    }
}

/// Whether two IDs name one model. A provider in front of either says where the model runs, not
/// which one it is.
pub(crate) fn same_model(a: &str, b: &str) -> bool {
    bare_model_id(a) == bare_model_id(b)
}

/// The model a launch runs: its ID, and the alias it was chosen by, if any. An empty `id` is the
/// harness's own default, which no rule is about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModelName<'a> {
    pub id: &'a str,
    pub alias: Option<&'a str>,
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

impl<'a> Rule<'a> {
    /// Whether the rule names the model by its ID.
    fn names_id(&self, id: &str) -> bool {
        matches!(self.matcher, Matcher::Name | Matcher::Model) && same_model(self.value, id)
    }

    /// The name the rule gives the model `id` if that name is an alias.
    fn alias_for(&self, id: &str) -> Option<&'a str> {
        (matches!(self.matcher, Matcher::Name | Matcher::Alias) && !self.names_id(id))
            .then_some(self.value)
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
    fn of(layer: PolicyLayer, rules: &[Rule<'_>], model: ModelName<'_>) -> Option<Self> {
        let rules: Vec<MatchedRule> = rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.matcher.matches(rule.value, model))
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

/// The rules each layer has for one model. A setting comes from the highest layer with a rule
/// that sets it; within a layer, the entry comes first and then its rules in order, and a rule
/// that leaves a setting unset leaves it to the next.
#[derive(Debug, Clone, Default)]
pub struct MatchedPolicies {
    pub(crate) overlay: Option<MatchedModelPolicy>,
    pub(crate) profile: Option<MatchedModelPolicy>,
    pub(crate) settings: Option<MatchedModelPolicy>,
    pub ambiguous_aliases: Option<AmbiguousAliases>,
}

impl MatchedPolicies {
    /// Match each layer's rules, in precedence order, against `model`. A model named by its ID
    /// takes the rules of the one alias they name that `resolves` to it. Rules naming several
    /// such aliases disagree about which the model is, so none of those apply.
    pub(crate) fn of(
        overlay: &[Rule<'_>],
        profile: &[Rule<'_>],
        settings: &[Rule<'_>],
        model: ModelName<'_>,
        resolves: impl Fn(&str) -> bool,
    ) -> Self {
        let layers = [
            (PolicyLayer::Overlay, overlay),
            (PolicyLayer::Profile, profile),
            (PolicyLayer::Settings, settings),
        ];
        let mut named = BTreeSet::new();
        if model.alias.is_none() {
            named.extend(
                layers
                    .into_iter()
                    .flat_map(|(_, rules)| rules)
                    .filter_map(|rule| rule.alias_for(model.id)),
            );
            named.retain(|name| resolves(name));
        }
        let several = named.len() > 1;
        let model = ModelName {
            alias: model
                .alias
                .or_else(|| named.first().copied().filter(|_| !several)),
            ..model
        };
        Self {
            overlay: MatchedModelPolicy::of(PolicyLayer::Overlay, overlay, model),
            profile: MatchedModelPolicy::of(PolicyLayer::Profile, profile, model),
            settings: MatchedModelPolicy::of(PolicyLayer::Settings, settings, model),
            ambiguous_aliases: several.then(|| AmbiguousAliases::of(layers, &named, model.id)),
        }
    }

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

/// The settings a launch skips because its model was named by ID and rules name several of the
/// model's aliases.
#[derive(Debug, Clone)]
pub struct AmbiguousAliases {
    id: String,
    aliases: Vec<String>,
    /// Each skipped setting with the layer it is in, leaving out what a rule for the ID, in the
    /// same layer or above, or a glob above settles.
    skipped: Vec<(PolicyLayer, &'static str)>,
}

impl AmbiguousAliases {
    fn of(layers: [(PolicyLayer, &[Rule<'_>]); 3], aliases: &BTreeSet<&str>, id: &str) -> Self {
        let mut settled = BTreeSet::new();
        let mut skipped = Vec::new();
        for (layer, rules) in layers {
            let keys = |about: &dyn Fn(&Rule<'_>) -> bool| {
                rules
                    .iter()
                    .filter(|rule| about(rule))
                    .flat_map(|rule| rule.overrides.keys())
                    .collect::<BTreeSet<_>>()
            };
            settled.extend(keys(&|rule| rule.names_id(id)));
            let named = keys(&|rule| {
                rule.alias_for(id)
                    .is_some_and(|name| aliases.contains(name))
            });
            skipped.extend(named.difference(&settled).map(|key| (layer, *key)));
            // In its own layer a glob may come after a skipped rule.
            settled.extend(keys(&|rule| {
                rule.matcher
                    .matches(rule.value, ModelName { id, alias: None })
            }));
        }
        Self {
            id: id.to_owned(),
            aliases: aliases.iter().map(|name| format!("`{name}`")).collect(),
            skipped,
        }
    }

    /// The warning, naming each skipped setting that `counts`: one no source above the skipped
    /// rule's layer sets. `None` when nothing is lost.
    pub fn warning(&self, counts: impl Fn(PolicyLayer, &str) -> bool) -> Option<String> {
        let lost: BTreeSet<&str> = (self.skipped.iter())
            .filter(|(layer, key)| counts(*layer, key))
            .map(|(_, key)| *key)
            .collect();
        if lost.is_empty() {
            return None;
        }
        let Self { id, aliases, .. } = self;
        Some(format!(
            "model `{id}` was named by its ID, and entries or rules name more than one alias of \
             it ({}), so what those set ({}) does not apply. Name the model by one of the \
             aliases, or put its settings in a `match = {{ model = \"{id}\" }}` rule",
            aliases.join(", "),
            Vec::from_iter(lost).join(", "),
        ))
    }
}
