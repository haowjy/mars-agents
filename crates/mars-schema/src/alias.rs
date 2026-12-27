//! A `[models.<alias>]` table of `mars.toml`: how an alias names a model, and the pure
//! resolution of it over models.dev rows.
//!
//! Two kinds: a pinned alias names a model id (with optional `match`/`exclude` filters that
//! widen what it accepts), an `auto` alias selects from the catalog by `match`, `exclude` and
//! `provider`. Resolution is `models::auto_resolve_all`, so the CLI's snapshot and a host's rows
//! choose the same id.

use std::sync::LazyLock;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::agent::EffortRequest;
use crate::append_instructions::AppendInstructions;
use crate::disabled_models::{bare_model_id, comparable, name_matches, tails, without_variant};
use crate::model_rules::{ModelName, qualified};
use crate::models::{
    CachedModel, auto_resolve_all, glob_match, id_selected, infer_provider_from_model_id,
};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelAlias {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompting: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub append_instructions: Option<AppendInstructions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<EffortRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autocompact: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autocompact_pct: Option<u8>,
    #[serde(flatten)]
    pub spec: ModelSpec,
}

impl ModelAlias {
    pub fn pinned_model_id(&self) -> Option<&str> {
        match &self.spec {
            ModelSpec::Pinned { model, .. } | ModelSpec::PinnedWithMatch { model, .. } => {
                Some(model.as_str())
            }
            ModelSpec::AutoResolve { .. } | ModelSpec::Inherit => None,
        }
    }

    /// Whether a `disabled-models` entry naming this alias covers the model `id`, which runs as
    /// `provider`'s: its pinned `model`, or an ID `match` and `exclude` take. Whatever the alias
    /// resolves to is covered. Its own `provider` is not read, so another host's copy is too.
    pub fn covers(&self, id: &str, provider: Option<&str>) -> bool {
        let id = id.trim();
        let bare = bare_model_id(id);
        if bare.is_empty() {
            return false;
        }
        if self
            .pinned_model_id()
            .is_some_and(|pinned| name_matches(bare_model_id(pinned), id))
        {
            return true;
        }
        let (match_patterns, exclude_patterns) = match &self.spec {
            ModelSpec::Inherit | ModelSpec::Pinned { .. } => return false,
            ModelSpec::PinnedWithMatch {
                match_patterns,
                exclude_patterns,
                ..
            }
            | ModelSpec::AutoResolve {
                match_patterns,
                exclude_patterns,
                ..
            } => (match_patterns, exclude_patterns),
        };
        // As the resolver reads a row's ID, and with case and `.` against `-` folded.
        let takes = |spelling: &str| {
            [str::to_owned as fn(&str) -> String, comparable]
                .iter()
                .any(|read| {
                    let spelling = read(spelling);
                    let hits = |pattern: &String| glob_match(&read(pattern), &spelling);
                    match_patterns.iter().all(hits) && !exclude_patterns.iter().any(hits)
                })
        };
        // `qwen/qwen3-coder` as a token is `qwen3-coder` from `qwen`, which a `/` pattern needs
        // whole. Without one the prefix would only get an ID past an `exclude`.
        let named = provider
            .filter(|_| match_patterns.iter().any(|pattern| pattern.contains('/')))
            .map(|provider| format!("{provider}/{id}"));
        // Every `/` tail of the ID, and the name without the host's `:variant`.
        tails(named.as_deref().unwrap_or(id))
            .chain([without_variant(bare)])
            .any(takes)
    }

    /// The text fields as shown: an empty one is a layer clearing the text below it, and reads
    /// as none. Layers keep the empty string so it can clear.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref().filter(|text| !text.is_empty())
    }

    pub fn prompting(&self) -> Option<&str> {
        self.prompting.as_deref().filter(|text| !text.is_empty())
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_deref().filter(|text| !text.is_empty())
    }

    /// This entry as a higher layer over `lower`, field by field. The routing fields (`model`,
    /// `match`, `exclude`, `provider`, `harness`) move as one group: an entry that sets any of
    /// them drops all of `lower`'s. The rest inherit when unset. An empty `description`, `note`,
    /// `prompting` or `append_instructions` (`""` or `[]`) clears the lower one, and
    /// `...` in `append_instructions` splices the lower layer's text at that point.
    pub fn over(&self, lower: &ModelAlias) -> ModelAlias {
        let (harness, spec) = if matches!(self.spec, ModelSpec::Inherit) {
            (lower.harness.clone(), lower.spec.clone())
        } else {
            (self.harness.clone(), self.spec.clone())
        };
        ModelAlias {
            harness,
            description: self
                .description
                .clone()
                .or_else(|| lower.description.clone()),
            prompting: self.prompting.clone().or_else(|| lower.prompting.clone()),
            note: self.note.clone().or_else(|| lower.note.clone()),
            append_instructions: AppendInstructions::merge_layers(
                lower.append_instructions.as_ref(),
                self.append_instructions.as_ref(),
            ),
            default_effort: self.default_effort.or(lower.default_effort),
            autocompact: self.autocompact.or(lower.autocompact),
            autocompact_pct: self.autocompact_pct.or(lower.autocompact_pct),
            spec,
        }
    }
}

