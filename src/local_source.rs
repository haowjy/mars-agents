//! Self source selection: `.mars-src/` overrides the declared package.
//!
//! Both authored roots are prepared through `mars-schema`; shadow selection is
//! consumer policy applied to those prepared definition lists.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::diagnostic::DiagnosticCollector;
use crate::discover::DiscoveredItem;
use crate::error::MarsError;
use crate::layout::Layout;
use mars_schema::item::{DefinitionKind, ItemKind};
use mars_schema::prepare::{PrepareContext, PreparedDefinition};
use mars_schema::selection::{Definition, SelectionFacts};

pub use mars_schema::prepare::LOCAL_SOURCE_DIR;

#[derive(Debug, Clone)]
pub struct LocalDiscoveredItem {
    pub discovered: DiscoveredItem,
    pub root: PathBuf,
    pub(crate) content: LocalItemContent,
}

#[derive(Debug, Clone)]
pub(crate) enum LocalItemContent {
    Prepared {
        definition: Box<PreparedDefinition>,
        payload: Vec<mars_schema::prepare::PayloadEntry>,
    },
    Binary,
    Hook(Box<crate::compiler::hooks::ParsedHookItem>),
    Mcp(Box<crate::compiler::mcp::ParsedMcpItem>),
}

impl LocalDiscoveredItem {
    pub fn disk_path(&self) -> PathBuf {
        self.root.join(&self.discovered.source_path)
    }
}

pub fn discover_local_items(
    layout: &Layout,
    package_name: Option<&str>,
    diag: &mut DiagnosticCollector,
) -> Result<Vec<LocalDiscoveredItem>, MarsError> {
    let local_root = layout.local_source();
    let project_root = layout.root();
    let mut selected = if local_root.is_dir() {
        let prepared = crate::package_prepare::prepare_authored(
            &local_root,
            PrepareContext::AuthoredLocal,
            None,
            diag,
        )?;
        let mut items = prepared_items(&local_root, Some("_self"), prepared);
        items.extend(binary_items(&local_root, true, diag)?);
        items
    } else {
        Vec::new()
    };

    let mut root_candidates = Vec::new();
    if package_name.is_some() {
        let prepared = crate::package_prepare::prepare_authored(
            project_root,
            PrepareContext::Package,
            None,
            diag,
        )?;
        root_candidates.extend(prepared_items(project_root, package_name, prepared));
    }
    // A package's own `bootstrap/` documents are for its consumers; v0.19.0 selected only the
    // package's Agents and skills (plus the project's hooks and MCP servers) as self items.
    root_candidates.extend(binary_items(project_root, false, diag)?);
    for candidate in root_candidates {
        if let Some(winner) = selected
            .iter()
            .find(|item| item.discovered.id == candidate.discovered.id)
        {
            diag.warn_advisory(
                "local-shadow",
                format!(
                    "self {} `{}` at `{}` shadows package source `{}`",
                    candidate.discovered.id.kind,
                    candidate.discovered.id.name,
                    winner.disk_path().display(),
                    candidate.disk_path().display(),
                ),
            );
        } else {
            selected.push(candidate);
        }
    }
    Ok(selected)
}

/// The project's own package as selection reads it. Its Agents' skill refs are left out: they are
/// judged by what is installed and pull nothing in, so only `[package.agents]` can.
pub(crate) fn own_package_facts(
    package: &crate::config::PackageInfo,
    items: &[LocalDiscoveredItem],
) -> SelectionFacts {
    let definitions = items.iter().filter_map(|item| match &item.content {
        LocalItemContent::Prepared { definition, .. } => Some(Definition {
            kind: definition.kind,
            slug: item.discovered.id.name.to_string(),
            output_path: definition.output_path.clone(),
            skills: Vec::new(),
        }),
        _ => None,
    });
    SelectionFacts {
        definitions: definitions.collect(),
        uses_providers: package.uses_providers.clone(),
        agents: package.agents.clone(),
        ..Default::default()
    }
}

