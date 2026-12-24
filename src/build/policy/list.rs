//! The one ordered list of models an agent has, and the per-model settings rules beside it.
//!
//! Every consumer reads this list: the launch bundle, native agent emission, plugin builds,
//! `mars agents` and `mars models prompting`. None derives its own backups.

use mars_schema::agent::AgentProfile;
use mars_schema::model_policy::{
    ModelEntry, ModelPolicyMatchType, ModelPolicyOverride, ModelPolicyRule, ModelsItem,
};

use std::path::{Path, PathBuf};

use super::{MatchedModelPolicy, MatchedRule, PolicyLayer};
use crate::config::ListLayer;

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
    /// Whether a rule with this matcher and `value` applies to `canonical_id`, given the single
    /// `winning_name` chosen for the run across every file.
    fn matches(self, value: &str, canonical_id: &str, winning_name: Option<&str>) -> bool {
        match self {
            Self::Name | Self::Alias => winning_name == Some(value),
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
    /// The layer that wrote the entry, and for an overlay its file.
    pub layer: PolicyLayer,
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct Rule {
    matcher: Matcher,
    value: String,
    overrides: ModelPolicyOverride,
    file: Option<PathBuf>,
}

impl Rule {
    fn of(rule: &ModelPolicyRule, file: Option<PathBuf>) -> Self {
        Self {
            matcher: rule.match_type.into(),
            value: rule.match_value.clone(),
            overrides: rule.overrides.clone(),
            file,
        }
    }

    fn of_entry(entry: &ModelEntry, file: Option<PathBuf>) -> Self {
        Self {
            matcher: Matcher::Name,
            value: entry.model.clone(),
            overrides: entry.overrides.clone(),
            file,
        }
    }

    fn is_named(&self) -> bool {
        matches!(self.matcher, Matcher::Name | Matcher::Alias)
    }
}

/// An entry before roles are known.
#[derive(Debug, Clone)]
struct Draft {
    entry: ListEntry,
    no_fallback: bool,
    /// Stands for the harness's own choice of model, in the place a default would hold: a list
    /// the profile gives no default starts with it, and only an entry written in front of it
    /// becomes the default. It never reaches the list's entries.
    harness_picks: bool,
}

/// How the config files' lines left an agent's list with no default, so the harness picks its
/// model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LostDefault {
    /// Every entry left is on request.
    OnRequest,
    /// The lines dropped every model; a line of only drops and no `...` is a load error, so
    /// nothing else empties a list.
    Emptied,
}

/// The agent's list of models and the rules that set what runs with each.
#[derive(Debug, Clone, Default)]
pub(crate) struct ModelList {
    entries: Vec<ListEntry>,
    /// How the layers left a list that had a default without one, `None` when they did not.
    lost_default: Option<LostDefault>,
    /// Each config file's entries, then its `model-policies`, highest file first.
    overlay_rules: Vec<Rule>,
    /// The profile's `models` entries, then its `model-policies`.
    profile_rules: Vec<Rule>,
    /// The models the config files' lines drop, each once.
    dropped: Vec<String>,
}

impl ModelList {
    /// The list a launch of `agent` walks: its profile, each config file's model lines for it,
    /// and the project's `default_model` when neither sets a default.
    pub(crate) fn for_agent(
        config: &crate::config::EffectiveProjectConfig,
        agent: Option<&str>,
        profile: &AgentProfile,
    ) -> Self {
        Self::build(
            profile,
            agent.map_or(&[], |name| config.list_layers(name)),
            config.settings.default_model.as_deref(),
        )
    }

    /// The list of `profile` with each config file's `layers` applied, lowest first.
    ///
    /// A profile's own list is `models`, or its older spelling: `model` as the first entry
    /// (the default) and each concrete `model-policies` rule as a following entry. A rule that
    /// names the default again sets that entry's settings instead of adding one, and rules with
    /// no `model` leave the agent with no default. A layer's `model` puts that model first
    /// (making it the default and demoting any previous default to a backup, the same list as
    /// `models = [x, "..."]`); then its `models` replaces the list, or splices it in at `...`.
    /// `config_default` (`[settings] default_model`) is the default when no profile or layer
    /// sets one.
    ///
    /// The default is the first entry that is not on request ([`default_of`]), wherever the
    /// layers leave it; a list whose entries are all on request has none.
    pub(crate) fn build(
        profile: &AgentProfile,
        layers: &[ListLayer],
        config_default: Option<&str>,
    ) -> Self {
        let mut drafts = drafts_through(profile, layers);
        let mut profile_rules: Vec<Rule> = profile
            .models
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|e| Rule::of_entry(e, None))
            .collect();
        profile_rules.extend(profile.model_policies.iter().map(|r| Rule::of(r, None)));

        // Highest config file first; within each file, entries before `model-policies`.
        let overlay_rules = layers
            .iter()
            .rev()
            .flat_map(|layer| {
                let file = layer.file.clone();
                let entries =
                    layer.models.iter().flatten().filter_map(move |item| {
                        item.entry().map(|e| Rule::of_entry(e, file.clone()))
                    });
                let file2 = layer.file.clone();
                entries.chain(
                    layer
                        .model_policies
                        .iter()
                        .map(move |r| Rule::of(r, file2.clone())),
                )
            })
            .collect();

        let mut dropped: Vec<String> = Vec::new();
        for item in layers
            .iter()
            .flat_map(|layer| layer.models.iter().flatten())
        {
            if let ModelsItem::Drop(model) = item
                && !dropped.contains(model)
            {
                dropped.push(model.clone());
            }
        }

        if default_of(&drafts).is_none()
            && let Some(model) = config_default
                .map(str::trim)
                .filter(|model| !model.is_empty())
        {
            drafts.retain(|draft| draft.entry.token != model);
            drafts.insert(0, bare_draft(model, PolicyLayer::Settings, None));
        }
        let default = default_of(&drafts);
        let lost_default = if drafts.is_empty() {
            Some(LostDefault::Emptied)
        } else if drafts.iter().all(|draft| draft.no_fallback) {
            Some(LostDefault::OnRequest)
        } else {
            None
        };
        let entries = drafts
            .into_iter()
            .enumerate()
            .filter(|(_, draft)| !draft.harness_picks)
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
            dropped,
        }
    }

    /// The `models` line that, put in place of `own`'s `model` and `models` lines, leaves the
    /// list as `below` and `own` make it. `below` are the files under `own`'s, lowest first;
    /// `own` is the file's `ListLayer`, `None` when it has no model line for the agent. The
    /// line is built on the list `own` leaves (with its `model` applied), and replaces both
    /// `model` and `models`: because `model` keeps the list below intact, `...` brings back
    /// nothing `model` hid. A model the profile names twice (by alias and by model ID) is one
    /// entry, so the line passes the loader's checks.
    ///
    /// Every entry is spelled out, with what `own` itself wrote about it; what a lower file or
    /// the profile set flows through a bare entry, so a model on request below that this file made
    /// a backup (its `model` promoted it, say) says `no-fallback = false`. `own`'s drops stay as
    /// they are. `...` stays where the file follows the list
    /// below (no `models` line, or one with `...`): at the harness's pick when the list keeps
    /// it, else last; a line that replaces the list below gets none. The line opens with an item
    /// that is not on request, since a line's first entry is its default: on-request entries in
    /// front move just after it, which changes no launch.
    pub(crate) fn line_for(
        profile: &AgentProfile,
        below: &[ListLayer],
        own: Option<&ListLayer>,
    ) -> Vec<ModelsItem> {
        let list = drafts_through(profile, below.iter().chain(own));
        let below_list = drafts_through(profile, below);
        let on_request_below = |token: &str| {
            (below_list.iter()).any(|draft| draft.entry.token == token && draft.no_fallback)
        };
        let own_line = own.and_then(|own| own.models.as_deref());
        let follows = own_line.is_none_or(|items| items.contains(&ModelsItem::Rest));
        let own_entry = |token: &str| {
            own_line
                .into_iter()
                .flatten()
                .find_map(|item| item.entry().filter(|entry| entry.model == token))
        };
        let on_request = |item: &ModelsItem| {
            item.entry()
                .is_some_and(|entry| entry.no_fallback == Some(true))
        };

        let mut items: Vec<ModelsItem> = Vec::new();
        for draft in &list {
            if draft.harness_picks {
                if follows {
                    items.push(ModelsItem::Rest);
                }
                continue;
            }
            let token = draft.entry.token.as_str();
            // The profile can name a model twice, by alias and by model ID; a line names it once,
            // where the walk first meets it, unless only a later one is not on request.
            if let Some(at) = items
                .iter()
                .position(|item| item.entry().is_some_and(|entry| entry.model == token))
            {
                if draft.no_fallback || !on_request(&items[at]) {
                    continue;
                }
                items.remove(at);
            }
            let own = own_entry(token);
            // A bare entry takes the mark the model has below, so `false` needs saying where the
            // model is on request below (the file's `model` or its own `false` cleared it), and
            // where the file wrote it.
            let no_fallback = if draft.no_fallback {
                Some(true)
            } else if on_request_below(token) {
                Some(false)
            } else {
                own.and_then(|own| own.no_fallback)
                    .filter(|on_request| !on_request)
            };
            items.push(ModelsItem::Entry(ModelEntry {
                model: token.to_string(),
                when: own.and_then(|own| own.when.clone()),
                no_fallback,
                overrides: own.map(|own| own.overrides.clone()).unwrap_or_default(),
            }));
        }
        if follows && !items.contains(&ModelsItem::Rest) {
            items.push(ModelsItem::Rest);
        }
        if let Some(lead) = items.iter().position(|item| !on_request(item)) {
            let ahead: Vec<ModelsItem> = items.drain(..lead).collect();
            items.splice(1..1, ahead);
        }
        if let Some(ModelsItem::Entry(first)) = items.first_mut() {
            first.no_fallback = None;
        }
        // The file's drops stay as written, in front of `...`: one of a model the list below
        // lacks today still drops it when the package adds it later.
        let drops = own_line
            .into_iter()
            .flatten()
            .filter(|item| matches!(item, ModelsItem::Drop(_)));
        let at = (items.iter().position(|item| *item == ModelsItem::Rest)).unwrap_or(items.len());
        items.splice(at..at, drops.cloned());
        items
    }

    /// Every entry in order.
    pub(crate) fn entries(&self) -> &[ListEntry] {
        &self.entries
    }

    /// The models the config files drop from the list, whether or not it had them.
    pub(crate) fn dropped(&self) -> &[String] {
        &self.dropped
    }

    /// The entry an agent runs unless told otherwise; `None` when it has no default.
    pub(crate) fn default_entry(&self) -> Option<&ListEntry> {
        self.entries
            .iter()
            .find(|entry| entry.role == Role::Default)
    }

    /// Whether the agent's profile or `[agents.<name>]` overlay sets a default model
    /// (`[settings] default_model` does not count).
    pub(crate) fn agent_has_default(&self) -> bool {
        self.default_entry()
            .is_some_and(|entry| entry.layer != PolicyLayer::Settings)
    }

    /// How the layers left the agent, which had a default, with none, so the harness picks its
    /// model.
    pub(crate) fn lost_default(&self) -> Option<LostDefault> {
        self.lost_default
    }

    /// The rules of each layer that apply to `canonical_id`, ordered by precedence: higher file
    /// first, and within each file its entries before its `model-policies` rules.
    ///
    /// One name speaks for the whole run across every file: the name typed if any layer has an
    /// entry or alias rule for it, otherwise the first such name in precedence order that resolves
    /// to `canonical_id`. Model-ID and glob rules apply regardless of that name.
    pub(crate) fn match_policies(
        &self,
        settings: &[ModelPolicyRule],
        settings_file: Option<&Path>,
        canonical_id: &str,
        alias_token: Option<&str>,
        resolving_aliases: &[&str],
    ) -> MatchedPolicies {
        if canonical_id.is_empty() {
            return MatchedPolicies::default();
        }
        let settings_rules: Vec<Rule> = settings
            .iter()
            .map(|r| Rule::of(r, settings_file.map(Path::to_path_buf)))
            .collect();
        let all_rules = || {
            self.overlay_rules
                .iter()
                .chain(&self.profile_rules)
                .chain(&settings_rules)
        };
        let typed = alias_token.unwrap_or(canonical_id);
        let winning_name = if all_rules().any(|rule| {
            (rule.is_named() && alias_token == Some(rule.value.as_str()))
                || (rule.matcher == Matcher::Name && rule.value == canonical_id)
        }) {
            Some(typed)
        } else {
            all_rules().find_map(|rule| {
                (rule.is_named() && resolving_aliases.contains(&rule.value.as_str()))
                    .then_some(rule.value.as_str())
            })
        };
        let matching = |layer: PolicyLayer, rules: &[Rule]| {
            let matched: Vec<MatchedRule> = rules
                .iter()
                .enumerate()
                .filter(|(_, rule)| {
                    rule.matcher
                        .matches(&rule.value, canonical_id, winning_name)
                })
                .map(|(index, rule)| MatchedRule {
                    index,
                    name: rule.value.clone(),
                    file: rule.file.clone(),
                    overrides: rule.overrides.clone(),
                })
                .collect();
            (!matched.is_empty()).then_some(MatchedModelPolicy {
                layer,
                rules: matched,
            })
        };
        MatchedPolicies {
            overlay: matching(PolicyLayer::Overlay, &self.overlay_rules),
            profile: matching(PolicyLayer::Profile, &self.profile_rules),
            settings: matching(PolicyLayer::Settings, &settings_rules),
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

    /// Every matched rule that sets `append_instructions`, ordered lowest-priority first
    /// (settings < profile < user < project < local; within a file, rules before its entry) so
    /// folding produces the exact same precedence as scalar settings.
    pub(super) fn instruction_layers(
        &self,
        profile_file: Option<&str>,
    ) -> Vec<(
        &'static str,
        Option<String>,
        Option<String>,
        mars_schema::append_instructions::AppendInstructions,
    )> {
        let mut layers = Vec::new();
        for (layer, default_file) in [
            (self.settings.as_ref(), None),
            (self.profile.as_ref(), profile_file),
            (self.overlay.as_ref(), None),
        ] {
            let Some(matched) = layer else { continue };
            let source = matched.layer.field_source().label();
            for rule in matched.rules.iter().rev() {
                let Some(ai) = &rule.overrides.append_instructions else {
                    continue;
                };
                let file = rule
                    .file
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .or_else(|| default_file.map(str::to_string));
                layers.push((source, Some(rule.name.clone()), file, ai.clone()));
            }
        }
        layers
    }
}

/// An entry of a config file; what it leaves unset (`when`, `no-fallback`) is what the same
/// model has in the list below.
fn draft(
    entry: &ModelEntry,
    layer: PolicyLayer,
    file: Option<PathBuf>,
    below: Option<&Draft>,
) -> Draft {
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
            file,
        },
        no_fallback: entry
            .no_fallback
            .unwrap_or_else(|| below.is_some_and(|below| below.no_fallback)),
        harness_picks: false,
    }
}

