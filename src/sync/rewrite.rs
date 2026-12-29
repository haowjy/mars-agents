//! Rewriting names after renames: a renamed item's own `name:`, and the skills and agents that
//! agents and skills name.
//!
//! Every `rename`, of `mars.toml` and of the packages, is indexed before any content is rewritten, against the target
//! state left after unmanaged collisions are pruned. Then each agent and skill gets one rewrite pass.

use crate::diagnostic::DiagnosticCollector;
use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use crate::error::MarsError;
use crate::layer::is_machine_local;
use crate::sync::target::{ExplicitRename, TargetItem, TargetState};
use crate::types::SourceName;
use mars_schema::frontmatter;
use mars_schema::item::ItemKind;

type ContentRewriteFn =
    fn(&str, &IndexMap<String, String>) -> Result<Option<String>, frontmatter::FrontmatterError>;

/// Which references follow a rename. An item that names a skill or agent:
///
/// 1. follows the rename, if its own package's copy was renamed, or its package's `rename` gave the
///    copy a name that another `rename` then won over;
/// 2. else keeps the plain name, if anything is installed under it;
/// 3. else follows the renamed copy that ranks first in `layer::ClaimOrder`.
///
/// An item of the project (its own, or one of its packages') is settled by what the project
/// supplies, whatever this machine's user level or host adds or displaces: `mars.lock` records the
/// rewritten content, so it must come out the same on every machine. An item of the user level or
/// a host is recorded in `machine.lock` and is settled by everything installed here.
#[derive(Debug, Default)]
pub struct RenameIndex {
    for_project: References,
    for_machine: References,
}

/// Old name to new, as one set of installed items settles it.
#[derive(Debug, Default)]
struct References {
    /// For the items of a package that means a renamed copy by the old name
    /// ([`ExplicitRename::follower`]).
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
                .entry((rename.follower.clone(), kind))
                .or_default()
                .entry(old)
                .or_insert(new);
        }
        references
    }
}

impl RenameIndex {
    /// `explicit_renames` is in claim order, as `target::build` returns it.
    pub fn new(explicit_renames: &[ExplicitRename], target: &TargetState) -> Self {
        let of_project = |source: &SourceName| !is_machine_local(source.as_str());
        Self {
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

    fn is_empty(&self) -> bool {
        self.for_project.own.is_empty() && self.for_machine.own.is_empty()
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
    if index.is_empty() && target.with_left_out().all(|item| item.renamed.is_none()) {
        return Ok(());
    }

    let mut rewritten = Vec::new();
    for (position, item) in target.with_left_out().enumerate() {
        let source_path = match item.id.kind {
            ItemKind::Agent => item.source_path.clone(),
            ItemKind::Skill => item.source_path.join("SKILL.md"),
            _ => continue,
        };
        let kind = item.id.kind;
        let skill_renames = index.references(&item.source_name, ItemKind::Skill);
        let subagent_renames = index.references(&item.source_name, ItemKind::Agent);
        let rewrite_name = item.renamed.is_some();
        if skill_renames.is_empty() && subagent_renames.is_empty() && !rewrite_name {
            continue;
        }
        let content = match &item.rewritten_content {
            Some(content) => content.clone(),
            None => match std::fs::read_to_string(&source_path) {
                Ok(content) => content,
                Err(error) => {
                    if rewrite_name {
                        diag.warn_advisory(
                            "rewrite-failed",
                            format!(
                                "could not rewrite {kind} name in {}: {error}",
                                package_location(&item.source_name, &source_path)
                            ),
                        );
                    }
                    continue;
                }
            },
        };

        let mut rewritten_content = content;
        let mut changed = false;
        if rewrite_name {
            match frontmatter::parse(&rewritten_content) {
                Ok(mut frontmatter) => {
                    frontmatter.insert("name", serde_yaml::Value::String(item.id.name.to_string()));
                    rewritten_content = frontmatter.render();
                    changed = true;
                }
                Err(error) => diag.warn_advisory(
                    "rewrite-failed",
                    format!(
                        "could not rewrite {kind} name in {}: {error}",
                        package_location(&item.source_name, &source_path)
                    ),
                ),
            }
        }
        rewrite_references(
            &mut rewritten_content,
            &skill_renames,
            "skill",
            &source_path,
            frontmatter::rewrite_content_skills,
            diag,
            &mut changed,
        );
        rewrite_references(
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
    for (position, item) in target.with_left_out_mut().enumerate() {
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

fn rewrite_references(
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