/// Discover unstamped agent `.md` files under `targets` (`<target>/agents/<name>.md`)
/// that Mars did not write (neither carrying Mars's managed stamp, recorded in `old_lock`, nor
/// listed in this work tree's Mars block of git's `info/exclude`, which keeps unstamped files
/// from older Mars builds from being adopted on upgrade even after `.mars/` is deleted). Each
/// readable file joins the project's own `_self` items in place without moving or rewriting it;
/// an unreadable file stays untouched with one warning naming the problem.
///
/// Returns `(adopted_items, adopted_target_paths)` where `adopted_target_paths` holds the
/// `(target_root, "agents/<file>.md")` pairs that native emission must leave untouched and
/// unowned in `mars.lock`.
pub(crate) fn discover_adopted_target_agents(
    layout: &Layout,
    targets: &[String],
    old_lock: &crate::lock::InstalledRecords,
    already_selected: &[LocalDiscoveredItem],
    diag: &mut DiagnosticCollector,
) -> (Vec<LocalDiscoveredItem>, HashSet<(String, String)>) {
    let mut adopted = Vec::new();
    let mut adopted_paths = HashSet::new();
    if layout.kind() != crate::layout::RootKind::Project {
        return (adopted, adopted_paths);
    }
    let excluded = crate::sync::exclude::listed(layout);

    for target_name in targets {
        let target_root = layout.target(target_name);
        let canonical_target =
            dunce::canonicalize(&target_root).unwrap_or_else(|_| target_root.clone());
        let agents_dir = target_root.join("agents");
        let Ok(read_dir) = std::fs::read_dir(&agents_dir) else {
            continue;
        };
        let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());

        for entry in entries {
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            let dest_rel = format!("agents/{file_name}");
            if old_lock.contains_output(target_name, &dest_rel)
                || excluded.contains(&path)
                || excluded.contains(&canonical_target.join(&dest_rel))
            {
                continue;
            }
            let item_id = crate::lock::ItemId {
                kind: ItemKind::Agent,
                name: stem.into(),
            };
            if already_selected
                .iter()
                .chain(&adopted)
                .any(|item| item.discovered.id == item_id)
            {
                continue;
            }

            let display = format!("{target_name}/{dest_rel}");
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    diag.warn(
                        "adopt-in-place-unreadable",
                        format!(
                            "could not read `{display}` as an agent: {err}; leaving it as it is"
                        ),
                    );
                    continue;
                }
            };
            if crate::compiler::agents::stamp::has_stamp(&bytes, false) {
                continue;
            }
            if let Err(message) = crate::target::validate_agent_filename(stem) {
                diag.warn(
                    "adopt-in-place-unreadable",
                    format!(
                        "could not read `{display}` as an agent: {message}; leaving it as it is"
                    ),
                );
                continue;
            }
            let tree = match mars_schema::tree::FileTree::from_files([(dest_rel.clone(), bytes)]) {
                Ok(tree) => tree,
                Err(err) => {
                    diag.warn(
                        "adopt-in-place-unreadable",
                        format!(
                            "could not read `{display}` as an agent: {err}; leaving it as it is"
                        ),
                    );
                    continue;
                }
            };
            let (context, dialect) = match target_name.as_str() {
                ".claude" => (
                    PrepareContext::Package,
                    Some(mars_schema::dialect::Dialect::Claude),
                ),
                ".opencode" => (
                    PrepareContext::Package,
                    Some(mars_schema::dialect::Dialect::OpenCode),
                ),
                _ => (PrepareContext::AuthoredLocal, None),
            };
            let prepared = mars_schema::prepare::prepare(&tree, context, dialect);
            let first_error = prepared
                .diagnostics
                .values()
                .flatten()
                .chain(
                    prepared
                        .definitions
                        .first()
                        .into_iter()
                        .flat_map(|def| def.reading.diagnostics()),
                )
                .find(|d| d.severity == mars_schema::diagnostic::Severity::Error)
                .map(|d| d.message.clone());
            let definition = prepared.definitions.into_iter().next();
            let unreadable = first_error.is_some()
                || definition.as_ref().is_none_or(|def| {
                    matches!(
                        &def.reading,
                        mars_schema::read::Reading::Agent(read) if read.fields.is_none()
                    )
                });
            if unreadable {
                let reason = first_error.as_deref().unwrap_or("unreadable agent file");
                diag.warn(
                    "adopt-in-place-unreadable",
                    format!(
                        "could not read `{display}` as an agent: {reason}; leaving it as it is"
                    ),
                );
                continue;
            }
            let definition = definition.expect("checked above");
            adopted.push(LocalDiscoveredItem {
                discovered: DiscoveredItem {
                    id: item_id,
                    source_path: PathBuf::from(&dest_rel),
                },
                root: target_root.clone(),
                content: LocalItemContent::Prepared {
                    definition: Box::new(definition),
                    payload: Vec::new(),
                },
            });
            adopted_paths.insert((target_name.clone(), dest_rel));
        }
    }

    (adopted, adopted_paths)
}

