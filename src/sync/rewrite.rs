//! Unified frontmatter reference rewriting after renames.
//!
//! The `rename`s of `mars.toml` are indexed before any agent content is rewritten. Each agent
//! gets one rewrite pass that resolves its skill and subagent references against the post-prune
//! target state. A name that was not renamed needs no rewriting: it reaches whichever source's
//! copy is installed under it.

use crate::diagnostic::DiagnosticCollector;
use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use crate::error::MarsError;
use crate::resolve::ResolvedGraph;
use crate::sync::target::{ExplicitRename, TargetState};
use crate::types::SourceName;
use mars_schema::frontmatter;
use mars_schema::item::ItemKind;
use mars_schema::names::ItemName;

type ContentRewriteFn =
    fn(&str, &IndexMap<String, String>) -> Result<Option<String>, frontmatter::FrontmatterError>;

#[derive(Debug, Default)]
pub struct RenameIndex {
    skill_renames: HashMap<ItemName, Vec<(ItemName, SourceName)>>,
    subagent_renames: HashMap<ItemName, Vec<(ItemName, SourceName)>>,
    renamed_agents: HashSet<(SourceName, ItemName)>,
    renamed_skills: HashSet<(SourceName, ItemName)>,
}

impl RenameIndex {
    pub fn new(explicit_renames: &[ExplicitRename], target: &TargetState) -> Self {
        let mut index = Self::default();
        for rename in explicit_renames {
            // A renamed item another source's copy won over still names what is installed.
            if !target.provides(&rename.source_name, rename.kind, &rename.new_name) {
                continue;
            }
            let (renames, renamed) = match rename.kind {
                ItemKind::Skill => (&mut index.skill_renames, &mut index.renamed_skills),
                ItemKind::Agent => (&mut index.subagent_renames, &mut index.renamed_agents),
                _ => continue,
            };
            renamed.insert((rename.source_name.clone(), rename.new_name.clone()));
            renames
                .entry(rename.original_name.clone())
                .or_default()
                .push((rename.new_name.clone(), rename.source_name.clone()));
        }

        index
    }

    pub fn is_empty(&self) -> bool {
        self.skill_renames.is_empty()
            && self.subagent_renames.is_empty()
            && self.renamed_agents.is_empty()
            && self.renamed_skills.is_empty()
    }

    /// This is the same own-package-first, then dependency-order rule used by
    /// `apply_renames`. Plugin builds also need it for markdown body references,
    /// which are outside sync's canonical frontmatter rewrite.
    pub(crate) fn visible_renames(
        &self,
        target: &TargetState,
        graph: &ResolvedGraph,
        dep_precedence: &[SourceName],
        source_name: &SourceName,
        kind: ItemKind,
    ) -> IndexMap<String, String> {
        let source_deps = ordered_agent_deps(graph, source_name, dep_precedence);
        let renames = match kind {
            ItemKind::Skill => &self.skill_renames,
            ItemKind::Agent => &self.subagent_renames,
            _ => unreachable!("only agents and skills have rename references"),
        };
        renames_for_agent(target, source_name, &source_deps, kind, renames)
    }
}

