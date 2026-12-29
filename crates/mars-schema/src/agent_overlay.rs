//! An Agent's own fields with the `[agents.<name>]` and `[package.agents.<name>]` layers above it.
//!
//! [`ComposedOverlay`] is the CLI's fold of the config files' overlays; [`compose_agent`] (the WASM
//! `composeAgent`) applies the same fold, the same model list ([`ModelList`]) and the same tool
//! rules ([`effective_tools`]) to an Agent, so a JavaScript caller never composes a layer itself.

use std::borrow::Borrow;
use std::path::PathBuf;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::agent::{AgentProfile, EffortRequest};
use crate::append_instructions::{Layer, ResolvedInstructions};
use crate::config::{AgentOverlay, SubagentList};
use crate::config_layers::{AgentRules, AliasView, ConfigLayers};
use crate::effective_tools::effective_tools;
use crate::frontmatter::SkillsSpec;
use crate::model_list::{ListLayer, LostDefault, ModelList, Role};
use crate::model_policy::{ModelPolicyMatchType, ModelPolicyRule, ModelsItem};
use crate::model_rules::{MatchedPolicies, Matcher, ModelName, PolicyLayer};
use crate::name_list::NameList;
use crate::network::{NetworkHost, NetworkPolicy};
use crate::permission_set::{PermissionSet, compose_permission_sets};
use crate::skill_graph::Declared;
use crate::skill_overlay::AgentSkillsOverlay;
use crate::tool_policy::{EffectiveToolPolicy, ToolRule};
use crate::tool_rule_map::ToolRuleMap;

/// An agent's overlay composed across the config files: every field but the model lines and
/// `append_instructions`, which stay with their file ([`ListLayer`], [`ConfigLayers`]) so nothing
/// can read a merged copy of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComposedOverlay {
    pub description: Option<String>,
    pub harness: Option<String>,
    pub effort: Option<EffortRequest>,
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
    /// The files' `skills` tables as one, to apply to the agent's own.
    pub skills: AgentSkillsOverlay,
    /// The files' `subagents` lists as one.
    pub subagents: Option<SubagentList>,
}

impl ComposedOverlay {
    /// This overlay with a higher layer's on top, field by field: a field the higher layer leaves
    /// unset stays what the lower one set. Host sets and tool rules compose by their own rules.
    /// `file` is the higher layer's.
    pub fn under(&self, higher: &AgentOverlay, file: Option<&PathBuf>) -> Self {
        Self {
            description: higher
                .description
                .clone()
                .or_else(|| self.description.clone()),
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
            skills: (higher.skills.as_ref())
                .map_or_else(|| self.skills.clone(), |skills| skills.over(&self.skills)),
            subagents: NameList::stack(higher.subagents.as_ref(), self.subagents.as_ref()),
        }
    }

    /// Gives the agent its effective `skills` and `subagents`: its own with the files' `skills` on
    /// top, then what the skills it loads declare ([`AgentSkillsOverlay::expand`]), then the files'
    /// `subagents`. That comes last, so `subagents = []` also clears what a skill offers.
    pub fn apply_lists<D: Borrow<Declared>>(
        &self,
        profile: &mut AgentProfile,
        also_load: &[String],
        skills: impl FnMut(&str) -> Option<D>,
    ) {
        let expanded = (self.skills).expand(&Declared::from(&*profile), also_load, skills);
        profile.skills = expanded.skills;
        profile.subagents = NameList::apply(self.subagents.as_ref(), &expanded.subagents);
    }
}

impl From<&AgentOverlay> for ComposedOverlay {
    /// One file's overlay alone.
    fn from(overlay: &AgentOverlay) -> Self {
        Self::default().under(overlay, None)
    }
}

/// The Agent's own fields `composeAgent` reads: any of the `fields` `read` returns for
/// `agents/<name>.md`. A key left out is one the file leaves out; other keys are not read.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AgentBase {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub models: Option<Vec<ModelsItem>>,
    #[serde(default, rename = "model-policies")]
    pub model_policies: Vec<ModelPolicyRule>,
    #[serde(default)]
    pub effort: Option<EffortRequest>,
    #[serde(default)]
    pub skills: Option<SkillsSpec>,
    #[serde(default)]
    pub subagents: Vec<String>,
    #[serde(default)]
    pub tools: Vec<ToolRule>,
    #[serde(default, rename = "model-invocable")]
    pub model_invocable: Option<bool>,
    #[serde(default, rename = "user-invocable")]
    pub user_invocable: Option<bool>,
}