fn binary_items(
    root: &Path,
    include_bootstrap: bool,
    diag: &mut DiagnosticCollector,
) -> Result<Vec<LocalDiscoveredItem>, MarsError> {
    let mut items = Vec::new();
    if include_bootstrap {
        items.extend(
            crate::discover::discover_bootstrap_surfaces(root, "_self", false, diag)?
                .into_iter()
                .map(|discovered| LocalDiscoveredItem {
                    discovered,
                    root: root.to_path_buf(),
                    content: LocalItemContent::Binary,
                }),
        );
    }
    items.extend(
        crate::compiler::hooks::discover_hook_items(
            root,
            "_self",
            crate::compiler::hooks::HookSource::Project,
            diag,
        )?
        .into_iter()
        .map(|hook| LocalDiscoveredItem {
            discovered: hook.discovered_item(root),
            root: root.to_path_buf(),
            content: LocalItemContent::Hook(Box::new(hook)),
        }),
    );
    items.extend(
        crate::compiler::mcp::discover_mcp_items(root, "_self", |_| true, diag)?
            .into_iter()
            .map(|mcp| {
                let source_path = mcp
                    .source_path
                    .parent()
                    .and_then(|path| path.strip_prefix(root).ok())
                    .expect("local MCP definition belongs to its authored root")
                    .to_path_buf();
                LocalDiscoveredItem {
                    discovered: DiscoveredItem {
                        id: crate::lock::ItemId {
                            kind: ItemKind::McpServer,
                            name: mcp.name.clone().into(),
                        },
                        source_path,
                    },
                    root: root.to_path_buf(),
                    content: LocalItemContent::Mcp(Box::new(mcp)),
                }
            }),
    );
    Ok(items)
}

fn prepared_items(
    root: &Path,
    flat_skill_name: Option<&str>,
    prepared: mars_schema::prepare::Prepared,
) -> Vec<LocalDiscoveredItem> {
    prepared
        .definitions
        .into_iter()
        .map(|mut definition| {
            if definition.source_path == "SKILL.md"
                && definition.slug == "skill"
                && let Some(name) = flat_skill_name
            {
                definition.slug = name.to_owned();
            }
            let kind = ItemKind::from(definition.kind);
            let source_path = match definition.kind {
                DefinitionKind::Agent => PathBuf::from(&definition.source_path),
                DefinitionKind::Skill if definition.source_path == "SKILL.md" => PathBuf::from("."),
                DefinitionKind::Skill => PathBuf::from(&definition.source_path)
                    .parent()
                    .expect("skill definition has a parent")
                    .to_path_buf(),
            };
            let prefix = if source_path == Path::new(".") {
                "".to_string()
            } else {
                format!("{}/", source_path.to_string_lossy().replace('\\', "/"))
            };
            let payload = prepared
                .payload
                .iter()
                .filter(|entry| prefix.is_empty() || entry.source_path.starts_with(&prefix))
                .cloned()
                .collect();
            LocalDiscoveredItem {
                discovered: DiscoveredItem {
                    id: crate::lock::ItemId {
                        kind,
                        name: definition.slug.clone().into(),
                    },
                    source_path,
                },
                root: root.to_path_buf(),
                content: LocalItemContent::Prepared {
                    definition: Box::new(definition),
                    payload,
                },
            }
        })
        .collect()
}

