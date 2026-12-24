//! `[settings] disabled-models` entries, the shared lab rule, and matching.
//!
//! Both the Mars CLI and Meridian Flow (through WASM) resolve a model's lab and evaluate
//! `disabled-models` entries through this module so they never disagree on whether a model
//! is disabled.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use serde::de::{self, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::models::{catalog_provider_canonical, glob_match, infer_provider_from_model_id};

/// One entry in `[settings] disabled-models`.
///
/// Each entry names one thing:
/// - `{ lab = "openai" }` — every model made by that lab, wherever it runs.
/// - `{ provider = "deepinfra" }` — every call sent to that provider.
/// - `{ model-glob = "grok-*" }` — every model whose bare name (without lab prefix) matches;
///   without `*` it names one model.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DisabledModel {
    Lab(String),
    Provider(String),
    ModelGlob(String),
}

impl DisabledModel {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Lab(_) => "lab",
            Self::Provider(_) => "provider",
            Self::ModelGlob(_) => "model-glob",
        }
    }

    pub fn value(&self) -> &str {
        match self {
            Self::Lab(v) | Self::Provider(v) | Self::ModelGlob(v) => v,
        }
    }

    /// Whether this entry disables `target`.
    pub fn matches(&self, target: &DisabledModelTarget<'_>) -> bool {
        match self {
            Self::Lab(lab) => target
                .lab
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some_and(|target_lab| {
                    catalog_provider_canonical(target_lab) == catalog_provider_canonical(lab)
                }),
            Self::Provider(provider) => target
                .provider
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some_and(|target_provider| {
                    catalog_provider_canonical(target_provider)
                        == catalog_provider_canonical(provider)
                }),
            Self::ModelGlob(pattern) => {
                let bare = bare_model_id(target.id.trim());
                !bare.is_empty() && glob_match(pattern, bare)
            }
        }
    }
}

impl fmt::Display for DisabledModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{{ {} = {:?} }}", self.key(), self.value())
    }
}

impl Serialize for DisabledModel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(self.key(), self.value())?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for DisabledModel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DisabledModelVisitor;

        impl<'de> Visitor<'de> for DisabledModelVisitor {
            type Value = DisabledModel;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a table with exactly one of: lab, provider, model-glob")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut found: Option<DisabledModel> = None;
                while let Some(key) = map.next_key::<String>()? {
                    if found.is_some() {
                        // Drain remaining value before erroring so deserializers stay balanced.
                        let _ = map.next_value::<de::IgnoredAny>()?;
                        return Err(de::Error::custom(
                            "disabled-models entry must set exactly one of: lab, provider, model-glob",
                        ));
                    }
                    match key.as_str() {
                        "lab" | "provider" | "model-glob" => {
                            let raw: String = map.next_value().map_err(|_| {
                                de::Error::custom(format!(
                                    "disabled-models `{key}` must be a non-empty string"
                                ))
                            })?;
                            let trimmed = raw.trim();
                            if trimmed.is_empty() {
                                return Err(de::Error::custom(format!(
                                    "disabled-models `{key}` must be a non-empty string"
                                )));
                            }
                            let entry = match key.as_str() {
                                "lab" => DisabledModel::Lab(trimmed.to_owned()),
                                "provider" => DisabledModel::Provider(trimmed.to_owned()),
                                _ => DisabledModel::ModelGlob(trimmed.to_owned()),
                            };
                            found = Some(entry);
                        }
                        other => {
                            let _ = map.next_value::<de::IgnoredAny>()?;
                            return Err(de::Error::custom(format!(
                                "unknown disabled-models key `{other}`; expected one of: lab, provider, model-glob"
                            )));
                        }
                    }
                }
                found.ok_or_else(|| {
                    de::Error::custom(
                        "disabled-models entry must set exactly one of: lab, provider, model-glob",
                    )
                })
            }
        }

        deserializer.deserialize_map(DisabledModelVisitor)
    }
}

/// The model being checked against `disabled-models` entries.
#[derive(Debug, Clone, Copy, Default)]
pub struct DisabledModelTarget<'a> {
    /// Model ID (bare or prefixed, e.g. `claude-opus-5-5` or `anthropic/claude-opus-5-5`).
    pub id: &'a str,
    /// Lab that made the model, when known (from [`LabIndex::lab_of`] or caller metadata).
    pub lab: Option<&'a str>,
    /// Provider the call connects to, when known.
    pub provider: Option<&'a str>,
}

