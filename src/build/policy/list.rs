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
    /// The layers gave the list a default and left every entry on request.
    lost_default: bool,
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
    /// no `model` leave the agent with no default. An overlay's `model` replaces the first entry
    /// (the default) and keeps the rest; then its `models` replaces the list, or splices it in
    /// at `...`. `config_default` (`[settings] default_model`) is the default when no profile
    /// or layer sets one.
    ///
    /// The default is the first entry that is not on request ([`default_of`]), wherever the
    /// layers leave it; a list whose entries are all on request has none.
    pub(crate) fn build(
        profile: &AgentProfile,
        overlay: Option<&AgentOverlay>,
        config_default: Option<&str>,
    ) -> Self {
        let (mut drafts, mut has_default) = profile_drafts(profile);
        let mut profile_rules: Vec<Rule> = Vec::new();
        if let Some(models) = &profile.models {
            profile_rules.extend(models.iter().map(Rule::of_entry));
        }
        profile_rules.extend(profile.model_policies.iter().map(Rule::of));

        let mut overlay_rules = Vec::new();
        if let Some(overlay) = overlay {
            if let Some(model) = &overlay.model {
                (drafts, has_default) = put_first(model, drafts, has_default);
            }
            if let Some(items) = &overlay.models {
                overlay_rules.extend(items.iter().filter_map(|item| match item {
                    ModelsItem::Entry(entry) => Some(Rule::of_entry(entry)),
                    ModelsItem::Rest => None,
                }));
                (drafts, has_default) = splice(items, drafts, has_default);
            }
            overlay_rules.extend(overlay.model_policies.iter().flatten().map(Rule::of));
        }

        fold_default_repeats(&mut drafts);
        if default_of(&drafts, has_default).is_none()
            && let Some(model) = config_default
                .map(str::trim)
                .filter(|model| !model.is_empty())
        {
            drafts.retain(|draft| draft.entry.token != model);
            drafts.insert(0, bare_draft(model, PolicyLayer::Settings));
            has_default = true;
        }
        let default = default_of(&drafts, has_default);
        let lost_default = has_default && default.is_none();
        let entries = drafts
            .into_iter()
            .enumerate()
            .map(|(index, draft)| ListEntry {
                role: if Some(index) == default {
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
            lost_default,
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
            .iter()
            .find(|entry| entry.role == Role::Default)
    }

    /// Whether the layers gave the agent a default and then left every entry on request, so it
    /// has none and the harness picks its model.
    pub(crate) fn lost_default(&self) -> bool {
        self.lost_default
    }

    /// The rules of each layer that are about the model `canonical_id` names, ordered by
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
        let matching = |layer: PolicyLayer, rules: &mut dyn Iterator<Item = Rule>| {
            let rules: Vec<_> = rules
                .enumerate()
                .filter(|(_, rule)| rule.matcher.matches(&rule.value, canonical_id, alias_token))
                .map(|(index, rule)| (index, rule.overrides))
                .collect();
            (!rules.is_empty()).then_some(MatchedModelPolicy { layer, rules })
        };
        MatchedPolicies {
            overlay: matching(
                PolicyLayer::Overlay,
                &mut self.overlay_rules.iter().cloned(),
            ),
            profile: matching(
                PolicyLayer::Profile,
                &mut self.profile_rules.iter().cloned(),
            ),
            settings: matching(PolicyLayer::Settings, &mut settings.iter().map(Rule::of)),
        }
    }
}

/// The rules each layer has for one model. A setting comes from the highest layer with a rule
/// that sets it; within a layer, the entry comes first and then its rules in order, and a rule
/// that leaves a setting unset leaves it to the next.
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

/// An entry of `layer`; what it leaves unset (`when`, `no-fallback`) is what the same model has
/// in the list below.
fn draft(entry: &ModelEntry, layer: PolicyLayer, below: Option<&Draft>) -> Draft {
    Draft {
        entry: ListEntry {
            token: entry.model.clone(),
            matcher: Matcher::Name,
            role: Role::Backup,
            when: entry
                .when
                .clone()
                .or_else(|| below.and_then(|below| below.entry.when.clone())),
            layer,
        },
        no_fallback: entry
            .no_fallback
            .unwrap_or_else(|| below.is_some_and(|below| below.no_fallback)),
        from_model_key: false,
        repeats_default: false,
    }
}

/// A model named by a line, with nothing else said about it.
fn bare_draft(model: &str, layer: PolicyLayer) -> Draft {
    Draft {
        entry: ListEntry {
            token: model.to_string(),
            matcher: Matcher::Name,
            role: Role::Backup,
            when: None,
            layer,
        },
        no_fallback: false,
        from_model_key: false,
        repeats_default: false,
    }
}

/// Where the default is: the first entry not on request, in a list that has one. An on-request
/// entry never holds the default, wherever a layer puts it; a list of only on-request entries has
/// none. Every role and every replacement of the default is decided here.
fn default_of(drafts: &[Draft], has_default: bool) -> Option<usize> {
    has_default
        .then(|| drafts.iter().position(|draft| !draft.no_fallback))
        .flatten()
}

/// The profile's entries, and whether the list has a default.
fn profile_drafts(profile: &AgentProfile) -> (Vec<Draft>, bool) {
    let mut drafts: Vec<Draft> = Vec::new();
    if let Some(models) = &profile.models {
        for entry in models {
            if !drafts.iter().any(|seen| seen.entry.token == entry.model) {
                drafts.push(draft(entry, PolicyLayer::Profile, None));
            }
        }
        // `no-fallback` on the first entry is a check error; the default is then the next one.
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
            from_model_key: true,
            ..bare_draft(model, PolicyLayer::Profile)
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
        let repeats_default = default == Some(token);
        if repeats_default && drafts[0].entry.when.is_none() {
            // While the default stands the rule is its settings, `when` included; the rule
            // stays in the list as a backup for when an overlay replaces the default.
            drafts[0].entry.when = rule.when.clone();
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
            repeats_default,
        });
    }
    (drafts, has_default)
}