pub fn apply_renames(
    target: &mut TargetState,
    index: &RenameIndex,
    graph: &ResolvedGraph,
    dep_precedence: &[SourceName],
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    if index.is_empty() {
        return Ok(());
    }

    for item in target.with_displaced_mut().filter(|item| {
        item.id.kind == ItemKind::Skill
            && index
                .renamed_skills
                .contains(&(item.source_name.clone(), item.id.name.clone()))
    }) {
        let skill_path = item.source_path.join("SKILL.md");
        let content = match std::fs::read_to_string(&skill_path) {
            Ok(content) => content,
            Err(error) => {
                diag.warn_advisory(
                    "rewrite-failed",
                    format!(
                        "could not rewrite skill name in {}: {error}",
                        package_location(&item.source_name, &skill_path)
                    ),
                );
                continue;
            }
        };
        match frontmatter::parse(&content) {
            Ok(mut skill) => {
                skill.insert("name", serde_yaml::Value::String(item.id.name.to_string()));
                item.rewritten_content = Some(skill.render());
            }
            Err(error) => diag.warn_advisory(
                "rewrite-failed",
                format!(
                    "could not rewrite skill name in {}: {error}",
                    package_location(&item.source_name, &skill_path)
                ),
            ),
        }
    }

    let mut rewritten = Vec::new();
    for (position, item) in target.with_displaced().enumerate() {
        if item.id.kind != ItemKind::Agent {
            continue;
        }
        let (source_path, source_name, installed_name, content) = {
            let content = match &item.rewritten_content {
                Some(content) => content.clone(),
                None => match std::fs::read_to_string(&item.source_path) {
                    Ok(content) => content,
                    Err(_) => continue,
                },
            };
            (
                item.source_path.clone(),
                item.source_name.clone(),
                item.id.name.clone(),
                content,
            )
        };

        let skill_renames =
            index.visible_renames(target, graph, dep_precedence, &source_name, ItemKind::Skill);
        let subagent_renames =
            index.visible_renames(target, graph, dep_precedence, &source_name, ItemKind::Agent);
        let rewrite_name = index
            .renamed_agents
            .contains(&(source_name.clone(), installed_name.clone()));
        if skill_renames.is_empty() && subagent_renames.is_empty() && !rewrite_name {
            continue;
        }

        let mut rewritten_content = content;
        let mut changed = false;
        if rewrite_name {
            match frontmatter::parse(&rewritten_content) {
                Ok(mut frontmatter) => {
                    frontmatter.insert(
                        "name",
                        serde_yaml::Value::String(installed_name.to_string()),
                    );
                    rewritten_content = frontmatter.render();
                    changed = true;
                }
                Err(error) => diag.warn_advisory(
                    "rewrite-failed",
                    format!(
                        "could not rewrite agent name in {}: {error}",
                        package_location(&source_name, &source_path)
                    ),
                ),
            }
        }
        rewrite_content_for_agent(
            &mut rewritten_content,
            &skill_renames,
            "skill",
            &source_path,
            frontmatter::rewrite_content_skills,
            diag,
            &mut changed,
        );
        rewrite_content_for_agent(
            &mut rewritten_content,
            &subagent_renames,
            "subagent",
            &source_path,
            frontmatter::rewrite_content_subagents,
            diag,
            &mut changed,
        );
        if changed {
            rewritten.push((position, rewritten_content));
        }
    }
    let mut rewritten = rewritten.into_iter().peekable();
    for (position, item) in target.with_displaced_mut().enumerate() {
        if let Some((_, content)) = rewritten.next_if(|(at, _)| *at == position) {
            item.rewritten_content = Some(content);
        }
    }

    Ok(())
}

fn ordered_agent_deps(
    graph: &ResolvedGraph,
    source_name: &SourceName,
    dep_precedence: &[SourceName],
) -> Vec<SourceName> {
    // The consumer's own package has no resolved node: its items may reference
    // every declared dependency, in declaration order.
    let Some(node) = graph.nodes.get(source_name) else {
        return dep_precedence.to_vec();
    };

    let mut ordered = Vec::new();
    for dep in dep_precedence {
        if node.deps().any(|candidate| candidate == *dep) {
            ordered.push(dep.clone());
        }
    }
    for dep in node.deps() {
        if !ordered.contains(&dep) {
            ordered.push(dep);
        }
    }
    ordered
}

fn renames_for_agent(
    target: &TargetState,
    source_name: &SourceName,
    agent_deps: &[SourceName],
    referenced_kind: ItemKind,
    renames: &HashMap<ItemName, Vec<(ItemName, SourceName)>>,
) -> IndexMap<String, String> {
    let mut renames_for_agent = IndexMap::new();
    for (original_name, entries) in renames {
        let selected = entries.iter().find(|(_, source)| source == source_name);
        let selected =
            if selected.is_none() && target.provides(source_name, referenced_kind, original_name) {
                None
            } else {
                selected.or_else(|| {
                    agent_deps
                        .iter()
                        .find_map(|dep| entries.iter().find(|(_, source)| source == dep))
                })
            };
        if let Some((new_name, _)) = selected {
            renames_for_agent.insert(original_name.to_string(), new_name.to_string());
        }
    }
    renames_for_agent
}

/// `agents/<file>` or `skills/<name>/SKILL.md` within its package: a path inside the cache or
/// an archive is no use to the person reading the warning.
fn package_relative(path: &std::path::Path) -> String {
    let parts: Vec<_> = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    match parts
        .iter()
        .rposition(|part| part == "agents" || part == "skills")
    {
        Some(at) => parts[at..].join("/"),
        None => parts.last().cloned().unwrap_or_default(),
    }
}

fn package_location(source_name: &SourceName, path: &std::path::Path) -> String {
    format!("{source_name}: {}", package_relative(path))
}

fn rewrite_content_for_agent(
    content: &mut String,
    renames: &IndexMap<String, String>,
    label: &str,
    source_path: &std::path::Path,
    rewrite_content: ContentRewriteFn,
    diag: &mut DiagnosticCollector,
    changed: &mut bool,
) {
    if renames.is_empty() {
        return;
    }

    match rewrite_content(content, renames) {
        Ok(Some(new_content)) => {
            *content = new_content;
            *changed = true;
        }
        Ok(None) => {}
        Err(e) => {
            diag.warn_advisory(
                "rewrite-failed",
                format!(
                    "could not rewrite {label} refs in {}: {e}",
                    package_relative(source_path)
                ),
            );
        }
    }
}
