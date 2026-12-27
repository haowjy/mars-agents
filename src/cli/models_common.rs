//! Shared helpers for `mars models` CLI subcommands.

use crate::error::MarsError;
use crate::models::{self, ModelAlias};
use mars_schema::append_instructions::{
    AppendInstructionPiece, ReplacedInstructionPiece, ResolvedInstructions,
};
use mars_schema::config_layers::{AgentRules, ConfigLayers};
use mars_schema::model_rules::ModelName;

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

fn layers<'a>(
    project_config: Option<&'a crate::config::LoadedProjectConfig>,
    none: &'a ConfigLayers,
) -> &'a ConfigLayers {
    project_config.map_or(none, |loaded| &loaded.effective.layers)
}

/// One alias's own `append_instructions`.
pub(super) fn alias_instructions_for(
    name: &str,
    dependency_aliases: &indexmap::IndexMap<String, ModelAlias>,
    project_config: Option<&crate::config::LoadedProjectConfig>,
) -> ResolvedInstructions {
    let none = ConfigLayers::default();
    layers(project_config, &none).alias_instructions(name, dependency_aliases)
}

/// The `append_instructions` of a launch on `model` with no agent, and the warning for rules
/// skipped because they name several aliases of it.
pub(super) fn model_instructions_for(
    model: ModelName<'_>,
    aliases: &models::Aliases,
    project_config: Option<&crate::config::LoadedProjectConfig>,
    cache: &models::ModelsCache,
) -> (ResolvedInstructions, Option<String>) {
    let none = ConfigLayers::default();
    let layers = layers(project_config, &none);
    let agent = AgentRules::default();
    let aliases = aliases.view(&cache.models);
    let matched = layers.match_policies(&agent, model, &aliases);
    let instructions = layers.instructions(&agent, model, &aliases, &matched);
    (
        instructions,
        matched
            .ambiguous_aliases
            .and_then(|ambiguous| ambiguous.warning(|_, _| true)),
    )
}

/// Print active and replaced `append_instructions` pieces under `header`, indented by `indent`.
pub(super) fn print_instruction_block(
    header: &str,
    pieces: &[AppendInstructionPiece],
    replaced: &[ReplacedInstructionPiece],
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
    pieces: &[AppendInstructionPiece],
    replaced: &[ReplacedInstructionPiece],
    indent: &str,
) {
    print_instruction_block("Append-instructions:", pieces, replaced, indent);
}