/// An Agent as its layers leave it: what `composeAgent` returns.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComposedAgent {
    /// The list's entries in order, then each `model-glob` rule (an overlay's above the profile's),
    /// which names no model to run and only sets what a model it matches runs with.
    pub models: Vec<ComposedModelEntry>,
    /// Whether the list has a default: its first entry that is not on request. Without one the
    /// harness picks the model, ahead of every backup.
    #[serde(rename = "has-default")]
    pub has_default: bool,
    #[serde(rename = "lost-default")]
    pub lost_default: Option<LostDefault>,
    pub effort: Option<EffortRequest>,
    pub skills: SkillsSpec,
    pub subagents: Vec<String>,
    #[serde(rename = "append-instructions")]
    pub append_instructions: Vec<String>,
    pub description: Option<String>,
    #[serde(rename = "model-invocable")]
    pub model_invocable: Option<bool>,
    #[serde(rename = "user-invocable")]
    pub user_invocable: Option<bool>,
    pub tools: Vec<ToolRule>,
}

/// One model of a [`ComposedAgent`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComposedModelEntry {
    pub model: String,
    /// How `model` names the model: unset for a `models` entry (an alias, else an ID), or the
    /// `model-policies` match it came from.
    #[serde(rename = "match", skip_serializing_if = "Option::is_none")]
    pub matcher: Option<EntryMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    #[serde(rename = "no-fallback", skip_serializing_if = "std::ops::Not::not")]
    pub no_fallback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum EntryMatch {
    Alias,
    Id,
    Glob,
}

/// The name an overlay's rules go by in the [`ConfigLayers`] the entries' settings are matched in.
const AGENT: &str = "agent";

/// `base` with `overlays` on top, lowest first: the packages' `[package.agents.<name>]`, then each
/// config file's `[agents.<name>]`.
pub fn compose_agent(base: &AgentBase, overlays: &[AgentOverlay]) -> ComposedAgent {
    let composed = (overlays.iter()).fold(ComposedOverlay::default(), |lower, higher| {
        lower.under(higher, None)
    });
    let profile = AgentProfile {
        model: base.model.clone(),
        models: (base.models.as_ref()).map(|items| {
            items
                .iter()
                .filter_map(ModelsItem::entry)
                .cloned()
                .collect()
        }),
        model_policies: base.model_policies.clone(),
        ..AgentProfile::default()
    };
    let list_layers: Vec<ListLayer> = (overlays.iter())
        .filter_map(|overlay| ListLayer::of((), None, overlay))
        .collect();
    let list = ModelList::build(&profile, &list_layers, None);
    let tools = effective_tools(
        &ToolRuleMap::default(),
        &EffectiveToolPolicy {
            rules: base.tools.clone(),
        },
        Some(&composed.tools),
    );
    ComposedAgent {
        models: model_entries(&profile, overlays, &list, composed.effort),
        has_default: list.default_entry().is_some(),
        lost_default: list.lost_default(),
        effort: composed.effort.or(base.effort),
        skills: composed
            .skills
            .apply(&base.skills.clone().unwrap_or_default()),
        subagents: NameList::apply(composed.subagents.as_ref(), &base.subagents),
        append_instructions: ResolvedInstructions::fold(overlays.iter().filter_map(|overlay| {
            Some(Layer {
                source: PolicyLayer::Overlay.label(),
                name: None,
                file: None,
                value: overlay.append_instructions.as_ref()?,
            })
        }))
        .pieces
        .into_iter()
        .map(|piece| piece.text)
        .collect(),
        description: composed.description.or_else(|| base.description.clone()),
        model_invocable: composed.model_invocable.or(base.model_invocable),
        user_invocable: composed.user_invocable.or(base.user_invocable),
        tools: tools.rules,
    }
}

