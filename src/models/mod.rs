//! Model catalog — aliases with direct model pinning and optional discovery filters,
//! dependency-tree config merge, and models.dev ingestion. Persisted catalog
//! refresh lifecycle lives in `catalog_cache`.
//!
//! Model aliases map short names (opus, sonnet, codex) to concrete model IDs.
//! Two modes:
//! - **Pinned**: explicit model ID, with optional `match`/`exclude` discovery filters.
//! - **AutoResolve**: pattern-based resolution against a cached model catalog.
//!
//! Merge precedence: consumer > deps (declaration order).

use indexmap::IndexMap;
use serde::Serialize;

use crate::diagnostic::DiagnosticCollector;
use mars_schema::agent::EffortRequest;

pub mod availability;
pub(crate) mod catalog;
mod catalog_api;
mod catalog_cache;
mod dependencies;
pub mod harness;
pub mod harness_model;
pub mod possible;
pub mod probes;
pub mod reasoning;
pub mod slug_tiers;

pub use availability::ModelAvailability;
pub use catalog_api::default_catalog_providers;
pub use catalog_cache::{
    BackgroundRefresh, ModelsCache, RefreshMode, RefreshOutcome,
    ensure_fresh_with_catalog_providers, is_mars_offline, now_unix_secs, now_unix_secs_value,
    read_cache, refresh_diagnostic, run_background_refresh,
};
pub(crate) use dependencies::{
    declaration_ordered_dep_models, dependency_model_aliases, merged_model_aliases,
};
pub use mars_schema::alias::{ModelAlias, ModelSpec, overlay_aliases};
pub use mars_schema::models::{
    CachedModel, auto_resolve_all, catalog_provider_canonical, glob_match,
    infer_provider_from_model_id, sort_best_first,
};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessSource {
    Explicit,
    AutoDetected,
    Unavailable,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedAlias {
    pub name: String,
    pub model_id: String,
    pub provider: String,
    pub harness: Option<String>,
    pub harness_source: HarnessSource,
    pub harness_candidates: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompting: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<EffortRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autocompact: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autocompact_pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub availability: Option<ModelAvailability>,
}

/// Whether `token` is neither an alias nor a model any provider of the catalog lists, so no
/// launch could run it. A model of a provider outside `catalog_providers` exists: a list passes
/// it over, and asking for it runs it. An empty catalog (offline first sync, failed refresh, a
/// preview) lists nothing for any token, so it never says "unknown": it can't tell.
pub fn names_no_model(
    token: &str,
    aliases: &indexmap::IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> bool {
    let (raw, _) = split_provider_constrained_model_token(token);
    !(cache.models.is_empty() && cache.catalog.is_empty())
        && !aliases.contains_key(token)
        && !cache.models.iter().any(|model| model.id == raw)
        && !cache.catalog.lists(&raw)
}

/// The lab that made `id`: from models.dev's `canonical_model_id` across every provider in
/// `catalog`, falling back to [`infer_provider_from_model_id`] on what follows the last `/`.
pub(crate) fn model_family(id: &str, catalog: &catalog::Catalog) -> Option<String> {
    if let Some(lab) = catalog.lab_of(id) {
        return Some(lab.to_string());
    }
    let bare = catalog::bare_model_id(id.trim());
    infer_provider_from_model_id(bare).map(str::to_string)
}

/// What to say of a name that is neither an alias nor a model the catalog lists.
pub fn no_such_model(token: &str) -> String {
    format!(
        "no alias or model named `{token}` exists. Define one with `mars models alias {token} <model-id>`"
    )
}

pub fn catalog_model_slugs(cache: &ModelsCache) -> Vec<String> {
    cache
        .models
        .iter()
        .map(|model| {
            format!(
                "{}/{}",
                crate::routing::slug::normalize_provider(&model.provider),
                model.id
            )
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelsRefreshControl {
    pub catalog_mode: RefreshMode,
    pub probe_refresh: crate::models::probes::ProbeRefreshMode,
}

impl ModelsRefreshControl {
    pub fn background() -> Self {
        Self {
            catalog_mode: RefreshMode::Background,
            probe_refresh: crate::models::probes::ProbeRefreshMode::Background,
        }
    }
}

pub fn resolve_models_refresh_control(
    refresh_models: bool,
    no_refresh_models: bool,
) -> Result<ModelsRefreshControl, crate::error::MarsError> {
    use crate::error::ConfigError;
    use crate::models::probes::ProbeRefreshMode;

    if refresh_models && no_refresh_models {
        return Err(crate::error::MarsError::Config(ConfigError::Invalid {
            message: "--refresh-models and --no-refresh-models cannot be used together".to_string(),
        }));
    }

    Ok(if no_refresh_models {
        ModelsRefreshControl {
            catalog_mode: RefreshMode::Offline,
            probe_refresh: ProbeRefreshMode::Skip,
        }
    } else if refresh_models {
        ModelsRefreshControl {
            catalog_mode: RefreshMode::Force,
            probe_refresh: ProbeRefreshMode::Synchronous,
        }
    } else {
        ModelsRefreshControl::background()
    })
}

pub fn dependency_alias_snapshot(deps: &[ResolvedDepModels]) -> IndexMap<String, ModelAlias> {
    let mut merged = IndexMap::new();
    for dep in deps {
        for (name, alias) in &dep.models {
            if !merged.contains_key(name) {
                merged.insert(name.clone(), alias.clone());
            }
        }
    }
    merged
}

/// The aliases a project resolves against: built-ins when no layer sets routing, else the layers
/// alone. A consumer entry with no routing still has the built-in of its name below it.
pub fn merged_runtime_aliases(
    dependency_aliases: &IndexMap<String, ModelAlias>,
    project_aliases: Option<&IndexMap<String, ModelAlias>>,
) -> IndexMap<String, ModelAlias> {
    let project = project_aliases.cloned().unwrap_or_default();
    let merged = overlay_aliases(
        &builtin_floor(dependency_aliases, &project),
        dependency_aliases,
    );
    overlay_aliases(&merged, &project)
}

/// What sits below the layers: every built-in when no layer sets routing, else only the
/// Why an alias that sets no `model` or `match`, with nothing below it, resolves nothing.
pub(crate) fn alias_has_no_model(name: &str) -> String {
    format!("alias `{name}` has no model: it sets none and no layer below defines `{name}`")
}

/// built-ins a routing-less consumer entry names, so its note or effort lands on something.
fn builtin_floor(
    dependency_aliases: &IndexMap<String, ModelAlias>,
    consumer: &IndexMap<String, ModelAlias>,
) -> IndexMap<String, ModelAlias> {
    let routes = |aliases: &IndexMap<String, ModelAlias>| {
        aliases
            .values()
            .any(|alias| !matches!(alias.spec, ModelSpec::Inherit))
    };
    let builtins = builtin_aliases();
    if !routes(dependency_aliases) && !routes(consumer) {
        return builtins;
    }
    builtins
        .into_iter()
        .filter(|(name, _)| {
            consumer
                .get(name)
                .is_some_and(|alias| matches!(alias.spec, ModelSpec::Inherit))
        })
        .collect()
}

pub fn resolve_with_alias_prefix_static(
    input: &str,
    aliases: &IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Option<ResolvedAlias> {
    let pattern = if input.contains('*') {
        input.to_string()
    } else {
        format!("*{}*", input)
    };
    let base_alias = alias_prefix_base(input, aliases);
    let mut deduped: IndexMap<String, CachedModel> = IndexMap::new();

    if let Some(alias) = base_alias
        && let Some((model, provider)) = match &alias.spec {
            ModelSpec::Pinned { model, provider } => Some((model, provider)),
            ModelSpec::PinnedWithMatch {
                model, provider, ..
            } => Some((model, provider)),
            ModelSpec::AutoResolve { .. } | ModelSpec::Inherit => None,
        }
    {
        let provider_filter = provider
            .as_deref()
            .or_else(|| infer_provider_from_model_id(model));
        for candidate in &cache.models {
            if !glob_match(&pattern, &candidate.id) {
                continue;
            }
            if let Some(provider_filter) = provider_filter
                && catalog_provider_canonical(&candidate.provider_key)
                    != catalog_provider_canonical(provider_filter)
            {
                continue;
            }
            deduped
                .entry(candidate.id.clone())
                .or_insert_with(|| candidate.clone());
        }
    }

    for alias in aliases.values() {
        for candidate in alias.selected(&cache.models) {
            if glob_match(&pattern, &candidate.id) {
                deduped
                    .entry(candidate.id.clone())
                    .or_insert_with(|| candidate.clone());
            }
        }
    }

    let mut candidates: Vec<&CachedModel> = deduped.values().collect();
    sort_best_first(&mut candidates);

    let winner = candidates.into_iter().next()?;
    let provider = winner.provider.to_ascii_lowercase();
    let (default_effort, autocompact, autocompact_pct) = match base_alias {
        Some(ModelAlias {
            default_effort,
            autocompact,
            autocompact_pct,
            spec: ModelSpec::Pinned { .. } | ModelSpec::PinnedWithMatch { .. },
            ..
        }) => (*default_effort, *autocompact, *autocompact_pct),
        _ => (None, None, None),
    };
    Some(ResolvedAlias {
        name: input.to_string(),
        model_id: winner.id.clone(),
        provider: provider.clone(),
        harness: None,
        harness_source: HarnessSource::Unavailable,
        harness_candidates: harness::harness_candidates_for_provider(&provider),
        description: winner.description.clone(),
        prompting: base_alias.and_then(|a| a.prompting()).map(str::to_owned),
        note: base_alias.and_then(|a| a.note()).map(str::to_owned),
        default_effort,
        autocompact,
        autocompact_pct,
        availability: None,
    })
}

pub(crate) fn alias_prefix_base<'a>(
    input: &str,
    aliases: &'a IndexMap<String, ModelAlias>,
) -> Option<&'a ModelAlias> {
    aliases
        .iter()
        .filter(|(name, _)| {
            !name.is_empty()
                && input.len() > name.len()
                && input.starts_with(name.as_str())
                && input.as_bytes().get(name.len()) == Some(&b'-')
        })
        .max_by_key(|(name, _)| name.len())
        .map(|(_, alias)| alias)
}

pub fn builtin_aliases() -> IndexMap<String, ModelAlias> {
    let mut m = IndexMap::new();
    let add = |m: &mut IndexMap<String, ModelAlias>,
               name: &str,
               provider: &str,
               match_patterns: &[&str],
               exclude: &[&str]| {
        m.insert(
            name.to_string(),
            ModelAlias {
                harness: None,
                description: None,
                prompting: None,
                note: None,
                append_instructions: None,
                default_effort: None,
                autocompact: None,
                autocompact_pct: None,
                spec: ModelSpec::AutoResolve {
                    provider: Some(provider.to_string()),
                    match_patterns: match_patterns.iter().map(|s| s.to_string()).collect(),
                    exclude_patterns: exclude.iter().map(|s| s.to_string()).collect(),
                },
            },
        );
    };
    add(&mut m, "opus", "anthropic", &["*opus*"], &[]);
    add(&mut m, "sonnet", "anthropic", &["*sonnet*"], &[]);
    add(&mut m, "haiku", "anthropic", &["*haiku*"], &[]);
    add(
        &mut m,
        "codex",
        "openai",
        &["*codex*"],
        &["*-mini", "*-spark", "*-max"],
    );
    add(
        &mut m,
        "gpt",
        "openai",
        &["gpt-5*"],
        &["*codex*", "*-mini", "*-nano", "*-chat", "*-turbo"],
    );
    add(
        &mut m,
        "gemini",
        "google",
        &["gemini*", "*pro*"],
        &["*-customtools"],
    );
    m
}

pub struct ResolvedDepModels {
    pub source_name: String,
    pub models: IndexMap<String, ModelAlias>,
}

pub fn merge_model_config(
    consumer: &IndexMap<String, ModelAlias>,
    deps: &[ResolvedDepModels],
    diag: &mut DiagnosticCollector,
    cache: Option<&ModelsCache>,
) -> IndexMap<String, ModelAlias> {
    #[derive(Clone)]
    struct DepWinner {
        source_name: String,
        alias: ModelAlias,
    }

    let dep_aliases = dependency_alias_snapshot(deps);
    let mut merged = builtin_floor(&dep_aliases, consumer);

    let mut dep_provided: std::collections::HashMap<String, DepWinner> =
        std::collections::HashMap::new();

    for dep in deps {
        for (name, alias) in &dep.models {
            if let Some(winner) = dep_provided.get(name) {
                if consumer.contains_key(name) {
                    continue;
                }
                let message = if let Some(cache) = cache {
                    let (winner_formatted, winner_model_id) =
                        format_alias_resolution_for_diag(&winner.alias, &winner.source_name, cache);
                    let (loser_formatted, loser_model_id) =
                        format_alias_resolution_for_diag(alias, &dep.source_name, cache);
                    if winner_model_id.is_some() && winner_model_id == loser_model_id {
                        format!(
                            "model alias `{name}` defined by both `{}` and `{}` — using {} (declared first)\n  both resolve to {}\n  → add [models.{name}] to your mars.toml to resolve explicitly",
                            winner.source_name,
                            dep.source_name,
                            winner.source_name,
                            winner_model_id.unwrap_or_default(),
                        )
                    } else {
                        format!(
                            "model alias `{name}` defined by both `{}` and `{}` — using {} (declared first)\n  {winner_formatted}, {loser_formatted}\n  → add [models.{name}] to your mars.toml to resolve explicitly",
                            winner.source_name, dep.source_name, winner.source_name,
                        )
                    }
                } else {
                    format!(
                        "model alias `{name}` defined by both `{}` and `{}` — using {} (declared first)\n  → add [models.{name}] to your mars.toml to resolve explicitly",
                        winner.source_name, dep.source_name, winner.source_name,
                    )
                };
                diag.warn_with_context("model-alias-conflict", message, dep.source_name.clone());
            } else {
                merged.insert(name.clone(), alias.clone());
                dep_provided.insert(
                    name.clone(),
                    DepWinner {
                        source_name: dep.source_name.clone(),
                        alias: alias.clone(),
                    },
                );
            }
        }
    }

    let merged = overlay_aliases(&merged, consumer);
    for name in consumer.keys() {
        if matches!(
            merged.get(name).map(|alias| &alias.spec),
            Some(ModelSpec::Inherit)
        ) {
            diag.warn(
                "model-alias-unrouted",
                format!("`[models.{name}]` sets no model and no layer below defines `{name}`"),
            );
        }
    }
    merged
}
pub fn resolve_all_static(
    aliases: &IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> IndexMap<String, ResolvedAlias> {
    aliases
        .keys()
        .filter_map(|name| {
            resolve_one_static(name, aliases, cache).map(|resolved| (name.clone(), resolved))
        })
        .collect()
}

pub fn resolve_one_static(
    name: &str,
    aliases: &IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Option<ResolvedAlias> {
    let alias = aliases.get(name)?;
    let (model_id, provider) = resolve_model_and_provider(alias, cache)?;
    Some(ResolvedAlias {
        name: name.to_string(),
        model_id,
        provider,
        harness: None,
        harness_source: HarnessSource::Unavailable,
        harness_candidates: Vec::new(),
        description: alias.description().map(str::to_owned),
        prompting: alias.prompting().map(str::to_owned),
        note: alias.note().map(str::to_owned),
        default_effort: alias.default_effort,
        autocompact: alias.autocompact,
        autocompact_pct: alias.autocompact_pct,
        availability: None,
    })
}

pub fn resolve_model_id_for_alias(alias: &ModelAlias, cache: &ModelsCache) -> Option<String> {
    resolve_model_and_provider(alias, cache).map(|(model_id, _provider)| model_id)
}

pub fn resolve_provider_for_alias(alias: &ModelAlias, cache: &ModelsCache) -> Option<String> {
    let provider = resolve_model_and_provider(alias, cache)
        .map(|(_model_id, provider)| provider)
        .or_else(|| provider_from_alias_spec(alias));

    provider.filter(|value| crate::routing::slug::provider_is_resolved(value))
}

fn resolve_model_and_provider(alias: &ModelAlias, cache: &ModelsCache) -> Option<(String, String)> {
    let model_id = alias.resolve(&cache.models)?;
    let spec_provider = provider_from_alias_spec(alias);
    // An auto alias with no `provider` takes the resolved row's.
    let provider = if alias.pinned_model_id().is_some() {
        spec_provider
    } else {
        spec_provider.or_else(|| {
            cache
                .models
                .iter()
                .find(|m| m.id == model_id)
                .map(|m| m.provider.clone())
        })
    };
    Some((model_id, provider.unwrap_or_else(|| "unknown".to_string())))
}

/// Authored provider restriction, never inferred from a preferred harness.
/// A provider-qualified pinned model supplies a restriction when the field is absent.
pub(crate) fn provider_constraint_for_alias(alias: &ModelAlias) -> Option<String> {
    let (provider, model) = match &alias.spec {
        ModelSpec::Pinned { model, provider }
        | ModelSpec::PinnedWithMatch {
            model, provider, ..
        } => (provider.as_deref(), Some(model.as_str())),
        ModelSpec::AutoResolve { provider, .. } => (provider.as_deref(), None),
        ModelSpec::Inherit => (None, None),
    };
    provider
        .map(|provider| provider.trim().to_ascii_lowercase())
        .or_else(|| model.and_then(|model| split_provider_constrained_model_token(model).1))
}

fn provider_from_alias_spec(alias: &ModelAlias) -> Option<String> {
    match &alias.spec {
        ModelSpec::Pinned { model, provider }
        | ModelSpec::PinnedWithMatch {
            model, provider, ..
        } => provider
            .clone()
            .or_else(|| provider_constraint_for_alias(alias))
            .or_else(|| infer_provider_from_model_id(model).map(str::to_string)),
        ModelSpec::AutoResolve { provider, .. } => provider.clone(),
        ModelSpec::Inherit => None,
    }
}

fn format_alias_resolution_for_diag(
    alias: &ModelAlias,
    source_name: &str,
    cache: &ModelsCache,
) -> (String, Option<String>) {
    match &alias.spec {
        ModelSpec::Pinned { model, .. } => (
            format!("{source_name} → {model} (pinned)"),
            Some(model.clone()),
        ),
        ModelSpec::PinnedWithMatch { model, .. } => (
            format!("{source_name} → {model} (pinned+match)"),
            Some(model.clone()),
        ),
        ModelSpec::Inherit => (format!("{source_name} → <no routing>"), None),
        ModelSpec::AutoResolve { .. } => match alias.resolve(&cache.models) {
            Some(model_id) => (format!("{source_name} → {model_id}"), Some(model_id)),
            None => (format!("{source_name} → <unresolvable>"), None),
        },
    }
}

pub fn split_provider_constrained_model_token(token: &str) -> (String, Option<String>) {
    let trimmed = token.trim();
    let Some((provider, model_name)) = trimmed.split_once('/') else {
        return (trimmed.to_string(), None);
    };
    let provider = provider.trim();
    let model_name = model_name.trim();
    if provider.is_empty() || model_name.is_empty() {
        return (trimmed.to_string(), None);
    }
    (model_name.to_string(), Some(provider.to_ascii_lowercase()))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn note_only(note: &str) -> ModelAlias {
        ModelAlias {
            harness: None,
            description: None,
            prompting: None,
            note: Some(note.into()),
            append_instructions: None,
            default_effort: None,
            autocompact: None,
            autocompact_pct: None,
            spec: ModelSpec::Inherit,
        }
    }

    fn pinned(model: &str) -> ModelAlias {
        ModelAlias {
            spec: ModelSpec::Pinned {
                model: model.into(),
                provider: None,
            },
            note: None,
            ..note_only("")
        }
    }

    fn one(name: &str, alias: ModelAlias) -> IndexMap<String, ModelAlias> {
        IndexMap::from([(name.to_string(), alias)])
    }

    #[test]
    fn a_routing_less_entry_over_nothing_keeps_the_builtins() {
        let project = one("opus", note_only("ask first"));
        let merged = merged_runtime_aliases(&IndexMap::new(), Some(&project));
        assert_eq!(merged.len(), builtin_aliases().len());
        assert_eq!(merged["opus"].note.as_deref(), Some("ask first"));
        assert_eq!(merged["opus"].spec, builtin_aliases()["opus"].spec);
    }

    #[test]
    fn a_routing_entry_replaces_the_builtins_and_a_routing_less_one_still_sits_on_its_own() {
        let mut project = one("mine", pinned("m-1"));
        project.insert("opus".into(), note_only("ask first"));
        let merged = merged_runtime_aliases(&IndexMap::new(), Some(&project));
        assert_eq!(merged.keys().collect::<Vec<_>>(), ["opus", "mine"]);
        assert_eq!(merged["opus"].spec, builtin_aliases()["opus"].spec);
        assert_eq!(merged["opus"].note.as_deref(), Some("ask first"));
    }

    #[test]
    fn merge_model_config_warns_for_a_routing_less_entry_with_nothing_below() {
        let mut consumer = one("mine", pinned("m-1"));
        consumer.insert("ghost".into(), note_only("x"));
        let mut diag = DiagnosticCollector::new();
        let merged = merge_model_config(&consumer, &[], &mut diag, None);
        assert!(matches!(merged["ghost"].spec, ModelSpec::Inherit));
        let warnings = diag.drain();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0]
                .message
                .contains("`[models.ghost]` sets no model")
        );
    }

    #[test]
    fn merge_model_config_layers_a_routing_less_entry_over_a_builtin_silently() {
        let consumer = one("opus", note_only("ask first"));
        let mut diag = DiagnosticCollector::new();
        let merged = merge_model_config(&consumer, &[], &mut diag, None);
        assert_eq!(merged["opus"].spec, builtin_aliases()["opus"].spec);
        assert!(diag.drain().is_empty());
    }
}
