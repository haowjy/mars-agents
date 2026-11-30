//! The one ordered list of models an agent has, and the per-model settings rules beside it.
//!
//! Every consumer reads this list: the launch bundle, native agent emission, plugin builds,
//! `mars agents` and `mars models prompting`. None derives its own backups.

use mars_schema::agent::AgentProfile;
use mars_schema::model_policy::{
    ModelEntry, ModelPolicyMatchType, ModelPolicyOverride, ModelPolicyRule, ModelsItem,
};

use super::{MatchedModelPolicy, PolicyLayer};
use crate::config::AgentOverlay;

/// How an entry or a rule names the model it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Matcher {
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
    /// Whether a rule with this matcher and `value` is about the model that `canonical_id`
    /// names, chosen as `alias_token` when it came from an alias.
    pub(crate) fn matches(
        self,
        value: &str,
        canonical_id: &str,
        alias_token: Option<&str>,
    ) -> bool {
        match self {
            Self::Name => alias_token == Some(value) || canonical_id == value,
            Self::Alias => alias_token == Some(value),
            Self::Model => canonical_id == value,
            Self::Glob => crate::models::glob_match(value, canonical_id),
        }
    }
}

impl Role {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Backup => "backup",
            Self::OnRequest => "on-request",
        }
    }
}

/// What an entry is for: the model an agent runs unless told otherwise, one it falls back to
/// when the entries before it can't run, or one used only when a caller asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Default,
    Backup,
    OnRequest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListEntry {
    /// The alias or model ID as written.
    pub token: String,
    pub matcher: Matcher,
    pub role: Role,
    pub when: Option<String>,
    /// The layer that wrote the entry.
    pub layer: PolicyLayer,
}

#[derive(Debug, Clone)]
struct Rule {
    matcher: Matcher,
    value: String,
    overrides: ModelPolicyOverride,
}

impl Rule {
    fn of(rule: &ModelPolicyRule) -> Self {
        Self {
            matcher: rule.match_type.into(),
            value: rule.match_value.clone(),
            overrides: rule.overrides.clone(),
        }
    }

    fn of_entry(entry: &ModelEntry) -> Self {
        Self {
            matcher: Matcher::Name,
            value: entry.model.clone(),
            overrides: entry.overrides.clone(),
        }
    }
}

/// An entry before roles are known.
#[derive(Debug, Clone)]
struct Draft {
    entry: ListEntry,
    no_fallback: bool,
    /// The profile's own `model:`: an overlay's `model` replaces it, as it always has, instead
    /// of keeping it as a backup.
    from_model_key: bool,
    /// A `model-policies` rule for the profile's `model:`. While that default stands, the rule
    /// is its settings; once an overlay replaces the default, the rule is a backup at its place.
    repeats_default: bool,
}

/// The agent's list of models and the rules that set what runs with each.
#[derive(Debug, Clone, Default)]
pub(crate) struct ModelList {
    entries: Vec<ListEntry>,
    /// The overlay's entries, then its `model-policies`.
    overlay_rules: Vec<Rule>,
    /// The profile's `models` entries when it has them, then its `model-policies`.
    profile_rules: Vec<Rule>,
}

impl ModelList {
    /// The list of `profile` with `overlay` applied.
    ///
    /// A profile's own list is `models`, or its older spelling: `model` as the first entry
    /// (the default) and each concrete `model-policies` rule as a following entry. A rule that
    /// names the default again sets that entry's settings instead of adding one, and rules with
    /// no `model` leave the agent with no default. An overlay's `models` replaces the list, or
    /// splices it in at `...`; its `model` is the short form of `["<model>", "..."]`, except
    /// that it replaces a profile's `model` that no rule repeats.
    pub(crate) fn build(profile: &AgentProfile, overlay: Option<&AgentOverlay>) -> Self {
        let (mut drafts, mut first_is_default) = profile_drafts(profile);
        let mut profile_rules: Vec<Rule> = Vec::new();
        if let Some(models) = &profile.models {
            profile_rules.extend(models.iter().map(Rule::of_entry));
        }
        profile_rules.extend(profile.model_policies.iter().map(Rule::of));

        let mut overlay_rules = Vec::new();
        if let Some(overlay) = overlay {
            if let Some(items) = &overlay.models {
                overlay_rules.extend(items.iter().filter_map(|item| match item {
                    ModelsItem::Entry(entry) => Some(Rule::of_entry(entry)),
                    ModelsItem::Rest => None,
                }));
                (drafts, first_is_default) = splice(items, drafts, first_is_default);
            } else if let Some(model) = &overlay.model {
                (drafts, first_is_default) = put_first(model, drafts);
            }
            overlay_rules.extend(overlay.model_policies.iter().flatten().map(Rule::of));
        }

        fold_default_repeats(&mut drafts);
        let entries = drafts
            .into_iter()
            .enumerate()
            .map(|(index, draft)| ListEntry {
                role: if index == 0 && first_is_default {
                    Role::Default
                } else if draft.no_fallback {
                    Role::OnRequest
                } else {
                    Role::Backup
                },
                ..draft.entry
            })
            .collect();
        Self {
            entries,
            overlay_rules,
            profile_rules,
        }
    }