/// A model named by a line, with nothing else said about it.
fn bare_draft(model: &str, layer: PolicyLayer, file: Option<PathBuf>) -> Draft {
    Draft {
        entry: ListEntry {
            token: model.to_string(),
            matcher: Matcher::Name,
            role: Role::Backup,
            when: None,
            layer,
            file,
        },
        no_fallback: false,
        harness_picks: false,
    }
}

/// Where the default is: the first entry not on request, unless that is the harness's own
/// choice. An on-request entry never holds the default, wherever a layer puts it; a list of only
/// on-request entries has none. Every role is decided here.
fn default_of(drafts: &[Draft]) -> Option<usize> {
    drafts
        .iter()
        .position(|draft| !draft.no_fallback)
        .filter(|&index| !drafts[index].harness_picks)
}

/// The profile's entries; with no default of its own, they follow the harness's choice.
fn profile_drafts(profile: &AgentProfile) -> Vec<Draft> {
    let mut drafts: Vec<Draft> = Vec::new();
    if let Some(models) = &profile.models {
        for entry in models {
            if !drafts.iter().any(|seen| seen.entry.token == entry.model) {
                drafts.push(draft(entry, PolicyLayer::Profile, None, None));
            }
        }
        // `no-fallback` on the first entry is a check error; the default is then the next one.
        return drafts;
    }

    let default = profile
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty());
    drafts.push(default.map_or_else(
        || Draft {
            harness_picks: true,
            ..bare_draft("", PolicyLayer::Profile, None)
        },
        |model| bare_draft(model, PolicyLayer::Profile, None),
    ));
    for rule in &profile.model_policies {
        let token = rule.match_value.trim();
        if rule.match_type == ModelPolicyMatchType::ModelGlob || token.is_empty() {
            continue;
        }
        // A rule for the default is its settings, `when` included.
        if default == Some(token) {
            if drafts[0].entry.when.is_none() {
                drafts[0].entry.when = rule.when.clone();
            }
            continue;
        }
        let matcher = Matcher::from(rule.match_type);
        let repeated = drafts
            .iter()
            .position(|seen| seen.entry.token == token && seen.entry.matcher == matcher);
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
                file: None,
            },
            no_fallback: rule.no_fallback,
            harness_picks: false,
        });
    }
    drafts
}