/// `higher`'s aliases over `base`'s: each name in both merges field by field (`ModelAlias::over`),
/// a name in one stays as it is. The one rule for config layers and for a dependency's aliases
/// under the consumer's.
pub fn overlay_aliases(
    base: &IndexMap<String, ModelAlias>,
    higher: &IndexMap<String, ModelAlias>,
) -> IndexMap<String, ModelAlias> {
    let mut merged = base.clone();
    for (name, alias) in higher {
        let layered = match base.get(name) {
            Some(lower) => alias.over(lower),
            None => alias.clone(),
        };
        merged.insert(name.clone(), layered);
    }
    merged
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelSpec {
    /// A layer that sets none of the routing fields: it takes them from the layer below.
    Inherit,
    Pinned {
        model: String,
        provider: Option<String>,
    },
    PinnedWithMatch {
        model: String,
        provider: Option<String>,
        match_patterns: Vec<String>,
        exclude_patterns: Vec<String>,
    },
    AutoResolve {
        provider: Option<String>,
        match_patterns: Vec<String>,
        exclude_patterns: Vec<String>,
    },
}

impl Serialize for ModelSpec {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            ModelSpec::Inherit => serializer.serialize_map(Some(0))?.end(),
            ModelSpec::Pinned { model, provider } => {
                let mut count = 1;
                if provider.is_some() {
                    count += 1;
                }
                let mut map = serializer.serialize_map(Some(count))?;
                map.serialize_entry("model", model)?;
                if let Some(provider) = provider {
                    map.serialize_entry("provider", provider)?;
                }
                map.end()
            }
            ModelSpec::PinnedWithMatch {
                model,
                provider,
                match_patterns,
                exclude_patterns,
            } => {
                let mut count = 2; // model + match
                if provider.is_some() {
                    count += 1;
                }
                if !exclude_patterns.is_empty() {
                    count += 1;
                }
                let mut map = serializer.serialize_map(Some(count))?;
                map.serialize_entry("model", model)?;
                map.serialize_entry("match", match_patterns)?;
                if let Some(provider) = provider {
                    map.serialize_entry("provider", provider)?;
                }
                if !exclude_patterns.is_empty() {
                    map.serialize_entry("exclude", exclude_patterns)?;
                }
                map.end()
            }
            ModelSpec::AutoResolve {
                provider,
                match_patterns,
                exclude_patterns,
            } => {
                let mut count = 1; // match
                if provider.is_some() {
                    count += 1;
                }
                if !exclude_patterns.is_empty() {
                    count += 1;
                }
                let mut map = serializer.serialize_map(Some(count))?;
                if let Some(provider) = provider {
                    map.serialize_entry("provider", provider)?;
                }
                map.serialize_entry("match", match_patterns)?;
                if !exclude_patterns.is_empty() {
                    map.serialize_entry("exclude", exclude_patterns)?;
                }
                map.end()
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawModelAlias {
    harness: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    prompting: Option<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default, alias = "append-instructions")]
    append_instructions: Option<AppendInstructions>,
    #[serde(default)]
    native: Option<toml::Value>,
    #[serde(default)]
    default_effort: Option<String>,
    #[serde(default)]
    autocompact: Option<toml::Value>,
    #[serde(default)]
    autocompact_pct: Option<toml::Value>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default, rename = "match")]
    match_patterns: Option<Vec<String>>,
    #[serde(default)]
    exclude: Option<Vec<String>>,
}