    /// Every entry in order.
    pub(crate) fn entries(&self) -> &[ListEntry] {
        &self.entries
    }

    /// The entry an agent runs unless told otherwise; `None` when it has no default.
    pub(crate) fn default_entry(&self) -> Option<&ListEntry> {
        self.entries
            .first()
            .filter(|entry| entry.role == Role::Default)
    }

    /// What a launch with no `-m` tries, in order: the default, then the backups.
    pub(crate) fn attempts(&self) -> impl Iterator<Item = &ListEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.role != Role::OnRequest)
    }

    /// The first rule of each layer that is about the model `canonical_id` names, ordered by
    /// precedence. `settings` are the project's `[[settings.model-policies]]`.
    pub(crate) fn match_policies(
        &self,
        settings: &[ModelPolicyRule],
        canonical_id: &str,
        alias_token: Option<&str>,
    ) -> MatchedPolicies {
        if canonical_id.is_empty() {
            return MatchedPolicies::default();
        }
        let first = |layer: PolicyLayer, rules: &mut dyn Iterator<Item = Rule>| {
            rules
                .enumerate()
                .find(|(_, rule)| rule.matcher.matches(&rule.value, canonical_id, alias_token))
                .map(|(index, rule)| MatchedModelPolicy {
                    layer,
                    index,
                    overrides: rule.overrides,
                })
        };
        MatchedPolicies {
            overlay: first(
                PolicyLayer::Overlay,
                &mut self.overlay_rules.iter().cloned(),
            ),
            profile: first(
                PolicyLayer::Profile,
                &mut self.profile_rules.iter().cloned(),
            ),
            settings: first(PolicyLayer::Settings, &mut settings.iter().map(Rule::of)),
        }
    }
}

/// The rule each layer has for one model. A field a layer's rule leaves unset is the next
/// layer's to set.
#[derive(Debug, Clone, Default)]
pub(crate) struct MatchedPolicies {
    overlay: Option<MatchedModelPolicy>,
    profile: Option<MatchedModelPolicy>,
    settings: Option<MatchedModelPolicy>,
}

impl MatchedPolicies {
    pub(super) fn layer(&self, layer: PolicyLayer) -> Option<&MatchedModelPolicy> {
        match layer {
            PolicyLayer::Overlay => self.overlay.as_ref(),
            PolicyLayer::Profile => self.profile.as_ref(),
            PolicyLayer::Settings => self.settings.as_ref(),
        }
    }

    /// The highest layer's rule: what names the match when no single setting decides.
    pub(super) fn first(&self) -> Option<&MatchedModelPolicy> {
        self.overlay
            .as_ref()
            .or(self.profile.as_ref())
            .or(self.settings.as_ref())
    }
}

fn draft(entry: &ModelEntry, layer: PolicyLayer, fallback_when: Option<&str>) -> Draft {
    Draft {
        entry: ListEntry {
            token: entry.model.clone(),
            matcher: Matcher::Name,
            role: Role::Backup,
            when: entry
                .when
                .clone()
                .or_else(|| fallback_when.map(str::to_string)),
            layer,
        },
        no_fallback: entry.no_fallback,
        from_model_key: false,
        repeats_default: false,
    }
}

