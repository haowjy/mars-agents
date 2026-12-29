//! Which `model-invocable: false` skills a harness's copy leaves model-invocable, and for whom.
//!
//! An author writes `false` for "only the Agents and skills that name this skill get it". Meridian gives an
//! Agent its skills itself, so it can honour that. A harness has one skill list for every Agent:
//! a skill hidden there can be loaded by none of them, the ones that list it included (Claude
//! drops a hidden skill from an Agent's `skills:` preload without a word). So a harness's copy
//! keeps the skill model-invocable while something that counts needs it there:
//!
//! - an Agent that lists it, or loads a skill that offers it. A skill the Agent only loads counts
//!   where the Agent has a file: Meridian puts loaded skills in the prompt itself;
//! - a skill that can be invoked and names it. Whether it can is what its author wrote, not what
//!   one harness makes of it;
//! - a skill either of those leads to, through `load` and `available` alike.
//!
//! This is the only place that decides it. The sync, `sync --diff`, `mars check` and the plugin
//! build each hand [`KeptLoadable::decide`] their skills and Agents, and lowering gets the answer
//! as a flag. `.mars/` keeps the value as written.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use mars_schema::HarnessId;
use mars_schema::agent::AgentProfile;
use mars_schema::frontmatter::SkillsSpec;
use mars_schema::item::{DefinitionKind, ItemKind};
use mars_schema::skill_graph::{Declared, reachable};
use mars_schema::skill_overlay::AgentSkillsOverlay;

use super::graph::{SkillGraph, SkillGraphs, is_machine_local};
use crate::config::EffectiveProjectConfig;
use crate::diagnostic::DiagnosticCollector;
use crate::sync::target::{TargetItem, TargetState};

/// Skill name to harness to the Agents and skills that keep the skill loadable there.
#[derive(Debug, Default)]
pub(crate) struct KeptLoadable(BTreeMap<String, BTreeMap<HarnessId, BTreeSet<Needing>>>);

type Needing = (DefinitionKind, String);

struct ListingAgent {
    name: String,
    /// With what the skills it loads bring in.
    skills: SkillsSpec,
    /// The skills its user dropped, which nothing it loads keeps for it.
    dropped: HashSet<String>,
}

impl ListingAgent {
    fn new(
        name: String,
        profile: &AgentProfile,
        overlay: Option<&AgentSkillsOverlay>,
        graph: &SkillGraph,
    ) -> Self {
        let none = AgentSkillsOverlay::default();
        let overlay = overlay.unwrap_or(&none);
        let own = Declared::from(profile);
        Self {
            name,
            skills: (overlay.expand(&own, &[], |skill| graph.declared(skill))).skills,
            dropped: overlay.dropped(),
        }
    }
}

impl KeptLoadable {
    pub(crate) fn keeps(&self, skill: &str, harness: HarnessId) -> bool {
        self.0
            .get(skill)
            .is_some_and(|harnesses| harnesses.contains_key(&harness))
    }

    /// Adds what `agents` and the skills of `graph` keep loadable of the skills `hidden`.
    /// `written_for` gives the harnesses where emission policy
    /// calls for an Agent file, by its index in `agents`; it is asked only for an Agent whose
    /// loaded skills need a hidden one.
    fn decide(
        &mut self,
        hidden: &HashSet<&str>,
        graph: &SkillGraph,
        agents: &[ListingAgent],
        harnesses: &[HarnessId],
        mut written_for: impl FnMut(usize) -> Vec<HarnessId>,
    ) {
        let needed = |names: &[String], stop_at: &HashSet<String>| -> Vec<String> {
            let from = names.iter().map(String::as_str);
            let reached = reachable(from, stop_at, |skill| graph.declared(skill));
            (names.iter().cloned().chain(reached))
                .filter(|skill| hidden.contains(skill.as_str()))
                .collect()
        };
        for (index, agent) in agents.iter().enumerate() {
            let by = (DefinitionKind::Agent, agent.name.as_str());
            self.keep(
                needed(&agent.skills.available, &agent.dropped),
                by,
                harnesses,
            );
            let load = needed(&agent.skills.load, &agent.dropped);
            if !load.is_empty() {
                self.keep(load, by, &written_for(index));
            }
        }
        for (name, skill) in graph.iter() {
            if skill.model_invocable || skill.user_invocable {
                let reached =
                    reachable([name], &HashSet::new(), |skill| graph.declared(skill)).into_iter();
                let reached = reached.filter(|skill| hidden.contains(skill.as_str()));
                self.keep(reached.collect(), (DefinitionKind::Skill, name), harnesses);
            }
        }
    }

    fn keep(&mut self, skills: Vec<String>, by: (DefinitionKind, &str), on: &[HarnessId]) {
        for skill in skills {
            for harness in on {
                (self.0.entry(skill.clone()).or_default())
                    .entry(*harness)
                    .or_default()
                    .insert((by.0, by.1.to_owned()));
            }
        }
    }

