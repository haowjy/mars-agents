//! `[settings] disabled-models` against a model, a route or a harness.

use mars_schema::HarnessId;
use mars_schema::disabled_models::{DisabledModel, DisabledModelTarget};

use super::catalog::Catalog;
use super::slug_tiers;
use crate::config::DisabledModelSource;
use crate::harness::registry;

/// Every config file's entries, and the catalog that says which lab made a model.
#[derive(Debug, Clone, Copy)]
pub struct DisabledModels<'a> {
    entries: &'a [DisabledModelSource],
    catalog: &'a Catalog,
}

impl<'a> DisabledModels<'a> {
    pub(crate) fn new(entries: &'a [DisabledModelSource], catalog: &'a Catalog) -> Self {
        Self { entries, catalog }
    }

    /// The entries that disable `model` wherever it runs. `provider` is the one its alias or
    /// token names: it tells the lab of a model the catalog does not know.
    pub(crate) fn of_model(
        &self,
        model: &str,
        provider: Option<&str>,
    ) -> Vec<&'a DisabledModelSource> {
        self.matching(model, provider, None)
    }

    /// The entries that disable running `model` on `harness` through `provider`. An empty
    /// `model` is the harness's own default, of which only the harness's provider is known.
    pub(crate) fn of_route(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        model: &str,
    ) -> Vec<&'a DisabledModelSource> {
        // A harness that serves other labs' models says nothing about who made one it doesn't know.
        let maker = if model.is_empty() {
            registry::connects_to(harness)
        } else {
            registry::native_provider(harness).or(provider)
        };
        let provider = registry::connects_to(harness).or(provider);
        let mut found = self.matching(model, maker, provider);
        if !registry::qualifies_slugs(harness) {
            let family = slug_tiers::family(model);
            if family != model {
                for source in self.matching(family, maker, provider) {
                    if !found.contains(&source) {
                        found.push(source);
                    }
                }
            }
        }
        found
    }

    /// Whether any entry names a lab. Without one, nothing needs a model's lab, and finding it
    /// decodes the whole catalog.
    fn names_a_lab(&self) -> bool {
        self.entries
            .iter()
            .any(|source| matches!(source.entry, DisabledModel::Lab(_)))
    }

    /// The lab that made `model`: `maker`'s own, when the name doesn't tell.
    fn lab(&self, model: &str, maker: Option<&str>) -> Option<String> {
        if !self.names_a_lab() {
            return None;
        }
        if model.is_empty() {
            return maker.map(str::to_string);
        }
        self.catalog.labs().lab_of_made_by(model, maker)
    }

    fn matching(
        &self,
        model: &str,
        maker: Option<&str>,
        provider: Option<&str>,
    ) -> Vec<&'a DisabledModelSource> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        let lab = self.lab(model, maker);
        let target = DisabledModelTarget {
            id: model,
            lab: lab.as_deref(),
            provider,
        };
        self.entries
            .iter()
            .filter(|source| source.entry.matches(&target))
            .collect()
    }

    /// What `of_route` could not judge about a route it let through.
    pub(crate) fn unchecked(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        model: &str,
    ) -> Option<String> {
        if model.is_empty() {
            let globs =
                |source: &DisabledModelSource| matches!(source.entry, DisabledModel::ModelGlob(_));
            let known =
                registry::native_provider(harness).is_some() && !self.entries.iter().any(globs);
            return (!self.entries.is_empty() && !known).then(|| {
                format!("no model is set, so {harness} runs its own default, which Mars can't check against `disabled-models`")
            });
        }
        if !self.names_a_lab() {
            return None;
        }
        let labs = self.catalog.labs();
        let maker = registry::native_provider(harness).or(provider);
        let known = labs.known_lab(model).is_some()
            || maker.is_some_and(|maker| labs.known_lab(&format!("{maker}/{model}")).is_some());
        (!known).then(|| {
            format!("Mars doesn't know which lab made `{model}`, so it can't check the `lab` entries of `disabled-models`")
        })
    }

    /// A warning for each `lab` and `model-glob` entry that covers nothing in the catalog.
    pub(crate) fn unknown_entries(&self) -> Vec<String> {
        if self.catalog.is_empty() {
            return Vec::new();
        }
        self.entries
            .iter()
            .filter_map(|source| {
                let problem = match &source.entry {
                    DisabledModel::Lab(lab) => {
                        if self.catalog.labs().labs().any(|known| source.entry.names_lab(known)) {
                            return None;
                        }
                        match self.catalog.labs().lab_of_prefix(lab) {
                            Some(made_by) => format!(
                                "`{lab}/` models are made by the lab `{made_by}`: write `{{ lab = \"{made_by}\" }}`"
                            ),
                            None => format!("Mars knows no lab `{lab}`"),
                        }
                    }
                    DisabledModel::ModelGlob(pattern) => {
                        if self.catalog.any_id(|id| {
                            source.entry.matches(&DisabledModelTarget { id, ..Default::default() })
                        }) {
                            return None;
                        }
                        format!("no model Mars knows matches `{pattern}`")
                    }
                    DisabledModel::Provider(_) => return None,
                };
                Some(format!("{source} disables nothing: {problem}"))
            })
            .collect()
    }
}

/// Why `subject` (a model, or a harness's default) may not run.
pub(crate) fn message(subject: &str, by: &[impl std::fmt::Display]) -> String {
    let by: Vec<String> = by.iter().map(ToString::to_string).collect();
    format!("{subject} is disabled by {}", by.join(", "))
}