/// The profile's entries with each config file's model lines applied, lowest first: `model`,
/// then the same file's `models`.
fn drafts_through<'a>(
    profile: &AgentProfile,
    layers: impl IntoIterator<Item = &'a ListLayer>,
) -> Vec<Draft> {
    let mut drafts = profile_drafts(profile);
    for layer in layers {
        if let Some(model) = &layer.model {
            drafts = put_first(model, layer, drafts);
        }
        if let Some(items) = &layer.models {
            drafts = splice(items, layer, drafts);
        }
    }
    drafts
}

/// A config file's `models` applied to the list below it.
fn splice(items: &[ModelsItem], layer: &ListLayer, below: Vec<Draft>) -> Vec<Draft> {
    let named = |token: &str| items.iter().any(|item| item.model() == Some(token));
    // The line names each model once, kept or dropped, and holds `...` at most once (a load
    // error otherwise), and `...` leaves out what the line names, so no model appears twice and
    // a dropped one not at all.
    // A drop holds no place: the line's default is its first item that is not one.
    let lead = (items.iter()).position(|item| !matches!(item, ModelsItem::Drop(_)));
    let mut out: Vec<Draft> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item {
            ModelsItem::Entry(entry) => {
                let same = below.iter().find(|below| below.entry.token == entry.model);
                let mut added = draft(entry, PolicyLayer::Overlay, layer.file.clone(), same);
                // A line's first entry is the default it names (`no-fallback` there is a load
                // error), so it does not take up the on-request mark the model has below.
                if Some(index) == lead {
                    added.no_fallback = false;
                }
                out.push(added);
            }
            ModelsItem::Rest => out.extend(
                below
                    .iter()
                    .filter(|below| !named(&below.entry.token))
                    .cloned(),
            ),
            ModelsItem::Drop(_) => {}
        }
    }
    out
}

