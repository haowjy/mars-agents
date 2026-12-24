//! Shared helpers for `mars models` CLI subcommands.

use crate::error::MarsError;
use crate::models::{self, ModelAlias};

pub(super) fn load_project_config_layers_optional(
    layout: &crate::layout::Layout,
) -> Result<Option<crate::config::LoadedProjectConfig>, MarsError> {
    match crate::config::load_project_config_layers(layout) {
        Ok(loaded) => Ok(Some(loaded)),
        Err(MarsError::Config(crate::error::ConfigError::NotFound { .. })) => Ok(None),
        Err(err) => Err(err),
    }
}

pub(super) fn models_cache_ttl_hours(
    project_config: Option<&crate::config::LoadedProjectConfig>,
) -> u32 {
    project_config
        .map(|loaded| loaded.effective.settings.models_cache_ttl_hours())
        .unwrap_or_else(|| crate::config::Settings::default().models_cache_ttl_hours())
}

pub(super) fn catalog_providers(
    project_config: Option<&crate::config::LoadedProjectConfig>,
) -> Vec<String> {
    project_config
        .and_then(|loaded| loaded.effective.settings.catalog_providers.clone())
        .unwrap_or_else(models::default_catalog_providers)
}

/// Load model aliases by combining lock-persisted dependency aliases with the composed
/// consumer aliases.
pub(super) fn load_merged_aliases(
    layout: &crate::layout::Layout,
    consumer: Option<&indexmap::IndexMap<String, ModelAlias>>,
) -> Result<indexmap::IndexMap<String, ModelAlias>, MarsError> {
    let lock = crate::lock::load_for_runtime_aliases(layout)?;
    Ok(models::merged_runtime_aliases(
        &lock.dependency_model_aliases,
        consumer,
    ))
}

/// Resolve one alias's active and replaced `append_instructions` pieces with file provenance.
pub(super) fn alias_instructions_for(
    name: &str,
    dependency_aliases: &indexmap::IndexMap<String, ModelAlias>,
    project_config: Option<&crate::config::LoadedProjectConfig>,
) -> (
    Vec<crate::build::bundle::AppendInstructionPiece>,
    Vec<crate::build::bundle::ReplacedInstructionPiece>,
) {
    let config_layers = project_config
        .and_then(|loaded| loaded.effective.alias_instruction_layers.get(name))
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    crate::build::policy::fold_alias_instructions(name, dependency_aliases.get(name), config_layers)
}

/// Resolve every alias's active and replaced `append_instructions` pieces that currently resolve
/// to `canonical_id` (in alphabetical order of alias name, deduplicating active texts), matching a
/// launch on that model.
pub(super) fn model_instructions_for(
    canonical_id: &str,
    direct_alias: Option<&str>,
    merged: &indexmap::IndexMap<String, ModelAlias>,
    dependency_aliases: &indexmap::IndexMap<String, ModelAlias>,
    project_config: Option<&crate::config::LoadedProjectConfig>,
    cache: &models::ModelsCache,
) -> (
    Vec<crate::build::bundle::AppendInstructionPiece>,
    Vec<crate::build::bundle::ReplacedInstructionPiece>,
) {
    let resolving =
        crate::build::policy::resolving_alias_names(merged, canonical_id, cache, direct_alias);
    let empty_layers = indexmap::IndexMap::new();
    let alias_layers = project_config
        .map(|loaded| &loaded.effective.alias_instruction_layers)
        .unwrap_or(&empty_layers);
    crate::build::policy::collect_alias_instructions(dependency_aliases, alias_layers, &resolving)
}

/// Print active and replaced `append_instructions` pieces under `header`, indented by `indent`.
pub(super) fn print_instruction_block(
    header: &str,
    pieces: &[crate::build::bundle::AppendInstructionPiece],
    replaced: &[crate::build::bundle::ReplacedInstructionPiece],
    indent: &str,
) {
    if pieces.is_empty() && replaced.is_empty() {
        return;
    }
    println!("{indent}{header}");
    for piece in pieces {
        let origin = match &piece.name {
            Some(name) => format!("{}:{name}", piece.source),
            None => piece.source.clone(),
        };
        let file = piece
            .file
            .as_deref()
            .map(|f| format!("  {f}"))
            .unwrap_or_default();
        println!("{indent}  [{origin}{file}]");
        for line in piece.text.lines() {
            println!("{indent}    {line}");
        }
    }
    for piece in replaced {
        let origin = match &piece.name {
            Some(name) => format!("{}:{name}", piece.source),
            None => piece.source.clone(),
        };
        let file = piece
            .file
            .as_deref()
            .map(|f| format!("  {f}"))
            .unwrap_or_default();
        let by = piece
            .replaced_by
            .as_deref()
            .map(|f| format!(" (replaced by {f})"))
            .unwrap_or_else(|| " (replaced)".to_string());
        println!("{indent}  [replaced {origin}{file}{by}]");
        for line in piece.text.lines() {
            println!("{indent}    {line}");
        }
    }
}

/// Print active and replaced `append_instructions` pieces for a model or alias.
pub(super) fn print_alias_instructions_text(
    pieces: &[crate::build::bundle::AppendInstructionPiece],
    replaced: &[crate::build::bundle::ReplacedInstructionPiece],
    indent: &str,
) {
    print_instruction_block("Append-instructions:", pieces, replaced, indent);
}
