//! The two lists that limit what Mars chooses for you: `harness_order` and `catalog_providers`.
//!
//! A list limits automatic choice; what a launch asks for always runs, through pass 2 of the
//! walk (`walk.rs`). This module decides whether one entry is outside the lists, for launch and
//! for native emission alike, and says which file supplied the list that left it out.

use crate::config::{ListSource, ListSources, Settings};
use crate::routing::report::{ListReport, PassedOverReport};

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

    /// Whether `harness_order` limits routing in pass 1.
    pub(crate) fn limits_harnesses(&self) -> bool {
        self.harnesses.is_some()
    }

    pub(crate) fn is_set(&self) -> bool {
        self.harnesses.is_some() || self.providers.is_some()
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
        (!listed.contains(&named))
            .then(|| passed_over("harness_order", named, self.sources.harness_order.as_ref()))
    }

    /// A pattern alias that matches nothing `catalog_providers` (or the built-in set) lets
    /// through: `outside` is its provider, else its name.
    pub(crate) fn pattern_outside(&self, outside: String) -> PassedOverReport {
        passed_over(
            "catalog_providers",
            outside,
            self.sources.catalog_providers.as_ref(),
        )
    }

    /// The provider of an entry, if `catalog_providers` is set and leaves it out. An entry whose
    /// provider is unknown is not filtered.
    pub(crate) fn provider_outside(&self, provider: Option<&str>) -> Option<PassedOverReport> {
        let provider = provider?;
        let listed = self.providers.as_ref()?;
        (!mars_schema::models::provider_filter(listed)(provider)).then(|| {
            passed_over(
                "catalog_providers",
                provider.to_string(),
                self.sources.catalog_providers.as_ref(),
            )
        })
    }
}

fn passed_over(
    setting: &'static str,
    outside: String,
    source: Option<&ListSource>,
) -> PassedOverReport {
    PassedOverReport {
        setting,
        outside,
        file: source.map(|source| path_text(&source.file)),
        replaces: source.and_then(|source| source.replaces.as_deref().map(path_text)),
    }
}

fn path_text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}