impl<'de> Deserialize<'de> for ModelAlias {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawModelAlias::deserialize(deserializer)?;
        // A harness Mars retired pins nothing: published packages still name one.
        let normalized_harness = match raw.harness.as_deref() {
            Some(name) if crate::retired::retired_target(name).is_some() => None,
            Some(name) => Some(crate::harness::normalize_name(name).ok_or_else(|| {
                serde::de::Error::custom(format!(
                    "invalid harness '{name}'; valid harnesses: {}",
                    crate::harness::names()
                ))
            })?),
            None => None,
        };
        if raw.native.is_some() {
            return Err(serde::de::Error::custom(
                "[models.<alias>.native] is no longer supported",
            ));
        }
        let default_effort = raw
            .default_effort
            .filter(|value| !value.trim().is_empty())
            .map(|effort| {
                EffortRequest::parse(&effort).ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        "invalid default_effort '{effort}'; accepted values: {}",
                        EffortRequest::VALUES.join(", ")
                    ))
                })
            })
            .transpose()?;
        let autocompact: Option<u32> = match raw.autocompact {
            Some(toml::Value::Integer(value)) => match u32::try_from(value) {
                Ok(v) => Some(v),
                Err(_) => {
                    return Err(serde::de::Error::custom(format!(
                        "autocompact {value} is out of u32 range (0–4294967295)"
                    )));
                }
            },
            Some(other) => {
                return Err(serde::de::Error::custom(format!(
                    "autocompact must be an integer (token count), got {other:?}"
                )));
            }
            None => None,
        };
        let autocompact_pct: Option<u8> = match raw.autocompact_pct {
            Some(toml::Value::Integer(value)) if (1..=100).contains(&value) => Some(value as u8),
            Some(toml::Value::Integer(value)) => {
                return Err(serde::de::Error::custom(format!(
                    "autocompact_pct {value} is out of range 1-100"
                )));
            }
            Some(other) => {
                return Err(serde::de::Error::custom(format!(
                    "autocompact_pct must be an integer 1-100, got {other:?}"
                )));
            }
            None => None,
        };

        let has_match = raw.match_patterns.is_some();

        let spec = if let Some(model) = raw.model {
            if !has_match && raw.exclude.is_some() {
                return Err(serde::de::Error::custom(
                    "model alias with 'exclude' must also include 'match'",
                ));
            }
            if let Some(match_patterns) = raw.match_patterns {
                ModelSpec::PinnedWithMatch {
                    model,
                    provider: raw.provider,
                    match_patterns,
                    exclude_patterns: raw.exclude.unwrap_or_default(),
                }
            } else {
                ModelSpec::Pinned {
                    model,
                    provider: raw.provider,
                }
            }
        } else if let Some(match_patterns) = raw.match_patterns {
            ModelSpec::AutoResolve {
                provider: raw.provider,
                match_patterns,
                exclude_patterns: raw.exclude.unwrap_or_default(),
            }
        } else if raw.provider.is_some() || raw.exclude.is_some() || normalized_harness.is_some() {
            return Err(serde::de::Error::custom(
                "model alias must have either 'model' (pinned) or 'match' (auto-resolve)",
            ));
        } else {
            ModelSpec::Inherit
        };
        if let Some(note) = &raw.note
            && note.contains('\n')
        {
            return Err(serde::de::Error::custom("note must be one line"));
        }

        Ok(ModelAlias {
            harness: normalized_harness,
            description: raw.description,
            prompting: raw.prompting,
            note: raw.note,
            append_instructions: raw.append_instructions,
            default_effort,
            autocompact,
            autocompact_pct,
            spec,
        })
    }
}

impl ModelAlias {
    /// The id the alias resolves to over `rows`: a pinned `model` as written, else the best row
    /// an `auto` alias selects. `None` when an `auto` alias selects nothing.
    pub fn resolve(&self, rows: &[CachedModel]) -> Option<String> {
        self.pinned_model_id()
            .map(str::to_owned)
            .or_else(|| self.selected(rows).first().map(|row| row.id.clone()))
    }

    /// Every id the alias accepts, in `resolve`'s order: a pinned `model` first, then each row
    /// `match`, `exclude` and `provider` select, best first. A pinned alias with no `match`
    /// accepts its `model` alone.
    pub fn candidates(&self, rows: &[CachedModel]) -> Vec<String> {
        let mut ids: Vec<String> = self
            .pinned_model_id()
            .map(str::to_owned)
            .into_iter()
            .collect();
        for row in self.selected(rows) {
            if !ids.contains(&row.id) {
                ids.push(row.id.clone());
            }
        }
        ids
    }

    /// What [`Self::resolve`] finds, without the provider a pinned `model` is written with when
    /// that is the one [`provider_constraint_for_alias`] gives.
    fn resolve_model(&self, rows: &[CachedModel]) -> Option<String> {
        if let Some(model) = self.pinned_model_id()
            && let (id, Some(provider)) = split_provider_constrained_model_token(model)
            && provider_constraint_for_alias(self) == Some(provider)
        {
            return Some(id);
        }
        self.resolve(rows)
    }

