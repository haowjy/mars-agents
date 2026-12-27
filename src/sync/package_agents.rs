//! The packages' `[package.agents.<name>]` folded into the agents they name.
//!
//! The installed `.mars/agents/<name>.md` carries the skills in its own `skills:`, so every reader
//! of installed agents sees ordinary profile skills. The instructions stay beside the item, because
//! a config file's `"..."` has to be able to take them in: the lock keeps them for a launch.

use mars_schema::frontmatter::{self, SkillsSpec};
use mars_schema::item::ItemKind;
use mars_schema::selection::ExtendedAgent;
use serde_yaml::{Mapping, Value};

use crate::resolve::ResolvedGraph;
use crate::sync::rewrite::RenameIndex;
use crate::sync::target::{PackagesAdd, TargetItem, TargetState};
use crate::types::{SourceName, SourceOrigin};

/// Runs after [`super::rewrite::apply_renames`]: a layer takes the names its own package's
/// references take, then edits a list that already has installed names.
pub(crate) fn fold(target: &mut TargetState, graph: &ResolvedGraph, renames: &RenameIndex) {
    let extended = &graph.selection.extended_agents;
    if extended.is_empty() {
        return;
    }
    let source = |package: &Option<String>| match package {
        Some(package) => SourceName::from(package.as_str()),
        None => SourceName::from(SourceOrigin::LocalPackage.to_string()),
    };
    for item in target.with_left_out_mut() {
        let slug = (item.renamed.as_ref()).map_or(item.id.name.as_str(), |rename| &rename.slug);
        let Some(extension) = extended.iter().find(|agent| {
            item.id.kind == ItemKind::Agent
                && agent.slug == slug
                && source(&agent.package) == item.source_name
        }) else {
            continue;
        };
        extend(item, extension, renames, source);
    }
}

fn extend(
    item: &mut TargetItem,
    extension: &ExtendedAgent,
    renames: &RenameIndex,
    source: impl Fn(&Option<String>) -> SourceName,
) {
    let mut added = Vec::new();
    // A file Mars cannot read is reported where the agent is installed or compiled.
    if !extension.skills.is_empty()
        && let Ok(mut profile) = frontmatter::parse(&item.content())
    {
        let own = profile.skills_structured();
        let mut skills = own.clone();
        for layer in &extension.skills {
            let by = source(&layer.by);
            let names = renames.references(&by, ItemKind::Skill);
            let overlay = layer
                .overlay
                .renamed(|skill| names.get(skill).map_or(skill, String::as_str).to_owned());
            let had = skills.all();
            skills = overlay.apply(&skills);
            added.extend(
                (overlay.added())
                    .filter(|skill| !had.iter().any(|name| name == skill))
                    .map(|skill| (skill.to_owned(), by.clone())),
            );
        }
        if skills != own {
            write_skills(&mut profile, &skills);
            item.rewritten_content = Some(profile.render());
        }
    }
    item.packages_add = PackagesAdd {
        skills: added,
        append_instructions: extension.append_instructions.clone(),
    };
}

fn write_skills(profile: &mut frontmatter::Frontmatter, skills: &SkillsSpec) {
    let lists: Mapping = [("load", &skills.load), ("available", &skills.available)]
        .into_iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(key, names)| {
            let names = names.iter().cloned().map(Value::String).collect();
            (Value::String(key.to_owned()), Value::Sequence(names))
        })
        .collect();
    if lists.is_empty() {
        profile.remove("skills");
    } else {
        profile.insert("skills", Value::Mapping(lists));
    }
}