/// A rule for the profile's `model:` is that entry's settings while the default stands, and a
/// backup once an overlay has replaced the default.
fn fold_default_repeats(drafts: &mut Vec<Draft>) {
    let default_stands = drafts.iter().any(|draft| draft.from_model_key);
    drafts.retain(|draft| !(default_stands && draft.repeats_default));
}

/// An overlay's `models` applied to the list below it.
fn splice(items: &[ModelsItem], below: Vec<Draft>, below_has_default: bool) -> (Vec<Draft>, bool) {
    let named = |token: &str| {
        items
            .iter()
            .any(|item| matches!(item, ModelsItem::Entry(entry) if entry.model == token))
    };
    let mut out: Vec<Draft> = Vec::new();
    let mut rest = Some(below.clone());
    for (index, item) in items.iter().enumerate() {
        let added = match item {
            ModelsItem::Entry(entry) => {
                let same = below.iter().find(|below| below.entry.token == entry.model);
                let mut added = draft(entry, PolicyLayer::Overlay, same);
                // A line's first entry is the default it names (`no-fallback` there is a load
                // error), so it does not take up the on-request mark the model has below.
                if index == 0 {
                    added.no_fallback = false;
                }
                vec![added]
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
    // A list that had a default keeps one, whatever the line leaves in front. Only a profile
    // with rules and no model has none, unless the line's own model comes before the rest.
    let has_default = below_has_default
        || out
            .iter()
            .find(|draft| !draft.no_fallback)
            .is_some_and(|first| first.entry.layer == PolicyLayer::Overlay);
    (out, has_default)
}

/// An overlay's `model`: it replaces the default and the rest of the list stays. With no
/// default below, it goes in front.
fn put_first(model: &str, mut below: Vec<Draft>, below_has_default: bool) -> (Vec<Draft>, bool) {
    let model = model.trim();
    let when = below
        .iter()
        .find(|below| below.entry.token == model)
        .and_then(|below| below.entry.when.clone());
    if let Some(default) = default_of(&below, below_has_default) {
        below.remove(default);
    }
    below.retain(|below| below.entry.token != model);
    let mut first = bare_draft(model, PolicyLayer::Overlay);
    first.entry.when = when;
    below.insert(0, first);
    (below, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::layering::overlay_agent_overlays;
    use indexmap::IndexMap;

    fn profile(frontmatter: &str) -> AgentProfile {
        mars_schema::agent::read(&format!("---\nname: a\n{frontmatter}\n---\nbody\n"))
            .fields
            .expect("profile")
    }

    fn overlay(toml: &str) -> AgentOverlay {
        toml::from_str(toml).expect("overlay")
    }

    /// `token:role` and `(when)` where set.
    fn shape(list: &ModelList) -> Vec<String> {
        list.entries()
            .iter()
            .map(|entry| {
                format!(
                    "{}:{}{}",
                    entry.token,
                    entry.role.label(),
                    entry
                        .when
                        .as_deref()
                        .map(|when| format!("({when})"))
                        .unwrap_or_default()
                )
            })
            .collect()
    }

    const REVIEWER: &str = "model: opus\nmodel-policies:\n  - {match: {alias: opus}, when: review}\n  - {match: {alias: sonnet}}\n  - {match: {alias: sol}, no-fallback: true}";

    #[test]
    fn a_rule_repeating_the_default_is_its_settings() {
        let list = ModelList::build(&profile(REVIEWER), None, None);
        assert_eq!(
            shape(&list),
            ["opus:default(review)", "sonnet:backup", "sol:on-request"]
        );
    }

    #[test]
    fn rules_without_a_model_leave_no_default() {
        let list = ModelList::build(
            &profile("model-policies:\n  - {match: {alias: sonnet}}"),
            None,
            None,
        );
        assert_eq!(shape(&list), ["sonnet:backup"]);
        assert!(list.default_entry().is_none());
    }

    #[test]
    fn an_on_request_rule_does_not_hide_a_later_backup() {
        let list = ModelList::build(
            &profile(
                "model-policies:\n  - {match: {alias: sol}, no-fallback: true}\n  - {match: {alias: sonnet}}\n  - {match: {alias: sol}}",
            ),
            None,
            None,
        );
        assert_eq!(shape(&list), ["sonnet:backup", "sol:backup"]);
    }

    #[test]
    fn an_overlay_model_replaces_the_default_and_keeps_the_rest() {
        let plain = profile("model: terra\nmodel-policies:\n  - {match: {alias: sonnet}}");
        let list = ModelList::build(&plain, Some(&overlay(r#"model = "luna""#)), None);
        assert_eq!(shape(&list), ["luna:default", "sonnet:backup"]);

        // A rule repeating the default keeps its place, and its `when`, as a backup.
        let list = ModelList::build(
            &profile(REVIEWER),
            Some(&overlay(r#"model = "luna""#)),
            None,
        );
        assert_eq!(
            shape(&list),
            [
                "luna:default",
                "opus:backup(review)",
                "sonnet:backup",
                "sol:on-request"
            ]
        );
        // Naming the default again keeps its `when`.
        let list = ModelList::build(
            &profile(REVIEWER),
            Some(&overlay(r#"model = "opus""#)),
            None,
        );
        assert_eq!(
            shape(&list),
            ["opus:default(review)", "sonnet:backup", "sol:on-request"]
        );
    }

    #[test]
    fn a_splice_drops_the_models_its_line_names() {
        let plain = profile("models: [terra, luna, sol, sonnet]");
        let list = ModelList::build(
            &plain,
            Some(&overlay(r#"models = ["luna", "sol", "..."]"#)),
            None,
        );
        assert_eq!(
            shape(&list),
            [
                "luna:default",
                "sol:backup",
                "terra:backup",
                "sonnet:backup"
            ]
        );
    }

    #[test]
    fn the_settings_default_is_the_default_only_when_nothing_else_sets_one() {
        let rules =
            profile("model-policies:\n  - {match: {alias: sonnet}}\n  - {match: {alias: opus}}");
        let list = ModelList::build(&rules, None, Some("opus"));
        assert_eq!(shape(&list), ["opus:default", "sonnet:backup"]);
        assert_eq!(
            list.default_entry().map(|entry| entry.layer),
            Some(PolicyLayer::Settings)
        );

        let own = profile("model: terra");
        let list = ModelList::build(&own, None, Some("opus"));
        assert_eq!(shape(&list), ["terra:default"]);
    }

    #[test]
    fn a_higher_models_line_does_not_bring_back_a_replaced_default() {
        let plain = profile("model: terra\nmodel-policies:\n  - {match: {alias: sonnet}}");
        let user = IndexMap::from([("a".to_string(), overlay(r#"model = "luna""#))]);
        let project = IndexMap::from([("a".to_string(), overlay(r#"models = ["...", "opus"]"#))]);
        let composed = overlay_agent_overlays(&user, &project);
        let list = ModelList::build(&plain, composed.get("a"), None);
        assert_eq!(
            shape(&list),
            ["luna:default", "sonnet:backup", "opus:backup"]
        );

        // And the other way round: `model` over a line takes the line's first entry.
        let user = IndexMap::from([("a".to_string(), overlay(r#"models = ["sol", "luna"]"#))]);
        let project = IndexMap::from([("a".to_string(), overlay(r#"model = "luna""#))]);
        let composed = overlay_agent_overlays(&user, &project);
        let list = ModelList::build(&plain, composed.get("a"), None);
        assert_eq!(shape(&list), ["luna:default"]);
    }

    #[test]
    fn a_replacing_line_keeps_what_the_layer_below_said_about_its_entries() {
        let plain = profile("models: [terra, sol]");
        let user = IndexMap::from([(
            "a".to_string(),
            overlay(
                "models = [{ model = \"sol\", effort = \"low\", when = \"proofs\" }, \"terra\"]",
            ),
        )]);
        let project = IndexMap::from([("a".to_string(), overlay(r#"models = ["sol", "luna"]"#))]);
        let composed = overlay_agent_overlays(&user, &project);
        let list = ModelList::build(&plain, composed.get("a"), None);
        assert_eq!(shape(&list), ["sol:default(proofs)", "luna:backup"]);
        let matched = list.match_policies(&[], "sol", Some("sol"));
        let overlay_rule = matched.layer(PolicyLayer::Overlay).expect("overlay rule");
        assert_eq!(overlay_rule.setting("effort").map(|(_, v)| v), Some("low"));
    }

    #[test]
    fn a_bare_entry_hides_no_rule_and_each_setting_comes_from_the_first_rule_that_sets_it() {
        let own = profile(
            "models: [terra, sol]\nmodel-policies:\n  - {match: {alias: sol}, override: {effort: low}}\n  - {match: {model-glob: 'so*'}, override: {effort: high, sandbox: read-only}}",
        );
        let over = overlay(
            "models = [\"sol\", \"terra\"]\n[[model-policies]]\nmatch = { alias = \"sol\" }\noverride = { approval = \"auto\" }",
        );
        let list = ModelList::build(&own, Some(&over), None);
        let matched = list.match_policies(&[], "sol-1", Some("sol"));
        let value = |layer, key| {
            matched
                .layer(layer)
                .and_then(|m| m.setting(key))
                .map(|(_, v)| v)
        };
        // The overlay's bare `sol` entry sets nothing and its rule sets approval only.
        assert_eq!(value(PolicyLayer::Overlay, "approval"), Some("auto"));
        assert_eq!(value(PolicyLayer::Overlay, "effort"), None);
        // The profile's entry sets nothing; its alias rule comes before the glob rule, and the
        // glob rule still supplies the settings the alias rule leaves unset.
        assert_eq!(value(PolicyLayer::Profile, "effort"), Some("low"));
        assert_eq!(value(PolicyLayer::Profile, "sandbox"), Some("read-only"));
    }

    #[test]
    fn an_on_request_entry_never_holds_the_default() {
        let own = profile("models: [opus, astra, sol, {model: fable, no-fallback: true}]");
        // Moving the default back leaves the on-request entry in front: the default is the first
        // entry that is not on request.
        let list = ModelList::build(
            &own,
            Some(&overlay(r#"models = ["...", "opus", "astra", "sol"]"#)),
            None,
        );
        assert_eq!(
            shape(&list),
            [
                "fable:on-request",
                "opus:default",
                "astra:backup",
                "sol:backup"
            ]
        );
        assert_eq!(
            list.default_entry().map(|entry| entry.token.as_str()),
            Some("opus")
        );
        // `model` replaces the default, not the on-request entry in front of it.
        let front = profile("models: [{model: fable, no-fallback: true}, opus, sol]");
        let list = ModelList::build(&front, Some(&overlay(r#"model = "luna""#)), None);
        assert_eq!(
            shape(&list),
            ["luna:default", "fable:on-request", "sol:backup"]
        );
        // A line's first entry is its default even when the model is on request below.
        let list = ModelList::build(&own, Some(&overlay(r#"models = ["fable", "..."]"#)), None);
        assert_eq!(
            list.default_entry().map(|entry| entry.token.as_str()),
            Some("fable")
        );
        // A list left with only on-request entries has no default, unless the settings name one.
        let only = overlay(r#"models = ["...", { model = "opus", no-fallback = true }]"#);
        let own = profile("models: [opus, {model: fable, no-fallback: true}]");
        let list = ModelList::build(&own, Some(&only), None);
        assert_eq!(shape(&list), ["fable:on-request", "opus:on-request"]);
        assert!(list.default_entry().is_none() && list.lost_default());
        let list = ModelList::build(&own, Some(&only), Some("sonnet"));
        assert_eq!(
            list.default_entry().map(|entry| entry.token.as_str()),
            Some("sonnet")
        );
    }

    #[test]
    fn a_bare_higher_entry_keeps_the_no_fallback_the_lower_one_set() {
        let own = profile("models: [terra, {model: fable, no-fallback: true}]");
        let over = overlay(r#"models = ["terra", "fable"]"#);
        let list = ModelList::build(&own, Some(&over), None);
        assert_eq!(shape(&list), ["terra:default", "fable:on-request"]);
        let over = overlay(r#"models = ["terra", { model = "fable", no-fallback = false }]"#);
        let list = ModelList::build(&own, Some(&over), None);
        assert_eq!(shape(&list), ["terra:default", "fable:backup"]);
    }
}
