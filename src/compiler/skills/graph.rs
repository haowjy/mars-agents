//! The skills a compile installs, as the graph their `skills` and `subagents` make.

use std::collections::BTreeMap;

use mars_schema::item::ItemKind;
use mars_schema::skill::SkillProfile;
use mars_schema::skill_graph::Declared;

use crate::sync::target::{TargetItem, TargetState};

pub(crate) struct Skill {
    pub declared: Declared,
    pub model_invocable: bool,
    pub user_invocable: bool,
    /// Installed by one of this machine's own layers.
    pub machine_local: bool,
}

/// Skills by installed name, as declared: after renames, without kept edits to `.mars/`.
#[derive(Default)]
pub(crate) struct SkillGraph(BTreeMap<String, Skill>);

impl SkillGraph {
    pub(crate) fn new(skills: impl Iterator<Item = (String, String, bool)>) -> Self {
        let read = |(name, content, machine_local): (String, String, bool)| {
            let skill: SkillProfile = mars_schema::skill::read(&content).fields?;
            let skill = Skill {
                declared: Declared::from(&skill),
                model_invocable: skill.model_invocable,
                user_invocable: skill.user_invocable,
                machine_local,
            };
            Some((name, skill))
        };
        Self(skills.filter_map(read).collect())
    }

    pub(crate) fn of<'a>(items: impl Iterator<Item = &'a TargetItem>) -> Self {
        Self::new(
            items
                .filter(|item| item.id.kind == ItemKind::Skill)
                .map(|item| {
                    let name = item.id.name.to_string();
                    (name, item.content(), is_machine_local(item))
                }),
        )
    }

    pub(crate) fn declared(&self, name: &str) -> Option<&Declared> {
        self.0.get(name).map(|skill| &skill.declared)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &Skill)> {
        self.0.iter().map(|(name, skill)| (name.as_str(), skill))
    }
}

/// The two graphs a compile reads, by the rule of [`crate::sync::rewrite::RenameIndex`]: what goes
/// into a project item's files is settled by what the project supplies, because `mars.lock` has
/// their checksums and must come out the same on every machine.
#[derive(Default)]
pub(crate) struct SkillGraphs {
    /// The project's skills, those one of this machine's displaced included.
    pub for_project: SkillGraph,
    /// The skills installed here.
    pub for_machine: SkillGraph,
}

impl SkillGraphs {
    pub(crate) fn new(target: &TargetState) -> Self {
        Self {
            for_project: SkillGraph::of(
                target
                    .with_displaced()
                    .filter(|item| !is_machine_local(item)),
            ),
            for_machine: SkillGraph::of(target.items.values()),
        }
    }

    /// The graph that settles an item of a machine-local layer, or of the project.
    pub(crate) fn settling(&self, machine_local: bool) -> &SkillGraph {
        if machine_local {
            &self.for_machine
        } else {
            &self.for_project
        }
    }
}

pub(crate) fn is_machine_local(item: &TargetItem) -> bool {
    crate::layer::is_machine_local(item.source_name.as_str())
}
