//! `[settings] disabled-models` against a model, a route or a harness.

use indexmap::IndexMap;
use mars_schema::HarnessId;
use mars_schema::alias::alias_meanings;
use mars_schema::disabled_models::{DisabledModel, DisabledModelTarget};

use super::catalog::Catalog;
use super::{ModelAlias, slug_tiers};
use crate::config::{DisabledModelSource, EffectiveProjectConfig};
use crate::harness::registry;

/// Every config file's entries, the catalog that says which lab made a model, and the alias
/// tables that say what a `model` entry covers ([`alias_meanings`]).
#[derive(Debug, Clone, Copy)]
pub struct DisabledModels<'a> {
    entries: &'a [DisabledModelSource],
    file_models: &'a [IndexMap<String, ModelAlias>],
    catalog: &'a Catalog,
    dependency_aliases: &'a IndexMap<String, ModelAlias>,
}

impl<'a> DisabledModels<'a> {
    pub(crate) fn new(
        config: &'a EffectiveProjectConfig,
        catalog: &'a Catalog,
        dependency_aliases: &'a IndexMap<String, ModelAlias>,
    ) -> Self {
        Self {
            entries: &config.disabled_model_sources,
            file_models: &config.file_models,
            catalog,
            dependency_aliases,
        }
    }

    /// The entries that disable `model` wherever it runs. `provider` is the one its alias or
    /// token names: it tells the lab of a model the catalog does not know, and the prefix the
    /// token was split from.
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
            maker,
        };
        self.entries
            .iter()
            .filter(|source| self.covers(source, &target))
            .collect()
    }

    fn covers(&self, source: &DisabledModelSource, target: &DisabledModelTarget<'_>) -> bool {
        source.entry.matches(target, self.aliases(source))
    }

    fn aliases(&self, source: &DisabledModelSource) -> impl Iterator<Item = &'a ModelAlias> {
        alias_meanings(
            source.entry.value(),
            self.dependency_aliases,
            self.file_models,
        )
    }

    /// What `of_route` could not judge about a route it let through.
    pub(crate) fn unchecked(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        model: &str,
    ) -> Option<String> {
        if model.is_empty() {
            let by_name = |source: &DisabledModelSource| {
                matches!(
                    source.entry,
                    DisabledModel::Model(_) | DisabledModel::ModelGlob(_)
                )
            };
            let known =
                registry::native_provider(harness).is_some() && !self.entries.iter().any(by_name);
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

    /// Whether an entry that goes by name takes any model of the catalog.
    fn covers_a_listed_model(&self, source: &DisabledModelSource) -> bool {
        self.catalog.any_id(|id| {
            let target = DisabledModelTarget {
                id,
                ..Default::default()
            };
            self.covers(source, &target)
        })
    }

    /// A warning for each `lab`, `model` and `model-glob` entry that covers nothing in the
    /// catalog.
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
                    DisabledModel::Model(name) => {
                        // A pinned alias covers its model whether or not the catalog lists it.
                        if self.aliases(source).any(|alias| alias.pinned_model_id().is_some())
                            || self.covers_a_listed_model(source)
                        {
                            return None;
                        }
                        if self.aliases(source).next().is_some() {
                            format!("alias `{name}` covers no model Mars knows")
                        } else {
                            format!(
                                "`{name}` is not an alias here, and Mars knows no model of that name"
                            )
                        }
                    }
                    DisabledModel::ModelGlob(pattern) => {
                        if self.covers_a_listed_model(source) {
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