/// Every entry in `entries` that matches `target`, in the order given.
pub fn matching_entries<'a>(
    target: &DisabledModelTarget<'_>,
    entries: &'a [DisabledModel],
) -> Vec<&'a DisabledModel> {
    entries
        .iter()
        .filter(|entry| entry.matches(target))
        .collect()
}

/// The model ID with any provider or lab prefix up to its last `/` removed.
pub fn bare_model_id(id: &str) -> &str {
    id.rsplit_once('/').map_or(id, |(_, bare)| bare)
}

/// The lab/namespace prefix immediately before the last `/`, if any.
///
/// For `qwen/qwen3-coder` this is `Some("qwen")`; for `openrouter/qwen/qwen3-coder` it is
/// `Some("qwen")`; for `claude-opus-5-5` it is `None`.
pub fn model_prefix(id: &str) -> Option<&str> {
    let (before_last, _) = id.rsplit_once('/')?;
    let segment = before_last
        .rsplit_once('/')
        .map_or(before_last, |(_, seg)| seg)
        .trim();
    (!segment.is_empty()).then_some(segment)
}

/// The lab prefix of a models.dev `canonical_model_id` (everything before the first `/`).
pub fn lab_from_canonical(canonical: &str) -> Option<&str> {
    let (lab, _) = canonical.split_once('/')?;
    let lab = lab.trim();
    (!lab.is_empty()).then_some(lab)
}

/// Index built over models.dev rows for resolving a model's lab by the shared rule:
/// 1. `canonical_model_id`'s lab (from the row itself, or from unanimous catalog rows with the
///    same bare model ID);
/// 2. else the lab that other catalog models with the same `/` prefix have;
/// 3. else the `/` prefix without a leading `~`;
/// 4. else (for bare IDs with no `/` prefix) [`infer_provider_from_model_id`].
#[derive(Debug, Clone, Default)]
pub struct LabIndex {
    /// Bare lowercased model ID -> `Some(lab)` when every row naming a lab agrees, `None` on
    /// conflict.
    by_bare_id: HashMap<String, Option<String>>,
    /// Lowercased model prefix -> lab inferred from catalog rows sharing that prefix.
    by_prefix: HashMap<String, String>,
}

impl LabIndex {
    /// Build a lab index from `(id, canonical_model_id)` pairs.
    pub fn from_rows<'a>(rows: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> Self {
        let mut by_bare_id: HashMap<String, Option<String>> = HashMap::new();
        let mut prefix_counts: HashMap<String, BTreeMap<String, usize>> = HashMap::new();

