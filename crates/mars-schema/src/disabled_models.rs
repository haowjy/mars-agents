//! `[settings] disabled-models` entries, the shared lab rule, and matching.
//!
//! Both the Mars CLI and Meridian Flow (through WASM) resolve a model's lab and evaluate
//! `disabled-models` entries through this module so they never disagree on whether a model
//! is disabled.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use indexmap::IndexMap;
use serde::de::{self, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::alias::{ModelAlias, package_aliases};
use crate::models::{
    catalog_provider_canonical, glob_match, infer_provider_from_model_id, provider_family,
};

/// One entry in `[settings] disabled-models`.
///
/// Each entry names one thing:
/// - `{ lab = "openai" }` — every model made by that lab, wherever it runs.
/// - `{ provider = "deepinfra" }` — every call sent to that provider.
/// - `{ model = "neon" }` — the model of that name, and every model the alias of that name
///   [covers](ModelAlias::covers), read as [`Self::matches_in_file`] says.
/// - `{ model-glob = "grok-*" }` — every model whose bare name (without lab prefix) matches;
///   without `*` it names one model.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DisabledModel {
    Lab(String),
    Provider(String),
    Model(String),
    ModelGlob(String),
}

impl DisabledModel {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Lab(_) => "lab",
            Self::Provider(_) => "provider",
            Self::Model(_) => "model",
            Self::ModelGlob(_) => "model-glob",
        }
    }

    pub fn value(&self) -> &str {
        match self {
            Self::Lab(v) | Self::Provider(v) | Self::Model(v) | Self::ModelGlob(v) => v,
        }
    }

    /// Whether an entry written in a config file disables `target`: read once with the
    /// packages' aliases and once with the `[models]` of `file`, the entry's own. Merging the
    /// two would let a pin in `file` shrink the entry to one version, and another config file's
    /// `[models]` never changes what it covers.
    pub fn matches_in_file(
        &self,
        target: &DisabledModelTarget<'_>,
        dependency_aliases: &IndexMap<String, ModelAlias>,
        file: &IndexMap<String, ModelAlias>,
    ) -> bool {
        self.matches(target, package_aliases(dependency_aliases)) || self.matches(target, file)
    }

    /// Whether this entry disables `target`, by the one table `aliases` for what a `model`
    /// entry's name covers.
    pub fn matches(
        &self,
        target: &DisabledModelTarget<'_>,
        aliases: &IndexMap<String, ModelAlias>,
    ) -> bool {
        match self {
            Self::Lab(lab) => target.lab.is_some_and(|made_by| names(lab, made_by)),
            Self::Provider(provider) => target.provider.is_some_and(|host| names(provider, host)),
            // The name counts even when it is an alias: a harness takes `opus` as a model name.
            Self::Model(name) => {
                name_matches(name, target.id)
                    || aliases.get(name).is_some_and(|alias| {
                        alias.covers(target.id, target.maker.or(target.provider))
                    })
            }
            Self::ModelGlob(pattern) => name_matches(pattern, target.id),
        }
    }

    /// Whether this is a `lab` entry that names `lab`.
    pub fn names_lab(&self, lab: &str) -> bool {
        matches!(self, Self::Lab(entry) if names(entry, lab))
    }
}

/// Whether an entry's `value` names `key`: the same provider, or the one `key` is a route of
/// (`openai` names `openai-codex`, not the other way round).
fn names(value: &str, key: &str) -> bool {
    let value = catalog_provider_canonical(value);
    !value.is_empty() && (value == catalog_provider_canonical(key) || value == provider_family(key))
}

/// Whether `pattern` (a model's name, or a `*` glob of one) takes the model `id`: compared with
/// the name after the last `/`, with and without the host's `:variant`.
pub(crate) fn name_matches(pattern: &str, id: &str) -> bool {
    let bare = comparable(bare_model_id(id.trim()));
    let pattern = comparable(pattern);
    !bare.is_empty()
        && (glob_match(&pattern, &bare) || glob_match(&pattern, without_variant(&bare)))
}

/// Hosts spell one model several ways (`GLM-5`, `claude-opus-4.6` and `claude-opus-4-6`).
pub(crate) fn comparable(name: &str) -> String {
    name.to_lowercase().replace('.', "-")
}

