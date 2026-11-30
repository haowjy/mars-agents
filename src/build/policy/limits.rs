//! The two lists that limit what Mars chooses for you: `harness_order` and `catalog_providers`.
//!
//! A list limits automatic choice; what a launch asks for always runs, through pass 2 of the
//! walk (`walk.rs`). This module decides whether one entry is outside the lists, for launch and
//! for native emission alike, and says which file supplied the list that left it out.

use indexmap::IndexMap;

use super::ModelList;
use crate::config::{ListSource, ListSources, Settings};
use crate::models::{self, ModelAlias, ModelsCache};
use crate::routing::report::{ListReport, ListSetting, PassedOverReport};

/// What pass 1 holds an entry to.
#[derive(Debug, Clone, Default)]
pub(crate) struct Limits {
    /// The harnesses `harness_order` lists, when it lists a harness Mars knows.
    harnesses: Option<Vec<String>>,
    /// `catalog_providers` when the key is set: the built-in set limits nothing but pattern
    /// aliases, which the cache already narrows.
    providers: Option<Vec<String>>,
    sources: ListSources,
}

impl Limits {
    pub(crate) fn new(settings: &Settings, sources: &ListSources) -> Self {
        Self {
            harnesses: crate::routing::limited_harnesses(settings.harness_order.as_deref()),
            providers: settings.catalog_providers.clone(),
            sources: sources.clone(),
        }
    }

    /// Whether either key is set: with none, nothing is passed over and the walk has one pass.
    pub(crate) fn is_set(&self) -> bool {
        self.harnesses.is_some() || self.providers.is_some()
    }

    /// Whether `catalog_providers` is set: only then does the catalog an alias resolves in differ
    /// from what a launch always read, so only then is a pattern alias that matched no row passed
    /// over.
    pub(crate) fn limits_catalog(&self) -> bool {
        self.providers.is_some()
    }

    /// The lists the project's layer replaced: what a launch would be held to had the user's
    /// own lists stood. Keys the project did not replace limit nothing.
    pub(crate) fn replaced(&self) -> Self {
        let replaced = |source: &Option<ListSource>| {
            source
                .as_ref()
                .filter(|source| source.replaces.is_some())
                .map(|source| source.replaced.clone())
        };
        Self {
            harnesses: replaced(&self.sources.harness_order)
                .and_then(|values| crate::routing::limited_harnesses(Some(&values))),
            providers: replaced(&self.sources.catalog_providers),
            sources: self.sources.clone(),
        }
    }

    /// The harnesses `harness_order` limits routing to in pass 1.
    pub(crate) fn harnesses(&self) -> Option<&[String]> {
        self.harnesses.as_deref()
    }

    /// The report of what limits a launch: the lists and their files.
    pub(crate) fn report(&self) -> (Option<ListReport>, Option<ListReport>) {
        let list = |values: &Option<Vec<String>>, source: &Option<ListSource>| {
            values.as_ref().map(|values| ListReport {
                values: values.clone(),
                file: source.as_ref().map(|source| path_text(&source.file)),
                replaces: source
                    .as_ref()
                    .and_then(|source| source.replaces.as_deref().map(path_text)),
            })
        };
        (
            list(&self.harnesses, &self.sources.harness_order),
            list(&self.providers, &self.sources.catalog_providers),
        )
    }

    /// The harness an entry names, if `harness_order` leaves it out.
    pub(crate) fn harness_outside(&self, named: &str) -> Option<PassedOverReport> {
        let listed = self.harnesses.as_ref()?;
        let named = mars_schema::harness::normalize_name(named)?;
        (!listed.contains(&named)).then(|| {
            passed_over(
                ListSetting::HarnessOrder,
                named,
                self.sources.harness_order.as_ref(),
            )
        })
    }

    /// Why a pattern alias that matched no row of the catalog the lists leave in is passed over:
    /// `found` is the alias's own `provider`. One `catalog_providers` leaves out is a pause;
    /// otherwise nothing excluded it.
    pub(crate) fn pattern_unmatched(&self, found: Option<String>) -> PassedOverReport {
        self.provider_outside(found.as_deref())
            .unwrap_or(PassedOverReport {
                setting: ListSetting::Catalog,
                outside: found,
                file: None,
                replaces: None,
            })
    }

    /// The aliases the agents' lists name that a set `catalog_providers` leaves out, one per alias:
    /// `(alias, why it is outside, the first agent that names it)`. Other aliases outside the set
    /// are what the list is for, and are not reported. A list holds the user config's lines for
    /// the agent and `[settings] default_model`, so those are named here too.
    pub(crate) fn aliases_outside<'a>(
        &self,
        lists: impl IntoIterator<Item = (&'a str, &'a ModelList)>,
        aliases: &IndexMap<String, ModelAlias>,
        cache: &ModelsCache,
    ) -> Vec<(String, PassedOverReport, String)> {
        let mut found: Vec<(String, PassedOverReport, String)> = Vec::new();
        for (agent, list) in lists {
            for entry in list.entries() {
                let token = entry.token.as_str();
                if found.iter().any(|(alias, ..)| alias == token) {
                    continue;
                }
                let Some(outside) = aliases.get(token).and_then(|alias| {
                    self.provider_outside(
                        models::resolve_provider_for_alias(alias, cache).as_deref(),
                    )
                }) else {
                    continue;
                };
                found.push((token.to_string(), outside, agent.to_string()));
            }
        }
        found
    }

    /// `models aliases` and `models list` show what `catalog_providers` lets through; this is the
    /// one line that says how many rows it left out, naming the key and its file.
    pub(crate) fn left_out_summary(
        &self,
        count: usize,
        singular: &str,
        plural: &str,
    ) -> Option<String> {
        if count == 0 || self.providers.is_none() {
            return None;
        }
        let file = self
            .sources
            .catalog_providers
            .as_ref()
            .map(|source| format!(" ({})", path_text(&source.file)))
            .unwrap_or_default();
        Some(format!(
            "{count} {} left out: {} provider is outside catalog_providers{file}",
            if count == 1 { singular } else { plural },
            if count == 1 { "its" } else { "their" },
        ))
    }

    /// Whether `catalog_providers` is set and leaves out the provider `alias` is on.
    pub(crate) fn leaves_out_alias(&self, alias: &ModelAlias, cache: &ModelsCache) -> bool {
        self.provider_outside(models::resolve_provider_for_alias(alias, cache).as_deref())
            .is_some()
    }

    /// The provider of an entry, if `catalog_providers` is set and leaves it out. An entry whose
    /// provider is unknown is not filtered.
    pub(crate) fn provider_outside(&self, provider: Option<&str>) -> Option<PassedOverReport> {
        let provider = provider?;
        let listed = self.providers.as_ref()?;
        (!mars_schema::models::provider_filter(listed)(provider)).then(|| {
            passed_over(
                ListSetting::CatalogProviders,
                provider.to_string(),
                self.sources.catalog_providers.as_ref(),
            )
        })
    }
}

fn passed_over(
    setting: ListSetting,
    outside: String,
    source: Option<&ListSource>,
) -> PassedOverReport {
    PassedOverReport {
        setting,
        outside: Some(outside),
        file: source.map(|source| path_text(&source.file)),
        replaces: source.and_then(|source| source.replaces.as_deref().map(path_text)),
    }
}

fn path_text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}