        for (id, canonical) in rows {
            let Some(canonical) = canonical else {
                continue;
            };
            let Some(lab) = lab_from_canonical(canonical) else {
                continue;
            };
            let lab = lab.to_ascii_lowercase();
            let id = id.trim();
            let bare = bare_model_id(id).to_ascii_lowercase();
            if !bare.is_empty() {
                match by_bare_id.entry(bare) {
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(Some(lab.clone()));
                    }
                    std::collections::hash_map::Entry::Occupied(mut slot) => {
                        if let Some(existing) = slot.get()
                            && existing != &lab
                        {
                            *slot.get_mut() = None;
                        }
                    }
                }
            }
            if let Some(prefix) = model_prefix(id) {
                let key = prefix.to_ascii_lowercase();
                *prefix_counts
                    .entry(key)
                    .or_default()
                    .entry(lab)
                    .or_insert(0) += 1;
            }
        }

        let by_prefix = prefix_counts
            .into_iter()
            .filter_map(|(prefix, counts)| {
                let mut best: Option<(String, usize, bool)> = None;
                for (lab, count) in counts {
                    match &mut best {
                        None => best = Some((lab, count, false)),
                        Some((best_lab, best_count, tied)) => {
                            if count > *best_count {
                                *best_lab = lab;
                                *best_count = count;
                                *tied = false;
                            } else if count == *best_count {
                                *tied = true;
                            }
                        }
                    }
                }
                match best {
                    Some((lab, _, false)) => Some((prefix, lab)),
                    _ => None,
                }
            })
            .collect();

        Self {
            by_bare_id,
            by_prefix,
        }
    }

    /// Resolve the lab for a model with `id` and optional `canonical_model_id`.
    pub fn lab_of(&self, id: &str, canonical_model_id: Option<&str>) -> Option<String> {
        if let Some(canonical) = canonical_model_id
            && let Some(lab) = lab_from_canonical(canonical)
        {
            return Some(lab.to_ascii_lowercase());
        }
        let trimmed = id.trim();
        let bare = bare_model_id(trimmed);
        if !bare.is_empty()
            && let Some(Some(lab)) = self.by_bare_id.get(&bare.to_ascii_lowercase())
        {
            return Some(lab.clone());
        }
        if let Some(prefix) = model_prefix(trimmed) {
            let lower = prefix.to_ascii_lowercase();
            if let Some(lab) = self.by_prefix.get(&lower) {
                return Some(lab.clone());
            }
            let stripped = lower.trim_start_matches('~').trim();
            if stripped != lower
                && let Some(lab) = self.by_prefix.get(stripped)
            {
                return Some(lab.clone());
            }
            return (!stripped.is_empty()).then(|| stripped.to_owned());
        }
        (!bare.is_empty())
            .then(|| infer_provider_from_model_id(bare).map(str::to_owned))
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lab_index_follows_canonical_then_prefix_then_stripped_prefix() {
        let rows = [
            ("qwen/qwen-2.5-72b", Some("alibaba/qwen-2.5-72b")),
            ("z-ai/glm-5.3", Some("zhipu/glm-5.3")),
            (
                "anthropic/claude-opus-5-5",
                Some("anthropic/claude-opus-5-5"),
            ),
        ];
        let index = LabIndex::from_rows(rows);

        assert_eq!(
            index.lab_of("qwen/qwen-2.5-72b", Some("alibaba/qwen-2.5-72b")),
            Some("alibaba".into())
        );
        // Unlisted qwen/ model inherits Alibaba from sibling qwen/ rows.
        assert_eq!(index.lab_of("qwen/qwen3-new", None), Some("alibaba".into()));
        // Unlisted z-ai/ model inherits Zhipu from sibling z-ai/ rows.
        assert_eq!(index.lab_of("z-ai/glm-5.4", None), Some("zhipu".into()));
        // Provider-qualified OpenRouter id still extracts the lab prefix.
        assert_eq!(
            index.lab_of("openrouter/qwen/qwen3-new", None),
            Some("alibaba".into())
        );
        // Prefix with no siblings strips leading `~`.
        assert_eq!(
            index.lab_of("~custom-lab/model-1", None),
            Some("custom-lab".into())
        );
        // Bare ID found in catalog resolves through canonical_model_id.
        assert_eq!(
            index.lab_of("claude-opus-5-5", None),
            Some("anthropic".into())
        );
        // Bare ID not in catalog falls back to prefix inference.
        assert_eq!(index.lab_of("gpt-6-luna", None), Some("openai".into()));
    }

    #[test]
    fn matching_checks_lab_provider_and_bare_model_glob() {
        let entries = vec![
            DisabledModel::Lab("alibaba".into()),
            DisabledModel::Provider("deepinfra".into()),
            DisabledModel::ModelGlob("grok-*".into()),
            DisabledModel::ModelGlob("qwen3-coder".into()),
        ];

        let target = DisabledModelTarget {
            id: "qwen/qwen3-coder",
            lab: Some("alibaba"),
            provider: Some("openrouter"),
        };
        let matched = matching_entries(&target, &entries);
        assert_eq!(
            matched,
            vec![
                &DisabledModel::Lab("alibaba".into()),
                &DisabledModel::ModelGlob("qwen3-coder".into()),
            ]
        );

        let grok = DisabledModelTarget {
            id: "x-ai/grok-3",
            lab: Some("xai"),
            provider: Some("openrouter"),
        };
        assert_eq!(
            matching_entries(&grok, &entries),
            vec![&DisabledModel::ModelGlob("grok-*".into())]
        );

        let deepinfra = DisabledModelTarget {
            id: "deepseek-chat",
            lab: Some("deepseek"),
            provider: Some("DeepInfra"),
        };
        assert_eq!(
            matching_entries(&deepinfra, &entries),
            vec![&DisabledModel::Provider("deepinfra".into())]
        );
    }

    #[test]
    fn deserialize_rejects_bad_entries() {
        let bad = [
            r#"{}"#,
            r#"{ lab = "openai", provider = "openai" }"#,
            r#"{ lab = "" }"#,
            r#"{ lab = "   " }"#,
            r#"{ lab = 42 }"#,
            r#"{ lba = "openai" }"#,
        ];
        for raw in bad {
            let doc = format!("entry = {raw}");
            #[derive(Deserialize)]
            struct Wrap {
                #[allow(dead_code)]
                entry: DisabledModel,
            }
            assert!(
                toml::from_str::<Wrap>(&doc).is_err(),
                "expected error for {raw}"
            );
        }
    }
}