/// Resource exclusions for a flat self skill, relative to its source root.
/// Existing outputs may use absolute paths, dot segments, or symlink aliases.
pub(crate) fn flat_skill_excluded_paths(
    layout: &Layout,
    source_root: &Path,
    targets: &[String],
) -> Result<Vec<PathBuf>, MarsError> {
    let mut excluded: Vec<_> = crate::fs::FLAT_SKILL_EXCLUDED_TOP_LEVEL
        .iter()
        .map(PathBuf::from)
        .collect();
    let source_root = dunce::canonicalize(source_root)?;
    if source_root == dunce::canonicalize(layout.root())? {
        excluded.extend([PathBuf::from(LOCAL_SOURCE_DIR), PathBuf::from(".agents")]);
        excluded.extend(
            mars_schema::harness::ALL
                .iter()
                .map(|h| PathBuf::from(h.target_dir())),
        );
    }
    for target in targets {
        let path = std::path::absolute(layout.target(target))?;
        if let Ok(relative) = path.strip_prefix(&source_root) {
            excluded.push(relative.to_path_buf());
        }
        if let Ok(real_path) = dunce::canonicalize(&path)
            && let Ok(relative) = real_path.strip_prefix(&source_root)
        {
            excluded.push(relative.to_path_buf());
        }
    }
    Ok(excluded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mars_schema::item::ItemKind;
    use tempfile::TempDir;

    #[test]
    fn discovers_nested_items_under_mars_src() {
        let dir = TempDir::new().unwrap();
        let layout = Layout::project(dir.path());
        let agent_dir = layout.local_source().join("nested/agents");
        let skill_dir = layout.local_source().join("nested/skills/review");
        std::fs::create_dir_all(&agent_dir).unwrap();
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(agent_dir.join("local.md"), "# local").unwrap();
        std::fs::write(skill_dir.join("SKILL.md"), "# review").unwrap();

        let items = discover_local_items(&layout, None, &mut DiagnosticCollector::new()).unwrap();

        assert_eq!(items.len(), 2);
        assert!(items.iter().any(|item| {
            item.discovered.id.kind == ItemKind::Agent
                && item.discovered.source_path == Path::new("nested/agents/local.md")
        }));
        assert!(items.iter().any(|item| {
            item.discovered.id.kind == ItemKind::Skill
                && item.discovered.source_path == Path::new("nested/skills/review")
        }));
    }

    #[test]
    fn discovers_mars_src_not_repo_root() {
        let dir = TempDir::new().unwrap();
        let project_root = dir.path();

        std::fs::create_dir_all(project_root.join("skills").join("planning")).unwrap();
        std::fs::write(
            project_root
                .join("skills")
                .join("planning")
                .join("SKILL.md"),
            "# Legacy",
        )
        .unwrap();

        let layout = Layout::project(project_root);
        let preferred = layout.local_source().join("skills").join("planning");
        std::fs::create_dir_all(&preferred).unwrap();
        std::fs::write(preferred.join("SKILL.md"), "# Preferred").unwrap();

        let items = discover_local_items(&layout, None, &mut DiagnosticCollector::new()).unwrap();

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].discovered.id.kind, ItemKind::Skill);
        assert_eq!(items[0].discovered.id.name.as_str(), "planning");
        assert_eq!(items[0].root, layout.local_source());
    }
}