/// A model's name without the variant a host adds after `:` (`grok-4:free` is `grok-4`).
pub(crate) fn without_variant(name: &str) -> &str {
    name.split_once(':').map_or(name, |(name, _)| name)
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
                formatter.write_str("a table with exactly one of: lab, provider, model, model-glob")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut found: Option<DisabledModel> = None;
                while let Some(key) = map.next_key::<String>()? {
                    if found.is_some() {
                        // Drain remaining value before erroring so deserializers stay balanced.
                        let _ = map.next_value::<de::IgnoredAny>()?;
                        return Err(de::Error::custom(
                            "disabled-models entry must set exactly one of: lab, provider, model, model-glob",
                        ));
                    }
                    match key.as_str() {
                        "lab" | "provider" | "model" | "model-glob" => {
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
                            if key == "model-glob" && trimmed.contains('/') {
                                return Err(de::Error::custom(format!(
                                    "disabled-models `model-glob` is compared with the name after the last `/`, so `{trimmed}` matches nothing; write `{}`",
                                    bare_model_id(trimmed)
                                )));
                            }
                            if key == "model" && trimmed.contains('*') {
                                return Err(de::Error::custom(format!(
                                    "disabled-models `model` names one model or alias, not a pattern; write `{{ model-glob = \"{}\" }}`",
                                    bare_model_id(trimmed)
                                )));
                            }
                            if key == "model" && trimmed.contains('/') {
                                return Err(de::Error::custom(format!(
                                    "disabled-models `model` is compared with the name after the last `/`, so `{trimmed}` matches nothing; write `{}`",
                                    bare_model_id(trimmed)
                                )));
                            }
                            let entry = match key.as_str() {
                                "lab" => DisabledModel::Lab(trimmed.to_owned()),
                                "provider" => DisabledModel::Provider(trimmed.to_owned()),
                                "model" => DisabledModel::Model(trimmed.to_owned()),
                                _ => DisabledModel::ModelGlob(trimmed.to_owned()),
                            };
                            found = Some(entry);
                        }
                        other => {
                            let _ = map.next_value::<de::IgnoredAny>()?;
                            return Err(de::Error::custom(format!(
                                "unknown disabled-models key `{other}`; expected one of: lab, provider, model, model-glob"
                            )));
                        }
                    }
                }
                found.ok_or_else(|| {
                    de::Error::custom(
                        "disabled-models entry must set exactly one of: lab, provider, model, model-glob",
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
    /// Provider the model's alias or token names, when known: `qwen` once `qwen/qwen3-coder`
    /// is split apart. A `model` entry's alias reads it before `provider`.
    pub maker: Option<&'a str>,
}

/// Every entry in `entries` that matches `target` by the one table `aliases`, in the order given.
pub fn matching_entries<'a>(
    target: &DisabledModelTarget<'_>,
    entries: &'a [DisabledModel],
    aliases: &IndexMap<String, ModelAlias>,
) -> Vec<&'a DisabledModel> {
    entries
        .iter()
        .filter(|entry| entry.matches(target, aliases))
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
/// 2. else the lab of the catalog models with the same first word (`grok` is xAI's);
/// 3. else [`infer_provider_from_model_id`];
/// 4. else the lab of the catalog models with the same `/` prefix ([`dominant_labs`]);
/// 5. else the `/` prefix without a leading `~`.
#[derive(Debug, Clone, Default)]
pub struct LabIndex {
    /// Bare model name, as [`comparable`] spells it -> `Some(lab)` when every row naming a lab agrees, `None` on
    /// conflict.
    by_bare_id: HashMap<String, Option<String>>,
    /// Lowercased model prefix -> lab inferred from catalog rows sharing that prefix.
    by_prefix: HashMap<String, String>,
    /// First word of the bare model name -> lab inferred from catalog rows sharing that word.
    by_first_word: HashMap<String, String>,
}

/// The lab of each key that four in five of its rows agree on. A key several labs share, such as
/// a host's (`deepinfra/`), says nothing about who made a model.
fn dominant_labs(counts: HashMap<String, BTreeMap<String, usize>>) -> HashMap<String, String> {
    counts
        .into_iter()
        .filter_map(|(key, labs)| {
            let rows: usize = labs.values().sum();
            let (lab, most) = labs.into_iter().max_by_key(|(_, count)| *count)?;
            (most * 5 >= rows * 4).then_some((key, lab))
        })
        .collect()
}

/// The letters a model's bare name starts with: `grok` for `grok-4.3`.
fn first_word(bare: &str) -> &str {
    let end = bare
        .find(|letter: char| !letter.is_ascii_alphabetic())
        .unwrap_or(bare.len());
    &bare[..end]
}

impl LabIndex {
    /// Build a lab index from `(id, canonical_model_id)` pairs.
    pub fn from_rows<'a>(rows: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> Self {
        let mut by_bare_id: HashMap<String, Option<String>> = HashMap::new();
        let mut prefix_counts: HashMap<String, BTreeMap<String, usize>> = HashMap::new();
        let mut word_counts: HashMap<String, BTreeMap<String, usize>> = HashMap::new();

        for (id, canonical) in rows {
            let Some(canonical) = canonical else {
                continue;
            };
            let Some(lab) = lab_from_canonical(canonical) else {
                continue;
            };
            let lab = lab.to_ascii_lowercase();
            let id = id.trim();
            let bare = comparable(bare_model_id(id));
            let word = first_word(&bare);
            if !word.is_empty() {
                *word_counts
                    .entry(word.to_owned())
                    .or_default()
                    .entry(lab.clone())
                    .or_insert(0) += 1;
            }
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
                let key = prefix.trim_start_matches('~').to_ascii_lowercase();
                *prefix_counts
                    .entry(key)
                    .or_default()
                    .entry(lab)
                    .or_insert(0) += 1;
            }
        }

        Self {
            by_bare_id,
            by_prefix: dominant_labs(prefix_counts),
            by_first_word: dominant_labs(word_counts),
        }
    }

    /// Every lab a row names, repeats included.
    pub fn labs(&self) -> impl Iterator<Item = &str> {
        self.by_bare_id
            .values()
            .flatten()
            .chain(self.by_prefix.values())
            .map(String::as_str)
    }

    /// The lab whose models carry `prefix` (`qwen` is `alibaba`).
    pub fn lab_of_prefix(&self, prefix: &str) -> Option<&str> {
        self.by_prefix
            .get(&prefix.trim().to_ascii_lowercase())
            .map(String::as_str)
    }

    /// The lab by every step but the last: `None` where [`Self::lab_of`] only repeats the ID's
    /// prefix, which no catalog row ties to a lab and can be a host's.
    pub fn known_lab(&self, id: &str) -> Option<&str> {
        let id = id.trim();
        let bare = bare_model_id(id);
        let name = comparable(bare);
        if let Some(Some(lab)) = [name.as_str(), without_variant(&name)]
            .iter()
            .find_map(|name| self.by_bare_id.get(*name))
        {
            return Some(lab);
        }
        // The model's own name before its prefix, which can be a host's (`azure/codestral-2501`).
        self.by_first_word
            .get(first_word(&name))
            .map(String::as_str)
            .or_else(|| infer_provider_from_model_id(bare))
            .or_else(|| self.lab_of_prefix(model_prefix(id)?.trim_start_matches('~')))
    }

    /// The lab that made `id`: when the name doesn't tell, the one of `maker`, the provider the
    /// model's alias or token names.
    pub fn lab_of_made_by(&self, id: &str, maker: Option<&str>) -> Option<String> {
        self.lab_of(id, None)
            .or_else(|| maker.and_then(|maker| self.lab_of(&format!("{maker}/{id}"), None)))
    }

    /// Resolve the lab for a model with `id` and optional `canonical_model_id`.
    pub fn lab_of(&self, id: &str, canonical_model_id: Option<&str>) -> Option<String> {
        if let Some(canonical) = canonical_model_id
            && let Some(lab) = lab_from_canonical(canonical)
        {
            return Some(lab.to_ascii_lowercase());
        }
        self.known_lab(id).map(str::to_owned).or_else(|| {
            let prefix = model_prefix(id.trim())?.trim_start_matches('~').trim();
            (!prefix.is_empty()).then(|| prefix.to_ascii_lowercase())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lab_index_follows_canonical_then_prefix_then_stripped_prefix() {
        let rows = [
            ("qwen/qwen-2.5-72b", Some("alibaba/qwen-2.5-72b")),
            ("z-ai/glm-5.3", Some("zhipuai/glm-5.3")),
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
        assert_eq!(index.lab_of("z-ai/glm-5.4", None), Some("zhipuai".into()));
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
        // So does an unlisted model whose first word one lab uses, on a host several labs share.
        assert_eq!(index.lab_of("glm-9", None), Some("zhipuai".into()));
        assert_eq!(
            index.lab_of("some-host/glm-9", None),
            Some("zhipuai".into())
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
            DisabledModel::Model("neon".into()),
        ];
        let aliases: IndexMap<String, ModelAlias> =
            toml::from_str("[neon]\nprovider = \"google\"\nmatch = [\"*gemini*neon*\"]").unwrap();

        let target = DisabledModelTarget {
            id: "qwen/qwen3-coder",
            lab: Some("alibaba"),
            provider: Some("openrouter"),
            maker: None,
        };
        let matched = matching_entries(&target, &entries, &aliases);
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
            maker: None,
        };
        assert_eq!(
            matching_entries(&grok, &entries, &aliases),
            vec![&DisabledModel::ModelGlob("grok-*".into())]
        );

        let deepinfra = DisabledModelTarget {
            id: "deepseek-chat",
            lab: Some("deepseek"),
            provider: Some("DeepInfra"),
            maker: None,
        };
        assert_eq!(
            matching_entries(&deepinfra, &entries, &aliases),
            vec![&DisabledModel::Provider("deepinfra".into())]
        );

        // An older version, on a host the alias does not name.
        let neon = DisabledModelTarget {
            id: "google/gemini-3-neon",
            provider: Some("openrouter"),
            ..Default::default()
        };
        assert_eq!(
            matching_entries(&neon, &entries, &aliases),
            vec![&DisabledModel::Model("neon".into())]
        );
    }

    #[test]
    fn an_entry_covers_every_spelling_and_route_of_what_it_names() {
        let glob = |pattern: &str, id: &str| {
            DisabledModel::ModelGlob(pattern.into()).matches(
                &DisabledModelTarget {
                    id,
                    ..Default::default()
                },
                &IndexMap::new(),
            )
        };
        assert!(glob("glm-*", "zai-org/GLM-5"));
        assert!(glob("claude-opus-4-6", "anthropic/claude-opus-4.6"));
        assert!(glob("grok-4", "x-ai/grok-4:free"));
        assert!(glob("grok-4:free", "x-ai/grok-4:free"));
        assert!(!glob("grok-4:free", "x-ai/grok-4"));
        assert!(!glob("grok-4", "grok-4-fast"));

        let host = |entry: &str, provider: &str| {
            DisabledModel::Provider(entry.into()).matches(
                &DisabledModelTarget {
                    id: "gpt-5",
                    provider: Some(provider),
                    ..Default::default()
                },
                &IndexMap::new(),
            )
        };
        assert!(host("OpenAI", "openai-codex"));
        assert!(!host("openai-codex", "openai"));

        let aliases: IndexMap<String, ModelAlias> = toml::from_str(
            r#"
            opus = { match = ["claude*opus*"], exclude = ["*:*", "*-mini"] }
            flash = { match = ["deepseek*flash*"], exclude = ["*/*"] }
            coder = { provider = "openrouter", match = ["qwen/*"], exclude = ["qwen/qwen3-max"] }
            glm = { model = "z-ai/GLM-5.3" }
            kimi = { model = "kimi-k3", match = ["kimi-k2*"], exclude = ["*-preview"] }
            note = { note = "no model below" }
            big = { provider = "openrouter", match = ["*claude*opus*"], exclude = ["claude-opus-5*"] }
            old = { match = ["*opus*"], exclude = ["claude-opus-4*"] }
            dotted = { match = ["*opus*"], exclude = ["*4-7*"] }
            max = { match = ["*qwen3*"], exclude = ["qwen/qwen3-max"] }
            next = { match = ["qwen/*coder*"], exclude = ["*next*"] }
            "#,
        )
        .unwrap();
        // `provider/name` here is a token split apart, as a launch checks it.
        let named = |value: &str, token: &str| {
            let (id, maker) = crate::alias::split_provider_constrained_model_token(token);
            DisabledModel::Model(value.into()).matches(
                &DisabledModelTarget {
                    id: &id,
                    maker: maker.as_deref(),
                    ..Default::default()
                },
                &aliases,
            )
        };
        for (value, id) in [
            ("claude-opus-4.6", "anthropic/claude-opus-4-6:free"),
            ("opus", "claude-opus-4-6"),
            ("opus", "openrouter/anthropic/claude-opus-4.6:free"),
            ("opus", "opus"),
            ("flash", "deepseek/deepseek-v4-flash:free"),
            ("coder", "qwen/qwen3-coder"),
            ("coder", "openrouter/qwen/qwen3-coder"),
            ("glm", "glm-5-3"),
            ("kimi", "kimi-k3"),
            ("kimi", "kimi-k2.5"),
            // What the alias resolves to is covered, whatever its `exclude` says of the name.
            ("big", "openrouter/anthropic/claude-opus-5.6"),
            ("dotted", "claude-opus-4.7"),
            // `-m qwen/qwen3-max` is `qwen3-max`, which the alias takes.
            ("max", "qwen/qwen3-max"),
            ("next", "qwen/qwen3-coder"),
            ("next", "openrouter/qwen/qwen3-coder"),
        ] {
            assert!(named(value, id), "{value} {id}");
        }
        for (value, id) in [
            ("claude-opus-4-6", "claude-opus-4-8"),
            ("opus", "claude-sonnet-5"),
            ("opus", "claude-opus-5-mini"),
            ("big", "anthropic/claude-opus-5-6"),
            ("old", "anthropic/claude-opus-4-6"),
            ("dotted", "claude-opus-4-7"),
            ("next", "qwen/qwen3-coder-next"),
            ("next", "qwen3-coder"),
            ("coder", "qwen/qwen3-max"),
            ("glm", "glm-5"),
            ("kimi", "kimi-k2-preview"),
            ("note", "gpt-5"),
            ("opus", ""),
        ] {
            assert!(!named(value, id), "{value} {id}");
        }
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
            r#"{ model-glob = "openai/gpt-*" }"#,
            r#"{ model = "openai/gpt-5" }"#,
            r#"{ model = "gpt-*" }"#,
            r#"{ model = "" }"#,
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
