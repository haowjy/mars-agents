//! Rewriting names after renames: a renamed item's own `name:`, and the skills and agents that
//! agents name.
//!
//! Every `rename` of `mars.toml` is indexed before any content is rewritten, against the target
//! state left after unmanaged collisions are pruned. Then each agent gets one rewrite pass.

use crate::diagnostic::DiagnosticCollector;
use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use crate::error::MarsError;
use crate::layer::is_machine_local;
use crate::sync::target::{ExplicitRename, TargetItem, TargetState};
use crate::types::SourceName;
use mars_schema::frontmatter;
use mars_schema::item::ItemKind;
use mars_schema::names::ItemName;

type ContentRewriteFn =
    fn(&str, &IndexMap<String, String>) -> Result<Option<String>, frontmatter::FrontmatterError>;

/// Which references follow a rename. An item that names a skill or agent:
///
/// 1. follows the rename, if its own package's copy was renamed;
/// 2. else keeps the plain name, if anything is installed under it;
/// 3. else follows the renamed copy that ranks first in `layer::ClaimOrder`.
///
/// An item of the project (its own, or one of its packages') is settled by what the project
/// supplies, whatever this machine's user level or host adds or displaces: `mars.lock` records the
/// rewritten content, so it must come out the same on every machine. An item of the user level or
/// a host is recorded in `machine.lock` and is settled by everything installed here.
#[derive(Debug, Default)]
pub struct RenameIndex {
    /// Renamed items by installed name.
    renamed: HashSet<(SourceName, ItemKind, ItemName)>,
    for_project: References,
    for_machine: References,
}

/// Old name to new, as one set of installed items settles it.
#[derive(Debug, Default)]
struct References {
    /// For the items of the package whose copy was renamed.
    own: HashMap<(SourceName, ItemKind), IndexMap<String, String>>,
    /// For every other item. Holds only names nothing is installed under.
    others: HashMap<ItemKind, IndexMap<String, String>>,
}

impl References {
    /// `renames` is in claim order.
    fn new<'a>(
        renames: impl Iterator<Item = &'a ExplicitRename>,
        items: impl Iterator<Item = &'a TargetItem>,
    ) -> Self {
        let installed: HashSet<(ItemKind, &str)> = items
            .map(|item| (item.id.kind, item.id.name.as_str()))
            .collect();
        let mut references = Self::default();
        for rename in renames {
            let kind = rename.kind;
            // Whoever's copy won the new name, it names what is installed.
            if !installed.contains(&(kind, rename.new_name.as_str())) {
                continue;
            }
            let old = rename.original_name.to_string();
            let new = rename.new_name.to_string();
            if !installed.contains(&(kind, old.as_str())) {
                references
                    .others
                    .entry(kind)
                    .or_default()
                    .entry(old.clone())
                    .or_insert_with(|| new.clone());
            }
            references
                .own
                .entry((rename.source_name.clone(), kind))
                .or_default()
                .insert(old, new);
        }
        references
    }
}

impl RenameIndex {
    /// `explicit_renames` is in claim order, as `target::build` returns it.
    pub fn new(explicit_renames: &[ExplicitRename], target: &TargetState) -> Self {
        let of_project = |source: &SourceName| !is_machine_local(source.as_str());
        Self {
            renamed: explicit_renames
                .iter()
                .map(|rename| {
                    (
                        rename.source_name.clone(),
                        rename.kind,
                        rename.new_name.clone(),
                    )
                })
                .collect(),
            for_project: References::new(
                explicit_renames
                    .iter()
                    .filter(|rename| of_project(&rename.source_name)),
                target
                    .with_displaced()
                    .filter(|item| of_project(&item.source_name)),
            ),
            for_machine: References::new(explicit_renames.iter(), target.items.values()),
        }
    }

    /// Old name to new, for the references to `kind` in an item of `source_name`. Plugin builds
    /// also apply it to Markdown bodies, which sync leaves alone.
    pub(crate) fn references(
        &self,
        source_name: &SourceName,
        kind: ItemKind,
    ) -> IndexMap<String, String> {
        let settled = if is_machine_local(source_name.as_str()) {
            &self.for_machine
        } else {
            &self.for_project
        };
        let mut references = settled.others.get(&kind).cloned().unwrap_or_default();
        if let Some(own) = settled.own.get(&(source_name.clone(), kind)) {
            references.extend(own.clone());
        }
        references
    }
}

pub fn apply_renames(
    target: &mut TargetState,
    index: &RenameIndex,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    if index.renamed.is_empty() {
        return Ok(());
    }

    for item in target.with_displaced_mut().filter(|item| {
        item.id.kind == ItemKind::Skill
            && index.renamed.contains(&(
                item.source_name.clone(),
                ItemKind::Skill,
                item.id.name.clone(),
            ))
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

        let skill_renames = index.references(&source_name, ItemKind::Skill);
        let subagent_renames = index.references(&source_name, ItemKind::Agent);
        let rewrite_name =
            index
                .renamed
                .contains(&(source_name.clone(), ItemKind::Agent, installed_name.clone()));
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
