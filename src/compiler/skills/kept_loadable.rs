//! Which `model-invocable: false` skills a harness's copy leaves model-invocable, and for whom.
//!
//! An author writes `false` for "only the Agents that list this skill get it". Meridian gives an
//! Agent its skills itself, so it can honour that. A harness has one skill list for every Agent:
//! a skill hidden there can be loaded by none of them, the ones that list it included (Claude
//! drops a hidden skill from an Agent's `skills:` preload without a word). So a harness's copy
//! keeps the skill model-invocable while an Agent that counts needs it there.
//!
//! This is the only place that decides it. The sync, `sync --diff`, `mars check` and the plugin
//! build each hand [`KeptLoadable::decide`] their skills and Agents, and lowering gets the answer
//! as a flag. `.mars/` keeps the value as written.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use mars_schema::HarnessId;
use mars_schema::agent::AgentProfile;
use mars_schema::frontmatter::SkillsSpec;
use mars_schema::item::ItemKind;

use crate::compiler::NativeAgentsPolicy;
use crate::compiler::native_agents::{
    AgentRef, NativeModelRoutingRuntime, effective_native_profile,
};
use crate::config::EffectiveProjectConfig;
use crate::diagnostic::DiagnosticCollector;
use crate::sync::apply::{ActionOutcome, ActionTaken};
use crate::sync::target::{TargetItem, TargetState};

/// Skill name to harness to the Agents that keep the skill loadable there.
#[derive(Debug, Default)]
pub(crate) struct KeptLoadable(BTreeMap<String, BTreeMap<HarnessId, BTreeSet<String>>>);

/// A skill whose `model-invocable` is `false`.
struct HiddenSkill {
    name: String,
    machine_local: bool,
}

/// Which skills an Agent counts for. One person's setup must not change a project skill's files,
/// whose checksums are in the committed `mars.lock`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CountsFor {
    EverySkill,
    /// An Agent of this machine's own layers.
    MachineLocalSkills,
    /// A project Agent that gave way to one of this machine's: everyone else still installs it.
    ProjectSkills,
}

struct ListingAgent {
    name: String,
    skills: SkillsSpec,
    counts_for: CountsFor,
}

impl KeptLoadable {
    pub(crate) fn keeps(&self, skill: &str, harness: HarnessId) -> bool {
        self.0
            .get(skill)
            .is_some_and(|harnesses| harnesses.contains_key(&harness))
    }

    /// `written_for` gives the harnesses that run an Agent, by its index in `agents`, from a file
    /// of its own. It is asked only for an Agent whose `load` names a hidden skill: Meridian puts
    /// loaded skills in the prompt itself, so `load` needs the harness's copy only there.
    fn decide(
        hidden: &[HiddenSkill],
        agents: &[ListingAgent],
        harnesses: &[HarnessId],
        mut written_for: impl FnMut(usize) -> Vec<HarnessId>,
    ) -> Self {
        let mut kept = Self::default();
        for (index, agent) in agents.iter().enumerate() {
            let counted = |names: &[String]| -> Vec<&HiddenSkill> {
                hidden
                    .iter()
                    .filter(|skill| names.contains(&skill.name))
                    .filter(|skill| match agent.counts_for {
                        CountsFor::EverySkill => true,
                        CountsFor::MachineLocalSkills => skill.machine_local,
                        CountsFor::ProjectSkills => !skill.machine_local,
                    })
                    .collect()
            };
            let available = counted(&agent.skills.available);
            let load = counted(&agent.skills.load);
            let written = if load.is_empty() {
                Vec::new()
            } else {
                written_for(index)
            };
            for (skills, on) in [(available, harnesses), (load, written.as_slice())] {
                for skill in skills {
                    for harness in on {
                        kept.0
                            .entry(skill.name.clone())
                            .or_default()
                            .entry(*harness)
                            .or_default()
                            .insert(agent.name.clone());
                    }
                }
            }
        }
        kept
    }