    /// Whether the alias resolves to `model`: its own model and provider are about `model` as a
    /// rule that names them would be.
    pub(crate) fn resolves_to(&self, model: ModelName<'_>, rows: &[CachedModel]) -> bool {
        // Ranking the rows an alias selects is the slow part: skip it when none is `model`.
        let selects = || {
            (rows.iter()).any(|row| {
                bare_model_id(&row.id) == bare_model_id(model.id) && self.may_select(&row.id)
            })
        };
        (self.pinned_model_id().is_some() || selects())
            && self.resolve_model(rows).is_some_and(|id| {
                model.is(&qualified(
                    provider_constraint_for_alias(self).as_deref(),
                    &id,
                ))
            })
    }

    /// Whether `match` and `exclude` let the alias select a row with this id, whatever its
    /// provider: the cheap half of [`Self::selected`], which reads every row.
    fn may_select(&self, id: &str) -> bool {
        match &self.spec {
            ModelSpec::Inherit | ModelSpec::Pinned { .. } => false,
            ModelSpec::PinnedWithMatch {
                match_patterns,
                exclude_patterns,
                ..
            }
            | ModelSpec::AutoResolve {
                match_patterns,
                exclude_patterns,
                ..
            } => id_selected(match_patterns, exclude_patterns, id),
        }
    }

    /// The rows `match`, `exclude` and `provider` select; a pinned model's provider is inferred
    /// from its id when the alias names none.
    pub fn selected<'a>(&self, rows: &'a [CachedModel]) -> Vec<&'a CachedModel> {
        match &self.spec {
            ModelSpec::Inherit | ModelSpec::Pinned { .. } => Vec::new(),
            ModelSpec::PinnedWithMatch {
                model,
                provider,
                match_patterns,
                exclude_patterns,
            } => auto_resolve_all(
                provider
                    .as_deref()
                    .or_else(|| infer_provider_from_model_id(model)),
                match_patterns,
                exclude_patterns,
                rows,
            ),
            ModelSpec::AutoResolve {
                provider,
                match_patterns,
                exclude_patterns,
            } => auto_resolve_all(provider.as_deref(), match_patterns, exclude_patterns, rows),
        }
    }
}

/// What a model token names, its provider apart from its ID.
#[derive(Debug, Clone)]
pub struct NamedModel<'a> {
    pub id: String,
    /// The alias the token is, if it is one.
    pub alias: Option<&'a ModelAlias>,
    /// The provider the alias or the token holds the model to.
    pub provider_constraint: Option<String>,
    /// The provider to look for first: the constraint, else what the model says.
    pub provider: Option<String>,
    /// An alias `rows` resolves to no model: the token stands in as the model ID.
    pub unresolved: bool,
}

/// The model `token` names: an alias's, else the token's own ID. An alias that sets no `model`
/// or `match` at any layer is an error.
pub fn name_model<'a>(
    token: &str,
    aliases: &'a IndexMap<String, ModelAlias>,
    rows: &[CachedModel],
) -> Result<NamedModel<'a>, String> {
    let Some(alias) = aliases.get(token) else {
        return Ok(name_literal_model(token));
    };
    if matches!(alias.spec, ModelSpec::Inherit) {
        return Err(alias_has_no_model(token));
    }
    let resolved = alias.resolve_model(rows);
    let unresolved = resolved.is_none();
    let (raw, token_provider) = split_provider_constrained_model_token(token);
    let id = resolved.unwrap_or(raw);
    Ok(NamedModel {
        provider: resolve_provider_for_alias(alias, rows)
            .or_else(|| infer_provider_from_model_id(&id).map(str::to_string)),
        id,
        alias: Some(alias),
        provider_constraint: provider_constraint_for_alias(alias).or(token_provider),
        unresolved,
    })
}

/// The model whose ID `token` is, whatever aliases there are.
pub fn name_literal_model(token: &str) -> NamedModel<'static> {
    let (id, provider_constraint) = split_provider_constrained_model_token(token);
    NamedModel {
        provider: provider_constraint
            .clone()
            .or_else(|| infer_provider_from_model_id(&id).map(str::to_string)),
        id,
        alias: None,
        provider_constraint,
        unresolved: false,
    }
}