/// A config file's `model`: puts `model` first (making it the default) and keeps the list below
/// it, demoting any previous default to a backup — the same list as `models = [model, "..."]`.
fn put_first(model: &str, layer: &ListLayer, below: Vec<Draft>) -> Vec<Draft> {
    let items = [
        ModelsItem::Entry(ModelEntry {
            model: model.trim().to_string(),
            ..ModelEntry::default()
        }),
        ModelsItem::Rest,
    ];
    splice(&items, layer, below)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(frontmatter: &str) -> AgentProfile {
        mars_schema::agent::read(&format!("---\nname: a\n{frontmatter}\n---\nbody\n"))
            .fields
            .expect("profile")
    }

    /// One config file's `[agents.a]` table.
    fn overlay(toml: &str) -> Vec<ListLayer> {
        let overlay: crate::config::AgentOverlay = toml::from_str(toml).expect("overlay");
        ListLayer::of(crate::config::ConfigFile::Project, None, &overlay)
            .into_iter()
            .collect()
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
        let list = ModelList::build(&profile(REVIEWER), &[], None);
        assert_eq!(
            shape(&list),
            ["opus:default(review)", "sonnet:backup", "sol:on-request"]
        );
    }

    #[test]
    fn rules_without_a_model_leave_no_default() {
        let list = ModelList::build(
            &profile("model-policies:\n  - {match: {alias: sonnet}}"),
            &[],
            None,
        );
        assert_eq!(shape(&list), ["sonnet:backup"]);
        assert!(list.default_entry().is_none());
    }

    #[test]
    fn a_later_file_does_not_make_an_earlier_files_entry_the_default() {
        let own = profile("model-policies:\n  - {match: {alias: a}}");
        let user = overlay(r#"models = ["...", "x"]"#);
        let project = overlay(r#"models = ["...", { model = "a", no-fallback = true }]"#);
        let list = ModelList::build(&own, &[user, project].concat(), None);
        assert_eq!(shape(&list), ["x:backup", "a:on-request"]);
        assert!(list.default_entry().is_none() && list.lost_default().is_none());
    }

    #[test]
    fn an_on_request_rule_does_not_hide_a_later_backup() {
        let list = ModelList::build(
            &profile(
                "model-policies:\n  - {match: {alias: sol}, no-fallback: true}\n  - {match: {alias: sonnet}}\n  - {match: {alias: sol}}",
            ),
            &[],
            None,
        );
        assert_eq!(shape(&list), ["sonnet:backup", "sol:backup"]);
    }

    #[test]
    fn an_overlay_model_goes_first_and_keeps_the_previous_default_as_backup() {
        let plain = profile("model: terra\nmodel-policies:\n  - {match: {alias: sonnet}}");
        let list = ModelList::build(&plain, &overlay(r#"model = "luna""#), None);
        assert_eq!(
            shape(&list),
            ["luna:default", "terra:backup", "sonnet:backup"]
        );

        // The previous default becomes the first backup and keeps its `when` and settings.
        let list = ModelList::build(&profile(REVIEWER), &overlay(r#"model = "luna""#), None);
        assert_eq!(
            shape(&list),
            [
                "luna:default",
                "opus:backup(review)",
                "sonnet:backup",
                "sol:on-request"
            ]
        );
        // Naming the default again deduplicates it and keeps its `when`.
        let list = ModelList::build(&profile(REVIEWER), &overlay(r#"model = "opus""#), None);
        assert_eq!(
            shape(&list),
            ["opus:default(review)", "sonnet:backup", "sol:on-request"]
        );
        // Promoting an on-request model makes it the default, keeps the old default as backup,
        // and preserves both entries' settings and `when`.
        let rich = profile(
            "models:\n  - {model: opus, effort: high, when: review}\n  - {model: sol, effort: low, when: proofs, no-fallback: true}",
        );
        let list = ModelList::build(&rich, &overlay(r#"model = "sol""#), None);
        assert_eq!(shape(&list), ["sol:default(proofs)", "opus:backup(review)"]);
        let setting = |alias: &str| {
            list.match_policies(&[], None, alias, Some(alias), &[alias])
                .layer(PolicyLayer::Profile)
                .and_then(|m| m.setting("effort"))
                .map(|(_, v)| v.to_string())
        };
        assert_eq!(setting("sol").as_deref(), Some("low"));
        assert_eq!(setting("opus").as_deref(), Some("high"));
    }

    #[test]
    fn a_splice_drops_the_models_its_line_names() {
        let plain = profile("models: [terra, luna, sol, sonnet]");
        let list = ModelList::build(&plain, &overlay(r#"models = ["luna", "sol", "..."]"#), None);
        assert_eq!(
            shape(&list),
            [
                "luna:default",
                "sol:backup",
                "terra:backup",
                "sonnet:backup"
            ]
        );
        // A drop takes its model out of what `...` brings, wherever it stands in the line; a
        // dropped default leaves the next entry the default, and a drop of a model the list
        // lacks does nothing.
        let line =
            r#"models = [{ model = "terra", drop = true }, "...", { model = "x", drop = true }]"#;
        let list = ModelList::build(&plain, &overlay(line), None);
        assert_eq!(
            shape(&list),
            ["luna:default", "sol:backup", "sonnet:backup"]
        );
        assert_eq!(list.dropped(), ["terra", "x"]);
        // A higher file that names the model adds it back.
        let layers = [overlay(line), overlay(r#"models = ["...", "terra"]"#)].concat();
        let list = ModelList::build(&plain, &layers, None);
        assert_eq!(
            shape(&list),
            [
                "luna:default",
                "sol:backup",
                "sonnet:backup",
                "terra:backup"
            ]
        );
        // A drop in front holds no place: the line's first entry is still its default.
        let line = r#"models = [{ model = "terra", drop = true }, "sonnet", "..."]"#;
        let list = ModelList::build(&plain, &overlay(line), None);
        assert_eq!(shape(&list)[0], "sonnet:default");
        // What a line may not hold with drops in it.
        let problems = |line: &str| {
            let items = overlay(line)[0].models.clone().unwrap_or_default();
            mars_schema::model_policy::list_problems(&items)
                .into_iter()
                .map(|problem| problem.code)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            problems(r#"models = [{ model = "a", drop = true }]"#),
            ["models.empty"]
        );
        assert_eq!(
            problems(r#"models = ["a", { model = "a", drop = true }, "..."]"#),
            ["models.duplicate"]
        );
        assert_eq!(
            problems(
                r#"models = [{ model = "a", drop = true }, { model = "b", no-fallback = true }, "..."]"#
            ),
            ["models.default-no-fallback"]
        );
        assert!(problems(r#"models = [{ model = "a", drop = true }, "..."]"#).is_empty());
    }

    #[test]
    fn the_settings_default_is_the_default_only_when_nothing_else_sets_one() {
        let rules =
            profile("model-policies:\n  - {match: {alias: sonnet}}\n  - {match: {alias: opus}}");
        let list = ModelList::build(&rules, &[], Some("opus"));
        assert_eq!(shape(&list), ["opus:default", "sonnet:backup"]);
        assert_eq!(
            list.default_entry().map(|entry| entry.layer),
            Some(PolicyLayer::Settings)
        );

        let own = profile("model: terra");
        let list = ModelList::build(&own, &[], Some("opus"));
        assert_eq!(shape(&list), ["terra:default"]);
    }

    #[test]
    fn model_and_models_across_layers_keep_the_previous_default() {
        let plain = profile("model: terra\nmodel-policies:\n  - {match: {alias: sonnet}}");
        let layers = [
            overlay(r#"model = "luna""#),
            overlay(r#"models = ["...", "opus"]"#),
        ]
        .concat();
        let list = ModelList::build(&plain, &layers, None);
        assert_eq!(
            shape(&list),
            [
                "luna:default",
                "terra:backup",
                "sonnet:backup",
                "opus:backup"
            ]
        );

        // And the other way round: `model` over a line promotes its entry and keeps the old default.
        let layers = [
            overlay(r#"models = ["sol", "luna"]"#),
            overlay(r#"model = "luna""#),
        ]
        .concat();
        let list = ModelList::build(&plain, &layers, None);
        assert_eq!(shape(&list), ["luna:default", "sol:backup"]);
    }

    #[test]
    fn a_replacing_line_keeps_what_the_layer_below_said_about_its_entries() {
        let plain = profile("models: [terra, sol]");
        let layers = [
            overlay(
                "models = [{ model = \"sol\", effort = \"low\", when = \"proofs\" }, \"terra\"]",
            ),
            overlay(r#"models = ["sol", "luna"]"#),
        ]
        .concat();
        let list = ModelList::build(&plain, &layers, None);
        assert_eq!(shape(&list), ["sol:default(proofs)", "luna:backup"]);
        let matched = list.match_policies(&[], None, "sol", Some("sol"), &["sol"]);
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
        let list = ModelList::build(&own, &over, None);
        let matched = list.match_policies(&[], None, "sol-1", Some("sol"), &["sol"]);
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
            &overlay(r#"models = ["...", "opus", "astra", "sol"]"#),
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
        // `model` goes in front and demotes the default to a backup, leaving an on-request entry
        // on request.
        let front = profile("models: [{model: fable, no-fallback: true}, opus, sol]");
        let list = ModelList::build(&front, &overlay(r#"model = "luna""#), None);
        assert_eq!(
            shape(&list),
            [
                "luna:default",
                "fable:on-request",
                "opus:backup",
                "sol:backup"
            ]
        );
        // A line's first entry is its default even when the model is on request below.
        let list = ModelList::build(&own, &overlay(r#"models = ["fable", "..."]"#), None);
        assert_eq!(
            list.default_entry().map(|entry| entry.token.as_str()),
            Some("fable")
        );
        // A list left with only on-request entries has no default, unless the settings name one.
        let only = overlay(r#"models = ["...", { model = "opus", no-fallback = true }]"#);
        let own = profile("models: [opus, {model: fable, no-fallback: true}]");
        let list = ModelList::build(&own, &only, None);
        assert_eq!(shape(&list), ["fable:on-request", "opus:on-request"]);
        assert!(list.default_entry().is_none());
        assert_eq!(list.lost_default(), Some(LostDefault::OnRequest));
        let list = ModelList::build(&own, &only, Some("sonnet"));
        assert_eq!(
            list.default_entry().map(|entry| entry.token.as_str()),
            Some("sonnet")
        );
    }

    #[test]
    fn a_higher_files_rules_decide_before_a_lower_files_entries() {
        let own = profile("models: [opus, sonnet]");
        let user = overlay(
            r#"models = [{ model = "opus", effort = "low" }, { model = "sonnet", effort = "high", sandbox = "read-only" }, "...", { model = "luna", no-fallback = true }]"#,
        );
        let project = overlay(
            "models = [\"...\", \"luna\"]\n[[model-policies]]\nmatch = { alias = \"sonnet\" }\noverride = { effort = \"low\" }\n[[model-policies]]\nmatch = { model-glob = \"claude-opus*\" }\noverride = { effort = \"high\" }",
        );
        let list = ModelList::build(&own, &[user, project].concat(), None);
        // The project's bare `luna` stays on request, as the user's entry set it.
        assert_eq!(
            shape(&list),
            ["opus:default", "sonnet:backup", "luna:on-request"]
        );
        let overlay_value = |model_id: &str, alias: &str, key: &str| {
            list.match_policies(&[], None, model_id, Some(alias), &[alias])
                .layer(PolicyLayer::Overlay)
                .and_then(|m| m.setting(key))
                .map(|(_, v)| v.to_string())
        };
        // The project's glob and alias rules come before the user's entries...
        let opus_effort = overlay_value("claude-opus-4-6", "opus", "effort");
        assert_eq!(opus_effort.as_deref(), Some("high"));
        let sonnet_effort = overlay_value("claude-sonnet-4-5", "sonnet", "effort");
        assert_eq!(sonnet_effort.as_deref(), Some("low"));
        // ...and the user's entry still sets what no project rule does.
        let sonnet_sandbox = overlay_value("claude-sonnet-4-5", "sonnet", "sandbox");
        assert_eq!(sonnet_sandbox.as_deref(), Some("read-only"));
    }

    #[test]
    fn a_bare_higher_entry_keeps_the_no_fallback_the_lower_one_set() {
        let own = profile("models: [terra, {model: fable, no-fallback: true}]");
        let over = overlay(r#"models = ["terra", "fable"]"#);
        let list = ModelList::build(&own, &over, None);
        assert_eq!(shape(&list), ["terra:default", "fable:on-request"]);
        let over = overlay(r#"models = ["terra", { model = "fable", no-fallback = false }]"#);
        let list = ModelList::build(&own, &over, None);
        assert_eq!(shape(&list), ["terra:default", "fable:backup"]);
    }

    /// `shape` with the on-request entries taken out and listed after, sorted: their place in
    /// the list changes no launch. A model named twice, by alias and by model ID, counts once.
    fn launch_shape(list: &ModelList) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let (mut on_request, mut walked): (Vec<String>, Vec<String>) = shape(list)
            .into_iter()
            .filter(|entry| seen.insert(entry.split(':').next().unwrap_or_default().to_string()))
            .partition(|entry| entry.contains(":on-request"));
        on_request.sort();
        walked.extend(on_request);
        walked
    }

    /// Each file's printed line, through TOML, in place of the file's own `model` and `models`:
    /// the list, and the list every file above builds on it, launch the same.
    fn assert_round_trips(frontmatter: &str, files: &[&str]) -> Vec<String> {
        let own = profile(frontmatter);
        let layers: Vec<Option<ListLayer>> = files
            .iter()
            .map(|toml| overlay(toml).into_iter().next())
            .collect();
        let present: Vec<ListLayer> = layers.iter().flatten().cloned().collect();
        let expected = launch_shape(&ModelList::build(&own, &present, None));
        let mut printed = Vec::new();
        for (at, layer) in layers.iter().enumerate() {
            let below: Vec<ListLayer> = layers[..at].iter().flatten().cloned().collect();
            let line = ModelList::line_for(&own, &below, layer.as_ref());
            let problems = mars_schema::model_policy::list_problems(&line);
            assert!(problems.is_empty(), "{problems:?} in {line:?}");
            #[derive(serde::Serialize)]
            struct Line<'a> {
                models: &'a [ModelsItem],
            }
            let text = toml::to_string(&Line { models: &line }).expect("toml");
            printed.push(text.trim().to_string());
            let mut pasted = layer.clone().unwrap_or_default();
            pasted.model = None;
            pasted.models = overlay(&text)[0].models.clone();
            let mut stack = below;
            stack.push(pasted);
            stack.extend(layers[at + 1..].iter().flatten().cloned());
            let list = ModelList::build(&own, &stack, None);
            assert_eq!(launch_shape(&list), expected, "file {at}: {text}");
        }
        printed
    }

    #[test]
    fn a_printed_line_in_place_of_its_files_line_launches_the_same() {
        // The printed line replaces `model`: `model` kept the old default as a backup, so `...`
        // brings back nothing it hid.
        let printed = assert_round_trips("models: [opus, sonnet]", &[r#"model = "luna""#]);
        assert_eq!(printed, [r#"models = ["luna", "opus", "sonnet", "..."]"#]);
        // A line with no `...` replaces the list below, and so does the printed one.
        let printed = assert_round_trips("models: [opus, sonnet]", &[r#"models = ["a", "b"]"#]);
        assert_eq!(printed, [r#"models = ["a", "b"]"#]);
        // No default in the profile: `...` holds the harness's pick in front.
        let printed = assert_round_trips(
            "model-policies:\n  - {match: {alias: sonnet}}",
            &["", r#"models = ["...", "x"]"#, ""],
        );
        assert_eq!(printed[0], r#"models = ["...", "sonnet"]"#);
        assert_eq!(printed[1], r#"models = ["...", "sonnet", "x"]"#);
        // An on-request entry in front moves after the default, and says it is on request.
        let printed = assert_round_trips(
            "models: [opus, sol, {model: fable, no-fallback: true}]",
            &[r#"models = ["...", "opus", "sol"]"#, r#"model = "luna""#],
        );
        assert_eq!(
            printed[0],
            r#"models = ["opus", { model = "fable", no-fallback = true }, "sol", "..."]"#
        );
        assert_eq!(
            printed[1],
            r#"models = ["luna", { model = "fable", no-fallback = true }, "opus", "sol", "..."]"#
        );
        // What the file wrote about its entries stays; what is below flows through bare ones.
        let printed = assert_round_trips(
            "models: [terra, {model: fable, no-fallback: true}]\nmodel-policies:\n  - {match: {alias: terra}, when: proofs}",
            &[
                r#"models = [{ model = "sol", effort = "low", when = "math" }, "..."]"#,
                r#"model = "fable""#,
                r#"models = ["...", { model = "sol", no-fallback = false }, "luna"]"#,
            ],
        );
        assert_eq!(
            printed[0],
            r#"models = [{ model = "sol", when = "math", effort = "low" }, "terra", { model = "fable", no-fallback = true }, "..."]"#
        );
        // The file's `model` promoted `fable` and demoted `sol`, the default below it, to backup.
        assert_eq!(printed[1], r#"models = ["fable", "sol", "terra", "..."]"#);
        assert_eq!(
            printed[2],
            r#"models = ["fable", "terra", { model = "sol", no-fallback = false }, "luna", "..."]"#
        );
        // A `model` that promotes an on-request entry clears its mark: the printed line, which
        // replaces `model`, says so, since a bare entry takes the mark back from below.
        let printed = assert_round_trips(
            "models: [opus, {model: fable, no-fallback: true}]",
            &["model = \"fable\"\nmodels = [\"opus\", \"...\"]"],
        );
        assert_eq!(
            printed,
            [r#"models = ["opus", { model = "fable", no-fallback = false }, "..."]"#]
        );
        // REVIEWER: a profile rule's `when` and on-request mark flow through.
        assert_round_trips(REVIEWER, &[r#"models = ["sonnet", "..."]"#, ""]);
        // A model the profile names by alias and by model ID is one entry of the line.
        let printed = assert_round_trips(
            "model: opus\nmodel-policies:\n  - {match: {alias: sonnet}}\n  - {match: {model: sonnet}}",
            &[""],
        );
        assert_eq!(printed, [r#"models = ["opus", "sonnet", "..."]"#]);
        // A file's drops stay as written, in front of `...`, its drop of a model the list lacks
        // too; a higher file's line still builds on the list without the dropped model.
        let printed = assert_round_trips(
            "models: [opus, sonnet, neon]",
            &[
                r#"models = [{ model = "neon", drop = true }, "...", { model = "x", drop = true }]"#,
                r#"models = ["...", "luna"]"#,
            ],
        );
        assert_eq!(
            printed[0],
            r#"models = ["opus", "sonnet", { model = "neon", drop = true }, { model = "x", drop = true }, "..."]"#
        );
        assert_eq!(printed[1], r#"models = ["opus", "sonnet", "luna", "..."]"#);
    }

    #[test]
    fn one_name_per_run_never_mixes_aliases_and_entry_beats_glob_for_effort_and_text() {
        // Finding 1: two aliases pinned to the same model never mix settings.
        let p1 = profile(
            "models:\n  - sonnet\n  - {model: terra, effort: high}\n  - {model: earth, approval: never, sandbox: danger-full-access}",
        );
        let list1 = ModelList::build(&p1, &[], None);
        for alias_token in [Some("terra"), None] {
            let m =
                list1.match_policies(&[], None, "gpt-6.1-terra", alias_token, &["terra", "earth"]);
            let prof = m.layer(PolicyLayer::Profile).expect("profile match");
            assert_eq!(prof.setting("effort").map(|(_, v)| v), Some("high"));
            assert_eq!(prof.setting("approval"), None);
            assert_eq!(prof.setting("sandbox"), None);
        }

        // Findings 2 & 3a: entry beats glob for both effort and append_instructions, whether run
        // by alias or by full model ID.
        let p2 = profile(
            "models:\n  - {model: terra, effort: high, append-instructions: PROFILE-ENTRY}\nmodel-policies:\n  - match: {model-glob: 'gpt-*'}\n    override: {effort: low, append-instructions: PROFILE-GLOB}",
        );
        let list2 = ModelList::build(&p2, &[], None);
        for alias_token in [Some("terra"), None] {
            let m =
                list2.match_policies(&[], None, "gpt-6.1-terra", alias_token, &["terra", "earth"]);
            let prof = m.layer(PolicyLayer::Profile).expect("profile match");
            assert_eq!(prof.setting("effort").map(|(_, v)| v), Some("high"));
            let (pieces, replaced) = crate::build::policy::execution::fold_instruction_layers(
                &m.instruction_layers(Some("prober.md")),
            );
            assert_eq!(
                pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
                ["PROFILE-ENTRY"]
            );
            assert_eq!(replaced.len(), 1);
            assert_eq!(replaced[0].text, "PROFILE-GLOB");
        }

        // Cross-file one-name-per-run (entries): profile has `terra` (read-only), `mars.toml` has
        // `earth` (full access), both pinned to `gpt-6.1-terra`. Typing `terra` keeps only
        // `terra` across every file; typing the full ID picks the first resolving name in
        // precedence order (`earth` in `mars.toml`) and never mixes `terra` into it.
        let p_cross = profile("models:\n  - {model: terra, effort: high, sandbox: read-only}");
        let proj_entries = ListLayer::of(
            crate::config::ConfigFile::Project,
            Some(PathBuf::from("mars.toml")),
            &toml::from_str::<crate::config::AgentOverlay>(
                r#"models = ["...", { model = "earth", approval = "never", sandbox = "danger-full-access" }]"#,
            )
            .unwrap(),
        )
        .unwrap();
        let list_cross = ModelList::build(&p_cross, &[proj_entries], None);
        let m_terra = list_cross.match_policies(
            &[],
            None,
            "gpt-6.1-terra",
            Some("terra"),
            &["earth", "terra"],
        );
        assert!(m_terra.layer(PolicyLayer::Overlay).is_none());
        let prof = m_terra.layer(PolicyLayer::Profile).expect("profile match");
        assert_eq!(prof.setting("effort").map(|(_, v)| v), Some("high"));
        assert_eq!(prof.setting("sandbox").map(|(_, v)| v), Some("read-only"));
        assert_eq!(prof.setting("approval"), None);

        let m_full =
            list_cross.match_policies(&[], None, "gpt-6.1-terra", None, &["earth", "terra"]);
        let over = m_full.layer(PolicyLayer::Overlay).expect("overlay match");
        assert_eq!(over.setting("approval").map(|(_, v)| v), Some("never"));
        assert_eq!(
            over.setting("sandbox").map(|(_, v)| v),
            Some("danger-full-access")
        );
        assert!(m_full.layer(PolicyLayer::Profile).is_none());

        // Cross-file one-name-per-run (alias rules): user config has `alias = "terra"`, project
        // has `alias = "earth"`. Typing `terra` uses only `terra` (user); typing full ID uses
        // only `earth` (project, higher precedence).
        let user = ListLayer::of(
            crate::config::ConfigFile::User,
            Some(PathBuf::from("user.toml")),
            &toml::from_str::<crate::config::AgentOverlay>(
                "[[model-policies]]\nmatch = { alias = \"terra\" }\noverride = { effort = \"medium\", sandbox = \"read-only\", append-instructions = \"USER\" }",
            )
            .unwrap(),
        )
        .unwrap();
        let project = ListLayer::of(
            crate::config::ConfigFile::Project,
            Some(PathBuf::from("mars.toml")),
            &toml::from_str::<crate::config::AgentOverlay>(
                "[[model-policies]]\nmatch = { alias = \"earth\" }\noverride = { effort = \"max\", approval = \"never\", sandbox = \"danger-full-access\", append-instructions = \"PROJECT\" }",
            )
            .unwrap(),
        )
        .unwrap();
        let list3 = ModelList::build(&profile("models: [terra]"), &[user, project], None);
        let m_alias_terra = list3.match_policies(
            &[],
            None,
            "gpt-6.1-terra",
            Some("terra"),
            &["earth", "terra"],
        );
        let over_t = m_alias_terra
            .layer(PolicyLayer::Overlay)
            .expect("overlay match");
        assert_eq!(over_t.setting("effort").map(|(_, v)| v), Some("medium"));
        assert_eq!(over_t.setting("sandbox").map(|(_, v)| v), Some("read-only"));
        assert_eq!(over_t.setting("approval"), None);
        let (pieces_t, _) = crate::build::policy::execution::fold_instruction_layers(
            &m_alias_terra.instruction_layers(None),
        );
        assert_eq!(
            pieces_t.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
            ["USER"]
        );

        let m_alias_full =
            list3.match_policies(&[], None, "gpt-6.1-terra", None, &["earth", "terra"]);
        let over_f = m_alias_full
            .layer(PolicyLayer::Overlay)
            .expect("overlay match");
        assert_eq!(over_f.setting("effort").map(|(_, v)| v), Some("max"));
        assert_eq!(over_f.setting("approval").map(|(_, v)| v), Some("never"));
        assert_eq!(
            over_f.setting("sandbox").map(|(_, v)| v),
            Some("danger-full-access")
        );
        let (pieces_f, _) = crate::build::policy::execution::fold_instruction_layers(
            &m_alias_full.instruction_layers(None),
        );
        assert_eq!(
            pieces_f.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
            ["PROJECT"]
        );
    }

    #[test]
    fn append_instructions_splices_across_files_and_tracks_replaced_pieces() {
        let p = profile("models:\n  - {model: terra, append-instructions: PROFILE}");
        let user = ListLayer::of(
            crate::config::ConfigFile::User,
            Some(PathBuf::from("user.toml")),
            &toml::from_str::<crate::config::AgentOverlay>(
                "models = [{ model = \"terra\", append-instructions = [\"...\", \"USER\"] }]",
            )
            .unwrap(),
        )
        .unwrap();
        let project = ListLayer::of(
            crate::config::ConfigFile::Project,
            Some(PathBuf::from("mars.toml")),
            &toml::from_str::<crate::config::AgentOverlay>(
                "models = [{ model = \"terra\", append-instructions = [\"...\", \"PROJECT\"] }]",
            )
            .unwrap(),
        )
        .unwrap();
        let settings_rules: Vec<ModelPolicyRule> = vec![
            toml::from_str(
                "match = { model = \"gpt-6.1-terra\" }\noverride = { append-instructions = \"SETTINGS\" }",
            )
            .unwrap(),
        ];
        let list = ModelList::build(&p, &[user, project], None);
        let m = list.match_policies(
            &settings_rules,
            Some(Path::new("settings.toml")),
            "gpt-6.1-terra",
            Some("terra"),
            &["terra"],
        );
        let (pieces, replaced) = crate::build::policy::execution::fold_instruction_layers(
            &m.instruction_layers(Some("prober.md")),
        );
        // Profile's plain string replaces settings; user and project splice after profile.
        assert_eq!(
            pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
            ["PROFILE", "USER", "PROJECT"]
        );
        assert_eq!(pieces[0].file.as_deref(), Some("prober.md"));
        assert_eq!(pieces[1].file.as_deref(), Some("user.toml"));
        assert_eq!(pieces[2].file.as_deref(), Some("mars.toml"));
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].text, "SETTINGS");
        assert_eq!(replaced[0].file.as_deref(), Some("settings.toml"));
        assert_eq!(replaced[0].replaced_by.as_deref(), Some("prober.md"));
    }

    #[test]
    fn native_profile_matches_launch_append_instructions_and_skips_agy() {
        use crate::compiler::agents::lower::{NativeModel, lower_for_harness_with_instructions};
        use crate::models::{ModelAlias, ModelsCache};
        use indexmap::IndexMap;
        use mars_schema::HarnessId;

        let p = profile("models:\n  - {model: terra, append-instructions: ENTRY}");
        let list = ModelList::build(&p, &[], None);
        let mut dep_aliases = IndexMap::new();
        dep_aliases.insert(
            "terra".to_string(),
            toml::from_str::<ModelAlias>(
                "model = \"gpt-6.1-terra\"\nappend_instructions = \"TERRA-FIRST\"",
            )
            .unwrap(),
        );
        dep_aliases.insert(
            "earth".to_string(),
            toml::from_str::<ModelAlias>(
                "model = \"gpt-6.1-terra\"\nappend_instructions = \"EARTH-SECOND\"",
            )
            .unwrap(),
        );
        let cache = ModelsCache::default();
        let empty_layers = IndexMap::new();
        let model_ref = crate::build::policy::ModelRef {
            token: "terra",
            canonical_id: "gpt-6.1-terra",
            alias: dep_aliases.get("terra"),
        };
        let resolved_native = crate::build::policy::profile_for_model(
            &p,
            None,
            &list,
            &dep_aliases,
            &dep_aliases,
            &empty_layers,
            &[],
            None,
            Some(model_ref),
            &cache,
            &crate::build::policy::EffortRoute {
                harness: HarnessId::Codex,
                catalog: &cache.catalog,
            },
        );
        // Same inputs as a launch bundle:
        let resolving = crate::build::policy::execution::resolving_alias_names(
            &dep_aliases,
            "gpt-6.1-terra",
            &cache,
            Some("terra"),
        );
        let matched = list.match_policies(&[], None, "gpt-6.1-terra", Some("terra"), &resolving);
        let launch_ai = crate::build::policy::execution::resolve_append_instructions(
            &dep_aliases,
            &empty_layers,
            &resolving,
            Some("prober"),
            None,
            None,
            &matched,
        );
        assert_eq!(
            resolved_native.append_instructions,
            crate::build::policy::execution::join_instruction_pieces(&launch_ai.pieces)
        );
        assert_eq!(
            resolved_native.append_instructions.as_deref(),
            Some("EARTH-SECOND\n\nTERRA-FIRST\n\nENTRY")
        );

        let codex = String::from_utf8(
            lower_for_harness_with_instructions(
                HarnessId::Codex,
                &resolved_native.profile,
                "# Body",
                &NativeModel::Set("gpt-6.1-terra".into()),
                resolved_native.append_instructions.as_deref(),
            )
            .bytes,
        )
        .unwrap();
        assert!(codex.contains("EARTH-SECOND\n\nTERRA-FIRST\n\nENTRY"));

        let agy = String::from_utf8(
            lower_for_harness_with_instructions(
                HarnessId::Agy,
                &resolved_native.profile,
                "# Body",
                &NativeModel::Clear,
                resolved_native.append_instructions.as_deref(),
            )
            .bytes,
        )
        .unwrap();
        assert!(!agy.contains("TERRA-FIRST") && !agy.contains("ENTRY"));
    }
}