/// The profile's entries, and whether the first is the default.
fn profile_drafts(profile: &AgentProfile) -> (Vec<Draft>, bool) {
    let mut drafts: Vec<Draft> = Vec::new();
    if let Some(models) = &profile.models {
        for entry in models {
            if !drafts.iter().any(|seen| seen.entry.token == entry.model) {
                drafts.push(draft(entry, PolicyLayer::Profile, None));
            }
        }
        // The first entry is the default; `no-fallback` there is a check error and means nothing.
        return (drafts, true);
    }

    let default = profile
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty());
    let has_default = default.is_some();
    if let Some(model) = default {
        drafts.push(Draft {
            entry: ListEntry {
                token: model.to_string(),
                matcher: Matcher::Name,
                role: Role::Backup,
                when: None,
                layer: PolicyLayer::Profile,
            },
            no_fallback: false,
            from_model_key: true,
            repeats_default: false,
        });
    }
    for rule in &profile.model_policies {
        let token = rule.match_value.trim();
        if rule.match_type == ModelPolicyMatchType::ModelGlob || token.is_empty() {
            continue;
        }
        let matcher = Matcher::from(rule.match_type);
        let repeated = drafts.iter().position(|seen| {
            !seen.from_model_key && seen.entry.token == token && seen.entry.matcher == matcher
        });
        if let Some(at) = repeated {
            if drafts[at].no_fallback && !rule.no_fallback {
                // An on-request rule does not shadow a later backup of the same model.
                drafts.remove(at);
            } else {
                if drafts[at].entry.when.is_none() {
                    drafts[at].entry.when = rule.when.clone();
                }
                continue;
            }
        }
        drafts.push(Draft {
            entry: ListEntry {
                token: token.to_string(),
                matcher,
                role: Role::Backup,
                when: rule.when.clone(),
                layer: PolicyLayer::Profile,
            },
            no_fallback: rule.no_fallback,
            from_model_key: false,
            repeats_default: default == Some(token),
        });
    }
    (drafts, has_default)
}

/// A rule for the profile's `model:` is that entry's settings while the default stands.
fn fold_default_repeats(drafts: &mut Vec<Draft>) {
    let default_at = drafts.iter().position(|draft| draft.from_model_key);
    let mut at = 0;
    while at < drafts.len() {
        if !drafts[at].repeats_default {
            at += 1;
            continue;
        }
        match default_at {
            Some(default_at) => {
                let repeat = drafts.remove(at);
                if drafts[default_at].entry.when.is_none() {
                    drafts[default_at].entry.when = repeat.entry.when;
                }
            }
            None => {
                drafts[at].repeats_default = false;
                at += 1;
            }
        }
    }
}

/// An overlay's `models` applied to the list below it.
fn splice(
    items: &[ModelsItem],
    below: Vec<Draft>,
    below_first_is_default: bool,
) -> (Vec<Draft>, bool) {
    let named = |token: &str| {
        items
            .iter()
            .any(|item| matches!(item, ModelsItem::Entry(entry) if entry.model == token))
    };
    let below_first = below.first().map(|first| first.entry.token.clone());
    let mut out: Vec<Draft> = Vec::new();
    let mut rest = Some(below.clone());
    for item in items {
        let added = match item {
            ModelsItem::Entry(entry) => {
                let when = below
                    .iter()
                    .find(|below| below.entry.token == entry.model)
                    .and_then(|below| below.entry.when.as_deref());
                vec![draft(entry, PolicyLayer::Overlay, when)]
            }
            ModelsItem::Rest => rest
                .take()
                .into_iter()
                .flatten()
                .filter(|below| !named(&below.entry.token))
                .collect(),
        };
        for added in added {
            if !out.iter().any(|seen| seen.entry.token == added.entry.token) {
                out.push(added);
            }
        }
    }
    let first_is_default = out.first().is_some_and(|first| {
        first.entry.layer == PolicyLayer::Overlay
            || (below_first_is_default && Some(&first.entry.token) == below_first.as_ref())
    });
    (out, first_is_default)
}

/// An overlay's `model`: first in the list, replacing the profile's own `model` that no rule
/// repeats.
fn put_first(model: &str, below: Vec<Draft>) -> (Vec<Draft>, bool) {
    let model = model.trim();
    let when = below
        .iter()
        .find(|below| below.entry.token == model)
        .and_then(|below| below.entry.when.clone());
    let mut drafts = vec![Draft {
        entry: ListEntry {
            token: model.to_string(),
            matcher: Matcher::Name,
            role: Role::Backup,
            when,
            layer: PolicyLayer::Overlay,
        },
        no_fallback: false,
        from_model_key: false,
        repeats_default: false,
    }];
    drafts.extend(
        below
            .into_iter()
            .filter(|below| !below.from_model_key && below.entry.token != model),
    );
    (drafts, true)
}