    /// For a sync: the Agents and skills it installs, after renames and overlays, whether or not
    /// `.mars` holds them yet (a dry run). `adopted` are the user's own Agent files Mars leaves
    /// where they are, which their harness runs as it runs the files Mars writes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn for_sync(
        target: &TargetState,
        store: &std::path::Path,
        outcomes: &[ActionOutcome],
        adopted: &HashSet<(String, String)>,
        harnesses: &[HarnessId],
        policy: &NativeAgentsPolicy,
        config: &EffectiveProjectConfig,
        router: &mut NativeModelRoutingRuntime<'_>,
    ) -> Self {
        let kept_canonical: HashSet<_> = outcomes
            .iter()
            .filter(|outcome| matches!(outcome.action, ActionTaken::Kept))
            .map(|outcome| &outcome.dest_path)
            .collect();
        let installed_content = |item: &TargetItem| {
            if kept_canonical.contains(&item.dest_path) {
                let path = item.dest_path.resolve(store);
                read_content(&path, item.id.kind)
            } else {
                item_content(item)
            }
        };
        let machine_local =
            |item: &TargetItem| crate::layer::is_machine_local(item.source_name.as_str());
        let hidden: Vec<HiddenSkill> = target
            .items
            .values()
            .filter(|item| item.id.kind == ItemKind::Skill)
            .filter(|item| is_hidden(&installed_content(item)))
            .map(|item| HiddenSkill {
                name: item.id.name.to_string(),
                machine_local: machine_local(item),
            })
            .collect();
        if hidden.is_empty() {
            return Self::default();
        }
        let installed = target.items.values().map(|item| {
            let counts_for = if machine_local(item) {
                CountsFor::MachineLocalSkills
            } else {
                CountsFor::EverySkill
            };
            (item, counts_for)
        });
        let displaced = target
            .displaced_items()
            .iter()
            .map(|item| (item, CountsFor::ProjectSkills));
        let (agents, profiles): (Vec<ListingAgent>, Vec<AgentProfile>) = installed
            .chain(displaced)
            .filter(|(item, _)| item.id.kind == ItemKind::Agent)
            .filter_map(|(item, counts_for)| {
                let content = if counts_for == CountsFor::ProjectSkills {
                    item_content(item)
                } else {
                    installed_content(item)
                };
                let profile = mars_schema::agent::read(&content).fields?;
                let agent = ListingAgent {
                    name: item.id.name.to_string(),
                    skills: profile.skills.clone(),
                    counts_for,
                };
                Some((agent, profile))
            })
            .unzip();
        Self::decide(&hidden, &agents, harnesses, |index| {
            let (agent, profile) = (&agents[index], &profiles[index]);
            // The name native emission looks overlays up by.
            let name = profile.name.as_deref().unwrap_or(&agent.name);
            let overlay = config.agents.get(name);
            let effective = effective_native_profile(profile, overlay, config);
            let agent_ref = AgentRef {
                name,
                profile: &effective,
                overlay,
            };
            let mut written = router.harnesses_written(agent_ref, policy, harnesses);
            let own_file = format!("agents/{}.md", agent.name);
            written.extend(harnesses.iter().filter(|harness| {
                agent.counts_for == CountsFor::EverySkill
                    && adopted.contains(&(harness.target_dir(), own_file.clone()))
            }));
            written
        })
    }

    /// For a built plugin: each tree ships every Agent, and its harness runs them.
    pub(crate) fn for_plugin(target: &TargetState, harnesses: &[HarnessId]) -> Self {
        let contents = |kind: ItemKind| {
            target
                .items
                .values()
                .filter(move |item| item.id.kind == kind)
                .map(|item| (item.id.name.to_string(), item_content(item)))
        };
        Self::for_package(
            contents(ItemKind::Skill),
            contents(ItemKind::Agent),
            harnesses,
            |_, _| harnesses.to_vec(),
        )
    }

    /// For one package, or one tree, whose items are all the author's: skills and Agents as
    /// `(name, content)`, and the harnesses each Agent gets a file for.
    pub(crate) fn for_package(
        skills: impl Iterator<Item = (String, String)>,
        agents: impl Iterator<Item = (String, String)>,
        harnesses: &[HarnessId],
        mut written_for: impl FnMut(&str, &AgentProfile) -> Vec<HarnessId>,
    ) -> Self {
        let hidden: Vec<HiddenSkill> = skills
            .filter(|(_, content)| is_hidden(content))
            .map(|(name, _)| HiddenSkill {
                name,
                machine_local: false,
            })
            .collect();
        let (agents, profiles): (Vec<ListingAgent>, Vec<AgentProfile>) = agents
            .filter_map(|(name, content)| {
                let profile = mars_schema::agent::read(&content).fields?;
                let agent = ListingAgent {
                    name,
                    skills: profile.skills.clone(),
                    counts_for: CountsFor::EverySkill,
                };
                Some((agent, profile))
            })
            .unzip();
        Self::decide(&hidden, &agents, harnesses, |index| {
            written_for(&agents[index].name, &profiles[index])
        })
    }

    /// Say which skills stay loadable, where and for whom. Nothing is lost, so it is `Info`.
    pub(crate) fn report(&self, diag: &mut DiagnosticCollector) {
        for (skill, harnesses) in &self.0 {
            let mut targets_by_agents: BTreeMap<&BTreeSet<String>, Vec<String>> = BTreeMap::new();
            for (harness, agents) in harnesses {
                targets_by_agents
                    .entry(agents)
                    .or_default()
                    .push(format!("`{}`", harness.target_dir()));
            }
            for (agents, targets) in targets_by_agents {
                let list = if agents.len() == 1 { "lists" } else { "list" };
                let agents = agents
                    .iter()
                    .map(|agent| format!("`{agent}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                diag.info(
                    "skill-kept-loadable",
                    format!(
                        "skill `{skill}` is `model-invocable: false` and stays loadable by the \
                         model in {}, because {agents} {list} it and a harness has one skill list \
                         for every Agent",
                        targets.join(", ")
                    ),
                );
            }
        }
    }
}