    /// For a sync: declared Agents and skills after renames and overlays, independent of
    /// kept edits to installed `.mars` files. `adopted` are the user's own Agent files Mars leaves
    /// where they are, which their harness runs as it runs the files Mars writes.
    ///
    /// A project skill's copy is settled by the project's items alone, a displaced one's included,
    /// because its checksum is in the committed `mars.lock` ([`SkillGraphs`]). This machine's own
    /// skills are settled by everything installed here.
    pub(crate) fn for_sync(
        target: &TargetState,
        graphs: &SkillGraphs,
        adopted: &HashSet<(String, String)>,
        harnesses: &[HarnessId],
        config: &EffectiveProjectConfig,
        mut written_for: impl FnMut(&TargetItem, &str, &AgentProfile) -> Vec<HarnessId>,
    ) -> Self {
        let mut kept = Self::default();
        for machine_local in [false, true] {
            let graph = graphs.settling(machine_local);
            // Of the installed skills only: a displaced one has no copy in a harness.
            let hidden: HashSet<&str> = (graphs.for_machine.iter())
                .filter(|(_, skill)| !skill.model_invocable && skill.machine_local == machine_local)
                .map(|(name, _)| name)
                .collect();
            if hidden.is_empty() {
                continue;
            }
            let installed = (target.items.values())
                .filter(|item| machine_local || !is_machine_local(item))
                .map(|item| (item, true));
            let displaced = (target.displaced_items().iter())
                .filter(|_| !machine_local)
                .map(|item| (item, false));
            let (agents, declared): (Vec<_>, Vec<_>) = installed
                .chain(displaced)
                .filter(|(item, _)| item.id.kind == ItemKind::Agent)
                .filter_map(|(item, installed)| {
                    let content = item.content();
                    let profile = mars_schema::agent::read(&content).fields?;
                    let name = item.id.name.to_string();
                    let overlay = config.agents.get(&name).map(|overlay| &overlay.skills);
                    let agent = ListingAgent::new(name, &profile, overlay, graph);
                    Some((agent, (item, installed, content, profile)))
                })
                .unzip();
            kept.decide(&hidden, graph, &agents, harnesses, |index| {
                let (item, installed, content, profile) = &declared[index];
                let mut written = written_for(item, content, profile);
                written.extend(harnesses.iter().filter(|harness| {
                    *installed
                        && !is_machine_local(item)
                        && adopted
                            .contains(&(harness.target_dir(), item.dest_path.as_str().to_string()))
                }));
                written
            });
        }
        kept
    }

    /// For a built plugin: each tree ships every Agent, and its harness runs them. `overlay` is
    /// what the package's own config does to an Agent's skills.
    pub(crate) fn for_plugin<'a>(
        target: &TargetState,
        graph: &SkillGraph,
        harnesses: &[HarnessId],
        overlay: impl Fn(&TargetItem) -> Option<&'a AgentSkillsOverlay>,
    ) -> Self {
        let agents: Vec<ListingAgent> = target
            .agents()
            .filter_map(|item| {
                let profile = mars_schema::agent::read(&item.content()).fields?;
                let name = item.id.name.to_string();
                Some(ListingAgent::new(name, &profile, overlay(item), graph))
            })
            .collect();
        let mut kept = Self::default();
        kept.decide(&hidden(graph), graph, &agents, harnesses, |_| {
            harnesses.to_vec()
        });
        kept
    }

    /// For one package whose items are all the author's: its skills, its Agents by name, and the
    /// harnesses each Agent gets a file for.
    pub(crate) fn for_package(
        graph: &SkillGraph,
        agents: impl Iterator<Item = (String, AgentProfile)>,
        harnesses: &[HarnessId],
        mut written_for: impl FnMut(&str) -> Vec<HarnessId>,
    ) -> Self {
        let agents: Vec<ListingAgent> = agents
            .map(|(name, profile)| ListingAgent::new(name, &profile, None, graph))
            .collect();
        let mut kept = Self::default();
        kept.decide(&hidden(graph), graph, &agents, harnesses, |index| {
            written_for(&agents[index].name)
        });
        kept
    }

    /// Say which skills stay loadable, where and for whom. Nothing is lost, so it is `Info`.
    pub(crate) fn report(&self, diag: &mut DiagnosticCollector) {
        for (skill, harnesses) in &self.0 {
            let mut targets_by_need: BTreeMap<&BTreeSet<Needing>, Vec<String>> = BTreeMap::new();
            for (harness, needing) in harnesses {
                targets_by_need
                    .entry(needing)
                    .or_default()
                    .push(format!("`{}`", harness.target_dir()));
            }
            for (needing, targets) in targets_by_need {
                let need = if needing.len() == 1 { "needs" } else { "need" };
                let needing = needing
                    .iter()
                    .map(|(kind, name)| format!("{kind} `{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                diag.info(
                    "skill-kept-loadable",
                    format!(
                        "skill `{skill}` is `model-invocable: false` and stays loadable by the \
                         model in {}, because {needing} {need} it and a harness has one skill list \
                         for every Agent",
                        targets.join(", ")
                    ),
                );
            }
        }
    }
}

/// The skills of `graph` whose `model-invocable` is `false`.
fn hidden(graph: &SkillGraph) -> HashSet<&str> {
    (graph.iter())
        .filter(|(_, skill)| !skill.model_invocable)
        .map(|(name, _)| name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Who counts, per harness: `available` everywhere, `load` only where the Agent has a file.
    #[test]
    fn an_agent_keeps_a_hidden_skill_loadable_only_where_it_counts() {
        use HarnessId::{Claude, Codex};
        let hidden = "---\nname: hidden\ndescription: d\nmodel-invocable: false\n---\n";
        let graph = SkillGraph::new([("hidden".into(), hidden.into(), false)].into_iter());
        let decide = |load: &[&str], available: &[&str]| {
            let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
            let agent = ListingAgent {
                name: "a".into(),
                skills: SkillsSpec {
                    load: names(load),
                    available: names(available),
                },
                dropped: HashSet::new(),
            };
            let mut kept = KeptLoadable::default();
            let by_name = super::hidden(&graph);
            kept.decide(&by_name, &graph, &[agent], &[Claude, Codex], |_| {
                vec![Claude]
            });
            [Claude, Codex].map(|harness| kept.keeps("hidden", harness))
        };

        assert_eq!(decide(&[], &["hidden"]), [true, true]);
        assert_eq!(decide(&["hidden"], &[]), [true, false]);
        assert_eq!(decide(&[], &["other"]), [false, false]);
    }
}