/// The list's entries, each with the effort a launch on it asks for, then the glob rules.
fn model_entries(
    profile: &AgentProfile,
    overlays: &[AgentOverlay],
    list: &ModelList,
    overlay_effort: Option<EffortRequest>,
) -> Vec<ComposedModelEntry> {
    let mut layers = ConfigLayers::default();
    for overlay in overlays {
        let agents = IndexMap::from([(AGENT.to_owned(), overlay.clone())]);
        layers.push(None, None, None, &IndexMap::new(), &agents);
    }
    let agent = AgentRules {
        name: Some(AGENT),
        file: None,
        package_instructions: None,
        entries: profile.models.as_deref().unwrap_or_default(),
        policies: &profile.model_policies,
    };
    let none = IndexMap::new();
    let aliases = AliasView {
        dependency: &none,
        merged: &none,
        rows: &[],
    };
    let entries = list.entries().iter().map(|entry| {
        // With no alias table, a name stands for itself: an alias of that name, else that ID.
        let alias = (entry.matcher != Matcher::Model).then_some(entry.token.as_str());
        let model = ModelName::new(&entry.token, None, alias, &[]);
        let matched = layers.match_policies(&agent, model, &aliases);
        ComposedModelEntry {
            model: entry.token.clone(),
            matcher: entry_match(entry.matcher),
            effort: rule_effort(&matched, overlay_effort),
            when: entry.when.clone(),
            no_fallback: entry.role == Role::OnRequest,
        }
    });
    let overlay_globs = (overlays.iter().rev())
        .flat_map(|overlay| overlay.model_policies.iter().flatten())
        .map(|rule| (rule, true));
    let profile_globs = (profile.model_policies.iter()).map(|rule| (rule, false));
    let globs = (overlay_globs.chain(profile_globs))
        .filter(|(rule, _)| rule.match_type == ModelPolicyMatchType::ModelGlob)
        .map(|(rule, from_overlay)| ComposedModelEntry {
            model: rule.match_value.clone(),
            matcher: Some(EntryMatch::Glob),
            effort: (from_overlay || overlay_effort.is_none())
                .then(|| {
                    rule.overrides
                        .effort
                        .as_deref()
                        .and_then(EffortRequest::parse)
                })
                .flatten(),
            when: None,
            no_fallback: false,
        });
    entries.chain(globs).collect()
}

/// The effort the rules about a model ask for, in the order a launch weighs them
/// (`effort_layer` in the CLI's policy): the overlays' rules, the overlays' `effort`, then the
/// profile's rules. The agent's own `effort` comes after all of them, so an entry leaves it to
/// [`ComposedAgent::effort`]; an overlay's `effort` that decides first leaves the entry none.
fn rule_effort(
    matched: &MatchedPolicies,
    overlay_effort: Option<EffortRequest>,
) -> Option<EffortRequest> {
    let of = |layer| {
        let (_, value) = matched.layer(layer)?.setting("effort")?;
        EffortRequest::parse(value)
    };
    of(PolicyLayer::Overlay).or_else(|| {
        overlay_effort
            .is_none()
            .then(|| of(PolicyLayer::Profile))
            .flatten()
    })
}