fn is_hidden(skill: &str) -> bool {
    mars_schema::skill::read(skill)
        .fields
        .is_some_and(|profile| !profile.model_invocable)
}

/// The text of an Agent, or of a skill's `SKILL.md`, as the sync installs it. An unreadable file
/// fails or warns where the item is installed.
fn item_content(item: &TargetItem) -> String {
    item.rewritten_content
        .clone()
        .unwrap_or_else(|| read_content(&item.source_path, item.id.kind))
}

fn read_content(path: &std::path::Path, kind: ItemKind) -> String {
    if kind == ItemKind::Skill {
        std::fs::read_to_string(path.join("SKILL.md")).unwrap_or_default()
    } else {
        std::fs::read_to_string(path).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str, load: &[&str], available: &[&str], counts_for: CountsFor) -> ListingAgent {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        ListingAgent {
            name: name.into(),
            skills: SkillsSpec {
                load: names(load),
                available: names(available),
            },
            counts_for,
        }
    }

    /// Who counts, per harness: `available` everywhere, `load` only where the Agent has a file,
    /// and never one person's Agent for a project skill.
    #[test]
    fn an_agent_keeps_a_hidden_skill_loadable_only_where_it_counts() {
        use CountsFor::*;
        use HarnessId::{Claude, Codex};
        let hidden =
            [("project", false), ("personal", true)].map(|(name, machine_local)| HiddenSkill {
                name: name.into(),
                machine_local,
            });
        let decide = |agent: ListingAgent| {
            let kept = KeptLoadable::decide(&hidden, &[agent], &[Claude, Codex], |_| vec![Claude]);
            [
                ("project", Claude),
                ("project", Codex),
                ("personal", Claude),
                ("personal", Codex),
            ]
            .map(|(skill, harness)| kept.keeps(skill, harness))
        };
        let both = ["project", "personal"];

        assert_eq!(decide(agent("a", &[], &both, EverySkill)), [true; 4]);
        assert_eq!(
            decide(agent("a", &both, &[], EverySkill)),
            [true, false, true, false]
        );
        assert_eq!(
            decide(agent("mine", &both, &both, MachineLocalSkills)),
            [false, false, true, true]
        );
        assert_eq!(
            decide(agent("displaced", &both, &both, ProjectSkills)),
            [true, true, false, false]
        );
        assert_eq!(decide(agent("a", &[], &["other"], EverySkill)), [false; 4]);
    }
}