/// Every alias that resolves to `model`, by name, with the alias it was chosen by even when
/// `rows` can't resolve that one.
pub fn resolving_alias_names<'a>(
    aliases: &'a IndexMap<String, ModelAlias>,
    model: ModelName<'a>,
    rows: &[CachedModel],
) -> Vec<&'a str> {
    if model.id.is_empty() {
        return model.alias.into_iter().collect();
    }
    let mut names: Vec<&str> = aliases
        .iter()
        .filter(|(name, alias)| {
            model.alias == Some(name.as_str()) || alias.resolves_to(model, rows)
        })
        .map(|(name, _)| name.as_str())
        .collect();
    names.sort_unstable();
    names
}

/// A model token as `provider/model`: the model, and the provider when the token names one.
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

/// Why an alias that sets no `model` or `match`, with nothing below it, resolves nothing.
pub fn alias_has_no_model(name: &str) -> String {
    format!("alias `{name}` has no model: it sets none and no layer below defines `{name}`")
}

/// The provider an alias's model comes from: the resolved model's, else the one the alias names.
pub fn resolve_provider_for_alias(alias: &ModelAlias, rows: &[CachedModel]) -> Option<String> {
    let provider = resolve_model_and_provider(alias, rows)
        .map(|(_model_id, provider)| provider)
        .or_else(|| provider_from_alias_spec(alias));

    provider.filter(|value| crate::models::provider_is_resolved(value))
}

/// The model ID `alias` resolves to and its provider, `unknown` when nothing names one.
pub fn resolve_model_and_provider(
    alias: &ModelAlias,
    rows: &[CachedModel],
) -> Option<(String, String)> {
    let model_id = alias.resolve_model(rows)?;
    let spec_provider = provider_from_alias_spec(alias);
    // An auto alias with no `provider` takes the resolved row's.
    let provider = if alias.pinned_model_id().is_some() {
        spec_provider
    } else {
        spec_provider.or_else(|| {
            rows.iter()
                .find(|m| m.id == model_id)
                .map(|m| m.provider.clone())
        })
    };
    Some((model_id, provider.unwrap_or_else(|| "unknown".to_string())))
}

/// Authored provider restriction, never inferred from a preferred harness.
/// A provider-qualified pinned model supplies a restriction when the field is absent.
pub fn provider_constraint_for_alias(alias: &ModelAlias) -> Option<String> {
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

/// What `name` means below every config file: the installed packages' alias, or the built-in one
/// unless theirs sets a model or match. Unlike [`builtin_floor`], another alias in `packages`
/// doesn't hide the built-in.
pub fn package_alias<'a>(
    name: &str,
    packages: &'a IndexMap<String, ModelAlias>,
) -> Option<&'a ModelAlias> {
    static BUILTIN: LazyLock<IndexMap<String, ModelAlias>> = LazyLock::new(builtin_aliases);
    packages
        .get(name)
        .filter(|alias| alias.spec != ModelSpec::Inherit)
        .or_else(|| BUILTIN.get(name))
}

/// What sits below the layers: every built-in when no layer sets routing, else only the
/// built-ins a routing-less consumer entry names, so its note or effort lands on something.
pub fn builtin_floor(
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

/// The aliases a project has before it or its packages define any.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(toml_text: &str) -> ModelAlias {
        toml::from_str(toml_text).unwrap()
    }

    #[test]
    fn routing_fields_move_as_one_group() {
        let lower = alias("model = \"a\"\nharness = \"codex\"\ndescription = \"low\"");
        let higher = alias("match = [\"b*\"]");
        let merged = higher.over(&lower);
        assert_eq!(merged.spec, higher.spec);
        assert_eq!(merged.harness, None);
        assert_eq!(merged.description.as_deref(), Some("low"));
    }

    #[test]
    fn an_entry_without_routing_takes_it_from_below() {
        let lower = alias("model = \"a\"\nharness = \"codex\"");
        let merged = alias("note = \"n\"\ndefault_effort = \"high\"").over(&lower);
        assert_eq!(merged.spec, lower.spec);
        assert_eq!(merged.harness.as_deref(), Some("codex"));
        assert_eq!(merged.note.as_deref(), Some("n"));
        assert!(merged.default_effort.is_some());
    }

    #[test]
    fn an_empty_text_field_clears_the_one_below() {
        let lower = alias("model = \"a\"\ndescription = \"d\"\nnote = \"n\"\nprompting = \"p\"");
        let merged = alias("description = \"\"\nnote = \"\"\nprompting = \"\"").over(&lower);
        assert_eq!(merged.description(), None);
        assert_eq!(merged.note(), None);
        assert_eq!(merged.prompting(), None);
        assert_eq!(merged.spec, lower.spec);
    }
}