fn entry_match(matcher: Matcher) -> Option<EntryMatch> {
    match matcher {
        Matcher::Name => None,
        Matcher::Alias => Some(EntryMatch::Alias),
        Matcher::Model => Some(EntryMatch::Id),
        Matcher::Glob => Some(EntryMatch::Glob),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(frontmatter: &str) -> AgentBase {
        let fields = crate::agent::read(&format!("---\nname: a\n{frontmatter}\n---\nbody\n"))
            .fields
            .expect("profile");
        serde_json::from_value(serde_json::to_value(&fields).expect("fields")).expect("base")
    }

    fn overlays(tables: &[&str]) -> Vec<AgentOverlay> {
        (tables.iter())
            .map(|table| toml::from_str(table).expect("overlay"))
            .collect()
    }

    /// `model:effort(when)!` for each entry, `!` when on request and `~` before a glob.
    fn shape(agent: &ComposedAgent) -> Vec<String> {
        (agent.models.iter())
            .map(|entry| {
                format!(
                    "{}{}{}{}{}",
                    match entry.matcher {
                        Some(EntryMatch::Glob) => "~",
                        _ => "",
                    },
                    entry.model,
                    entry
                        .effort
                        .map(|effort| format!(":{}", effort.as_str()))
                        .unwrap_or_default(),
                    (entry.when.as_deref())
                        .map(|when| format!("({when})"))
                        .unwrap_or_default(),
                    if entry.no_fallback { "!" } else { "" },
                )
            })
            .collect()
    }

    #[test]
    fn model_goes_first_then_models_edits_the_list() {
        let agent = compose_agent(
            &base("models: [terra, sol]"),
            &overlays(&["model = \"luna\"\nmodels = [\"...\", \"opus\"]"]),
        );
        assert_eq!(shape(&agent), ["luna", "terra", "sol", "opus"]);
        assert!(agent.has_default);
    }

    #[test]
    fn a_replacing_line_keeps_what_the_layers_below_said_about_its_entries() {
        let agent = compose_agent(
            &base(
                "models:\n  - {model: terra, effort: high, when: review}\n  - {model: fable, no-fallback: true}\n  - sol",
            ),
            &overlays(&[
                r#"models = [{ model = "sol", drop = true }, "..."]"#,
                r#"models = ["fable", "terra", "luna", { model = "x", no-fallback = true }]"#,
            ]),
        );
        // `fable` leads the line, so it is the default; `terra` keeps its `when` and effort.
        assert_eq!(shape(&agent), ["fable", "terra:high(review)", "luna", "x!"]);
    }

    #[test]
    fn rules_without_a_model_leave_the_harness_to_pick() {
        let agent = compose_agent(
            &base(
                "model-policies:\n  - {match: {alias: sonnet}, override: {effort: low}}\n  - {match: {model: gpt-6}, no-fallback: true}\n  - {match: {model-glob: 'claude-*'}, override: {effort: high}}",
            ),
            &[],
        );
        assert_eq!(shape(&agent), ["sonnet:low", "gpt-6!", "~claude-*:high"]);
        assert_eq!(agent.models[0].matcher, Some(EntryMatch::Alias));
        assert_eq!(agent.models[1].matcher, Some(EntryMatch::Id));
        assert!(!agent.has_default);
        assert_eq!(agent.lost_default, None);
    }

    #[test]
    fn an_overlay_effort_decides_before_the_profiles_rules() {
        let own = base(
            "effort: high\nmodels:\n  - {model: terra, effort: low}\nmodel-policies:\n  - {match: {model-glob: 'gpt-*'}, override: {effort: medium}}",
        );
        let agent = compose_agent(&own, &overlays(&["effort = \"auto\""]));
        assert_eq!(agent.effort, Some(EffortRequest::Default));
        assert_eq!(shape(&agent), ["terra", "~gpt-*"]);
        // An overlay's own rule still decides before its `effort`.
        let agent = compose_agent(
            &own,
            &overlays(&[
                "effort = \"auto\"\nmodels = [{ model = \"terra\", effort = \"xhigh\" }, \"...\"]",
            ]),
        );
        assert_eq!(shape(&agent), ["terra:xhigh", "~gpt-*"]);
        // With no overlay `effort`, the profile's entry decides over the agent's.
        let agent = compose_agent(&own, &[]);
        assert_eq!(
            agent.effort,
            Some(EffortRequest::Level(crate::agent::EffortLevel::High))
        );
        assert_eq!(shape(&agent), ["terra:low", "~gpt-*:medium"]);
    }

    #[test]
    fn every_on_request_entry_leaves_no_default() {
        let agent = compose_agent(
            &base("models: [opus, {model: fable, no-fallback: true}]"),
            &overlays(&[r#"models = ["...", { model = "opus", no-fallback = true }]"#]),
        );
        assert_eq!(shape(&agent), ["fable!", "opus!"]);
        assert!(!agent.has_default);
        assert_eq!(agent.lost_default, Some(LostDefault::OnRequest));
    }

    #[test]
    fn instructions_skills_and_scalars_fold_lowest_first() {
        let own = base(
            "description: own\nmodel-invocable: false\nskills: [a, b]\ntools:\n  read: allow\n  bash: deny",
        );
        let agent = compose_agent(
            &own,
            &overlays(&[
                "append-instructions = \"PACKAGE\"\nskills = { load = [\"...\", \"c\"] }",
                "description = \"user\"\nappend-instructions = [\"...\", \"USER\"]\nuser-invocable = false\ntools = { bash = \"ask\" }",
                "append-instructions = [\"PROJECT\", \"...\"]\nmodel-invocable = true\nskills = { load = [{ skill = \"a\", drop = true }, \"...\"] }",
            ]),
        );
        assert_eq!(agent.append_instructions, ["PROJECT", "PACKAGE", "USER"]);
        assert_eq!(agent.skills.load, ["b", "c"]);
        assert_eq!(agent.description.as_deref(), Some("user"));
        assert_eq!(agent.model_invocable, Some(true));
        assert_eq!(agent.user_invocable, Some(false));
        let tools: Vec<String> = (agent.tools.iter())
            .map(|rule| format!("{}:{}", rule.render(), rule.action.as_str()))
            .collect();
        assert_eq!(tools, ["read:allow", "bash:ask"]);
        // A plain value replaces, and `""` clears.
        let agent = compose_agent(
            &own,
            &overlays(&["append-instructions = \"A\"", "append-instructions = \"\""]),
        );
        assert!(agent.append_instructions.is_empty());
        // An empty base composes to what the overlays set.
        let agent = compose_agent(&AgentBase::default(), &[]);
        assert_eq!(agent.description, None);
        assert_eq!(agent.model_invocable, None);
        assert!(agent.models.is_empty() && !agent.has_default);
    }
}
