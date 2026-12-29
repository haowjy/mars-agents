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
use crate::error::MarsError;
use mars_schema::agent::EffortRequest;
use mars_schema::config_layers::AliasView;

pub mod availability;
pub(crate) mod catalog;
mod catalog_api;
mod catalog_cache;
mod dependencies;
pub(crate) mod disabled;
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
pub(crate) use dependencies::{dependency_aliases, merged_model_aliases};
pub(crate) use mars_schema::alias::builtin_floor;
pub use mars_schema::alias::{
    ModelAlias, ModelSpec, alias_has_no_model, builtin_aliases, merged_runtime_aliases,
    overlay_aliases, provider_constraint_for_alias, resolve_provider_for_alias,
    split_provider_constrained_model_token,
};
pub use mars_schema::models::{
    CachedModel, auto_resolve_all, catalog_provider_canonical, glob_match,
    infer_provider_from_model_id, sort_best_first,
};

/// The aliases a command reads, as one value: both tables have one type, and passing `merged`
/// for `dependency` would let a pin shrink what `disabled-models` covers.
#[derive(Debug, Clone, Default)]
pub struct Aliases {
    /// What a model token resolves through: the packages' under the composed config files'.
    pub merged: IndexMap<String, ModelAlias>,
    /// The packages', before any config file's.
    pub dependency: IndexMap<String, ModelAlias>,
}

impl Aliases {
    pub(crate) fn new(
        dependency: IndexMap<String, ModelAlias>,
        consumer: Option<&IndexMap<String, ModelAlias>>,
    ) -> Self {
        Self {
            merged: merged_runtime_aliases(&dependency, consumer),
            dependency,
        }
    }

    /// The packages' from the lock, under `consumer`.
    pub(crate) fn load(
        layout: &crate::layout::Layout,
        consumer: Option<&IndexMap<String, ModelAlias>>,
    ) -> Result<Self, MarsError> {
        let lock = crate::lock::load_for_runtime_aliases(layout)?;
        Ok(Self::of(&lock.installed, consumer))
    }

    /// [`Self::load`] for a caller that reads more of the lock.
    pub(crate) fn of(
        lock: &crate::lock::InstalledRecords,
        consumer: Option<&IndexMap<String, ModelAlias>>,
    ) -> Self {
        Self::new(lock.dependency_model_aliases.clone(), consumer)
    }

    pub(crate) fn view<'a>(&'a self, rows: &'a [CachedModel]) -> AliasView<'a> {
        AliasView {
            dependency: &self.dependency,
            merged: &self.merged,
            rows,
        }
    }
}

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

/// What to say of a name that is neither an alias nor a model the catalog lists.
pub fn no_such_model(token: &str) -> String {
    format!(
        "no alias or model named `{token}` exists. Define one with `{}`",
        crate::types::managed_cmd(&format!("mars models alias {token} <model-id>"))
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

fn dependency_alias_snapshot(deps: &[ResolvedDepModels]) -> IndexMap<String, ModelAlias> {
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

    // A whole ID is that model, never short for a longer name an alias also takes.
    let winner = if cache.models.iter().any(|model| model.id == input) {
        deduped.get(input)?
    } else {
        candidates.into_iter().next()?
    };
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
    let (model_id, provider) =
        mars_schema::alias::resolve_model_and_provider(alias, &cache.models)?;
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
