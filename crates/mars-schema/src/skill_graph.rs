//! The graph skills make by naming other skills: what an Agent or a launch loads through it, and
//! which skills can be reached.
//!
//! `load` edges are followed at once: a loaded skill loads its companions, and theirs. An
//! `available` edge is followed only once the skill is loaded, so what an available skill names
//! stays out of an expansion and counts only as reachable.
//!
//! Every walk keeps a visited set, so a cycle ends, and goes breadth first in declaration order, so
//! the answer never depends on a map's order. A name `lookup` has no skill for is kept and leads
//! nowhere. A skill that names itself adds no edge.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};

use indexmap::IndexSet;

use crate::frontmatter::SkillsSpec;

/// The `skills` and `subagents` an Agent or a skill has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    pub skills: SkillsSpec,
    pub subagents: Vec<String>,
}

impl From<&crate::skill::SkillProfile> for Declared {
    fn from(skill: &crate::skill::SkillProfile) -> Self {
        Self {
            skills: skill.skills.clone(),
            subagents: skill.subagents.clone(),
        }
    }
}

impl From<&crate::agent::AgentProfile> for Declared {
    fn from(agent: &crate::agent::AgentProfile) -> Self {
        Self {
            skills: agent.skills.clone(),
            subagents: agent.subagents.clone(),
        }
    }
}

/// What `own` has once the skills it loads have brought in what they declare: every skill loaded
/// through `load`, and the `available` skills and subagents of the loaded ones after its own. No
/// list has a name twice, and a loaded skill is not also available.
///
/// `stop_at` are the skills a loaded skill must not bring in (what the user dropped). A name `own`
/// itself has is not affected.
pub fn expand<D: Borrow<Declared>>(
    own: &Declared,
    stop_at: &HashSet<String>,
    mut lookup: impl FnMut(&str) -> Option<D>,
) -> Declared {
    let mut load: IndexSet<String> = own.skills.load.iter().cloned().collect();
    let mut available: IndexSet<String> = own.skills.available.iter().cloned().collect();
    let mut subagents: IndexSet<String> = own.subagents.iter().cloned().collect();
    let mut next = 0;
    while let Some(name) = load.get_index(next) {
        next += 1;
        let Some(skill) = lookup(name) else {
            continue;
        };
        let skill: &Declared = skill.borrow();
        let kept = |names: &[String]| -> Vec<String> {
            (names.iter())
                .filter(|name| !stop_at.contains(*name))
                .cloned()
                .collect()
        };
        load.extend(kept(&skill.skills.load));
        available.extend(kept(&skill.skills.available));
        subagents.extend(skill.subagents.iter().cloned());
    }
    available.retain(|name| !load.contains(name));
    Declared {
        skills: SkillsSpec {
            load: load.into_iter().collect(),
            available: available.into_iter().collect(),
        },
        subagents: subagents.into_iter().collect(),
    }
}

/// The skills named, directly or through other skills, by the skills `from`, short of `stop_at`
/// and what only those lead to. One of `from` is among them only when another skill names it.
pub fn reachable<'a, D: Borrow<Declared>>(
    from: impl IntoIterator<Item = &'a str>,
    stop_at: &HashSet<String>,
    mut lookup: impl FnMut(&str) -> Option<D>,
) -> IndexSet<String> {
    let mut queue: IndexSet<String> = from.into_iter().map(str::to_owned).collect();
    let mut reached = IndexSet::new();
    let mut next = 0;
    while let Some(name) = queue.get_index(next).cloned() {
        next += 1;
        let Some(skill) = lookup(&name) else {
            continue;
        };
        for named in skill.borrow().skills.all() {
            if named != name && !stop_at.contains(&named) {
                reached.insert(named.clone());
                queue.insert(named);
            }
        }
    }
    reached
}

/// The cycles of `load` edges among `skills`, each from a skill to the one that loads it again and
/// without the repeat: `[a, b]` is `a` loads `b` loads `a`. Every skill on a cycle is in one, and a
/// skill already in one starts no other.
pub fn load_cycles<'a, D: Borrow<Declared>>(
    skills: impl IntoIterator<Item = &'a str>,
    mut lookup: impl FnMut(&str) -> Option<D>,
) -> Vec<Vec<String>> {
    let mut cycles: Vec<Vec<String>> = Vec::new();
    for start in skills {
        if cycles.iter().flatten().any(|name| name == start) {
            continue;
        }
        cycles.extend(shortest_load_cycle(start, &mut lookup));
    }
    cycles
}

fn shortest_load_cycle<D: Borrow<Declared>>(
    start: &str,
    lookup: &mut impl FnMut(&str) -> Option<D>,
) -> Option<Vec<String>> {
    let mut loaded_by: HashMap<String, String> = HashMap::new();
    let mut queue = VecDeque::from([start.to_owned()]);
    while let Some(name) = queue.pop_front() {
        let Some(skill) = lookup(&name) else {
            continue;
        };
        for next in &skill.borrow().skills.load {
            if *next == name {
                continue;
            }
            if next == start {
                let mut cycle = vec![name];
                while let Some(by) = cycle.last().and_then(|name| loaded_by.get(name)) {
                    cycle.push(by.clone());
                }
                cycle.reverse();
                return Some(cycle);
            }
            if !loaded_by.contains_key(next) {
                loaded_by.insert(next.clone(), name.clone());
                queue.push_back(next.clone());
            }
        }
    }
    None
}

/// "`a` loads `b`, which loads `a`".
pub fn cycle_text(cycle: &[String]) -> String {
    let mut text = String::new();
    for (index, name) in cycle.iter().chain(cycle.first()).enumerate() {
        match index {
            0 => {}
            1 => text.push_str(" loads "),
            _ => text.push_str(", which loads "),
        }
        text.push_str(&format!("`{name}`"));
    }
    text
}
