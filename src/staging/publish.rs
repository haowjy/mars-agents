use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use mars_schema::item::ItemKind;

#[derive(Debug, Clone)]
pub(crate) struct PublishInput {
    pub relative: PathBuf,
    pub item_kinds: std::collections::BTreeSet<ItemKind>,
}

pub(crate) fn inputs_for_items(
    package_root: &Path,
    items: &[crate::discover::DiscoveredItem],
    include_mcp: bool,
    diag: &mut DiagnosticCollector,
) -> Result<Vec<PublishInput>, MarsError> {
    let mut inputs = BTreeMap::<PathBuf, std::collections::BTreeSet<ItemKind>>::new();
    for item in items {
        inputs
            .entry(item.source_path.clone())
            .or_default()
            .insert(item.id.kind);
    }
    if include_mcp {
        for definition in crate::compiler::mcp::discover_mcp_definition_paths(package_root, diag)? {
            let relative = definition
                .parent()
                .expect("discovered MCP definition belongs to a server directory")
                .strip_prefix(package_root)
                .expect("discovered MCP definition is inside its package")
                .to_path_buf();
            inputs
                .entry(relative)
                .or_default()
                .insert(ItemKind::McpServer);
        }
    }
    Ok(inputs
        .into_iter()
        .map(|(relative, item_kinds)| PublishInput {
            relative,
            item_kinds,
        })
        .collect())
}

pub(crate) fn flat_skill_publish_exclusions(
    package_root: &Path,
) -> Result<Vec<PathBuf>, MarsError> {
    let mut excluded: Vec<PathBuf> = crate::fs::FLAT_SKILL_EXCLUDED_TOP_LEVEL
        .iter()
        .map(PathBuf::from)
        .chain(mars_schema::plugin_metadata::generated_root_paths().map(PathBuf::from))
        .collect();
    for entry in fs::read_dir(package_root)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if !file_type.is_dir() && !file_type.is_file() && !file_type.is_symlink() {
            excluded.push(PathBuf::from(entry.file_name()));
        }
    }
    excluded.sort();
    excluded.dedup();
    Ok(excluded)
}
