//! Model-policy definition and validation shared by profiles and consumer config.

use crate::agent::{ApprovalMode, EffortRequest, SandboxMode};
use crate::append_instructions::{AppendInstructions, AppendInstructionsError};
use crate::network::NetworkPolicy;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum ModelPolicyMatchType {
    Model,
    Alias,
    ModelGlob,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModelPolicyOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(
        default,
        rename = "append-instructions",
        alias = "append_instructions",
        skip_serializing_if = "Option::is_none"
    )]
    pub append_instructions: Option<AppendInstructions>,
}

impl ModelPolicyOverride {
    pub fn is_empty(&self) -> bool {
        self.effort.is_none()
            && self.sandbox.is_none()
            && self.approval.is_none()
            && self.network.is_none()
            && self.append_instructions.is_none()
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        match key {
            "effort" => self.effort.as_deref(),
            "sandbox" => self.sandbox.as_deref(),
            "approval" => self.approval.as_deref(),
            "network" => self.network.as_deref(),
            _ => None,
        }
    }
}

/// Shared model-policy rule type used by profile frontmatter, agent overlays,
/// and settings-level model policies.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPolicyRule {
    pub match_type: ModelPolicyMatchType,
    pub match_value: String,
    pub no_fallback: bool,
    pub overrides: ModelPolicyOverride,
    /// A compact, authored guide explaining when this model is a good choice.
    pub when: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPolicyRuleParseError {
    RuleMustBeMapping {
        found: String,
    },
    MatchMissing,
    MatchMustBeMapping {
        found: String,
    },
    MatchMustContainExactlyOne {
        found: String,
    },
    MatchKeyMustBeString {
        found: String,
    },
    UnknownMatchKey {
        key: String,
    },
    MatchValueMustBeString {
        key: String,
        found: String,
    },
    MatchValueEmpty {
        key: String,
    },
    OverrideMustBeMapping {
        found: String,
    },
    UnknownOverrideKey {
        key: String,
    },
    /// A host set is layered by settings, profile, overlay and CLI, never by a model rule.
    NetworkHostsNotAllowed {
        key: String,
    },
    OverrideValueInvalid {
        key: String,
        found: String,
        allowed: &'static str,
    },
    NoFallbackMustBeBoolean {
        found: String,
    },
    WhenInvalid {
        found: String,
    },
    AppendInstructionsInvalid {
        found: String,
    },
    AppendInstructionsDuplicate,
    AppendInstructionsSpliceTwice,
    AppendInstructionsSpliceInProfile,
    /// An entry of a `models` list is neither a model name nor a mapping.
    EntryMustBeNameOrMapping {
        found: String,
    },
    EntryModelMissing,
    EntryModelInvalid {
        found: String,
    },
}

impl ModelPolicyRuleParseError {
    fn deserialize_message(&self) -> String {
        match self {
            Self::MatchMustContainExactlyOne { .. }
            | Self::MatchMissing
            | Self::MatchMustBeMapping { .. } => {
                "model policy `match` must contain exactly one of model, alias, model-glob"
                    .to_string()
            }
            Self::MatchKeyMustBeString { .. } => {
                "model policy `match` key must be a string".to_string()
            }
            Self::MatchValueMustBeString { .. } => {
                "model policy `match` value must be a string".to_string()
            }
            Self::MatchValueEmpty { .. } => {
                "model policy `match` value must be a non-empty string".to_string()
            }
            Self::UnknownMatchKey { key } => format!(
                "unknown model policy match key `{key}`; expected model, alias, or model-glob"
            ),
            Self::OverrideMustBeMapping { .. } => {
                "model policy `override` must be a mapping".to_string()
            }
            Self::UnknownOverrideKey { key } => format!(
                "unknown model policy override `{key}`; expected effort, sandbox, approval, network, or append-instructions"
            ),
            Self::NetworkHostsNotAllowed { key } => format!(
                "model policy override `{key}` is not supported; set it on settings, the profile, an agent overlay, or the CLI"
            ),
            Self::OverrideValueInvalid {
                key,
                found,
                allowed,
            } => format!(
                "model policy override `{key}` has invalid value `{found}`; allowed: {allowed}"
            ),
            Self::NoFallbackMustBeBoolean { .. } => {
                "model policy `no-fallback` must be a boolean".to_string()
            }
            Self::WhenInvalid { .. } => {
                "model policy `when` must be a non-empty one-line string".to_string()
            }
            Self::AppendInstructionsInvalid { .. } => {
                "model entry `append-instructions` must be a string or a list of strings"
                    .to_string()
            }
            Self::AppendInstructionsDuplicate => {
                "model entry cannot set both `append-instructions` and `append_instructions`"
                    .to_string()
            }
            Self::AppendInstructionsSpliceTwice => {
                "`...` may appear at most once in `append-instructions`".to_string()
            }
            Self::AppendInstructionsSpliceInProfile => {
                "`...` stands for the text from the layer below; a profile has none".to_string()
            }
            Self::RuleMustBeMapping { .. } => "model policy rule must be a mapping".to_string(),
            Self::EntryMustBeNameOrMapping { .. } => {
                "a `models` entry must be a model name or a mapping".to_string()
            }
            Self::EntryModelMissing | Self::EntryModelInvalid { .. } => {
                "a `models` entry needs `model`, a non-empty string".to_string()
            }
        }
    }
}

/// The keys of a rule that Mars reads. A key beside them is unknown. An `override` takes only
/// the fields below, every one of them an execution or restriction setting, so an unknown key
/// there is an error rather than a note.
const RULE_KEYS: &[&str] = &["match", "override", "no-fallback", "when"];
const OVERRIDE_KEYS: &[&str] = &[
    "effort",
    "sandbox",
    "approval",
    "network",
    "network-allow",
    "network-deny",
    "append-instructions",
    "append_instructions",
];

/// What reading one rule found, all in one pass: the rule when nothing in it is rejected, every
/// rejection when something is, and the unknown keys either way.
pub(crate) struct RuleReading {
    pub rule: Result<ModelPolicyRule, Vec<ModelPolicyRuleParseError>>,
    pub unknown: Vec<String>,
}

pub(crate) fn read_model_policy_rule(value: &serde_yaml::Value, allow_splice: bool) -> RuleReading {
    use ModelPolicyRuleParseError as Error;
    let Some(rule) = value.as_mapping() else {
        return RuleReading {
            rule: Err(vec![Error::RuleMustBeMapping {
                found: crate::ordered::plain(value),
            }]),
            unknown: Vec::new(),
        };
    };
    let mut errors = Vec::new();
    let unknown = unknown_keys(rule, RULE_KEYS);

    let matched = read_match(rule).map_err(|error| errors.push(error)).ok();

    let overrides = match rule.get(serde_yaml::Value::String("override".to_string())) {
        Some(value) if !value.is_null() => match value.as_mapping() {
            Some(mapping) => read_overrides(mapping, allow_splice, &mut errors),
            None => {
                errors.push(Error::OverrideMustBeMapping {
                    found: crate::ordered::plain(value),
                });
                ModelPolicyOverride::default()
            }
        },
        _ => ModelPolicyOverride::default(),
    };

    let no_fallback = read_no_fallback(rule, &mut errors).unwrap_or(false);
    let when = read_when(rule, &mut errors);

    let rule = match matched {
        Some((match_type, match_value)) if errors.is_empty() => Ok(ModelPolicyRule {
            match_type,
            match_value,
            no_fallback,
            overrides,
            when,
        }),
        _ => Err(errors),
    };
    RuleReading { rule, unknown }
}

fn read_no_fallback(
    mapping: &serde_yaml::Mapping,
    errors: &mut Vec<ModelPolicyRuleParseError>,
) -> Option<bool> {
    match mapping.get(serde_yaml::Value::String("no-fallback".to_string())) {
        None | Some(serde_yaml::Value::Null) => None,
        Some(serde_yaml::Value::Bool(value)) => Some(*value),
        Some(value) => {
            errors.push(ModelPolicyRuleParseError::NoFallbackMustBeBoolean {
                found: crate::ordered::plain(value),
            });
            None
        }
    }
}

fn read_when(
    mapping: &serde_yaml::Mapping,
    errors: &mut Vec<ModelPolicyRuleParseError>,
) -> Option<String> {
    match mapping.get(serde_yaml::Value::String("when".to_string())) {
        None | Some(serde_yaml::Value::Null) => None,
        Some(serde_yaml::Value::String(value))
            if !value.is_empty() && !value.contains(['\n', '\r']) =>
        {
            Some(value.clone())
        }
        Some(value) => {
            errors.push(ModelPolicyRuleParseError::WhenInvalid {
                found: crate::ordered::plain(value),
            });
            None
        }
    }
}

fn unknown_keys(mapping: &serde_yaml::Mapping, known: &[&str]) -> Vec<String> {
    mapping
        .keys()
        .filter(|key| !key.as_str().is_some_and(|key| known.contains(&key)))
        .map(|key| {
            key.as_str()
                .map_or_else(|| crate::ordered::plain(key), str::to_owned)
        })
        .collect()
}

fn read_match(
    rule: &serde_yaml::Mapping,
) -> Result<(ModelPolicyMatchType, String), ModelPolicyRuleParseError> {
    use ModelPolicyRuleParseError as Error;
    let match_mapping = match rule.get(serde_yaml::Value::String("match".to_string())) {
        Some(value) => value
            .as_mapping()
            .ok_or_else(|| Error::MatchMustBeMapping {
                found: crate::ordered::plain(value),
            })?,
        None => return Err(Error::MatchMissing),
    };
    let exactly_one = || Error::MatchMustContainExactlyOne {
        found: crate::ordered::plain(&serde_yaml::Value::Mapping(match_mapping.clone())),
    };
    let mut entries = match_mapping.iter();
    let Some((match_key, match_value)) = entries.next() else {
        return Err(exactly_one());
    };
    if entries.next().is_some() {
        return Err(exactly_one());
    }

    let key = match_key
        .as_str()
        .ok_or_else(|| Error::MatchKeyMustBeString {
            found: crate::ordered::plain(match_key),
        })?;
    let value = match_value
        .as_str()
        .ok_or_else(|| Error::MatchValueMustBeString {
            key: key.to_string(),
            found: crate::ordered::plain(match_value),
        })?;
    if value.is_empty() {
        return Err(Error::MatchValueEmpty {
            key: key.to_string(),
        });
    }
    let match_type = match key {
        "model" => ModelPolicyMatchType::Model,
        "alias" => ModelPolicyMatchType::Alias,
        "model-glob" => ModelPolicyMatchType::ModelGlob,
        _ => {
            return Err(Error::UnknownMatchKey {
                key: key.to_string(),
            });
        }
    };
    Ok((match_type, value.to_string()))
}

/// The override keys Mars reads; each rejected one adds its own error.
fn read_overrides(
    mapping: &serde_yaml::Mapping,
    allow_splice: bool,
    errors: &mut Vec<ModelPolicyRuleParseError>,
) -> ModelPolicyOverride {
    let mut overrides = ModelPolicyOverride {
        append_instructions: read_append_instructions(mapping, allow_splice, errors),
        ..Default::default()
    };
    for (key, value) in mapping {
        let Some(key) = key.as_str().filter(|key| OVERRIDE_KEYS.contains(key)) else {
            errors.push(ModelPolicyRuleParseError::UnknownOverrideKey {
                key: key
                    .as_str()
                    .map_or_else(|| crate::ordered::plain(key), str::to_owned),
            });
            continue;
        };
        if matches!(key, "append-instructions" | "append_instructions") {
            continue;
        }
        if matches!(key, "network-allow" | "network-deny") {
            errors.push(ModelPolicyRuleParseError::NetworkHostsNotAllowed {
                key: key.to_string(),
            });
            continue;
        }
        let invalid = |found: String| ModelPolicyRuleParseError::OverrideValueInvalid {
            key: key.to_string(),
            found,
            allowed: allowed_override_values(key),
        };
        // YAML `effort: null` is `auto`: the harness's own default, overriding lower layers.
        let raw = if key == "effort" && value.is_null() {
            Some("auto")
        } else {
            value.as_str()
        };
        let Some(raw) = raw else {
            errors.push(invalid(crate::ordered::plain(value)));
            continue;
        };
        let parsed = match key {
            "effort" => EffortRequest::parse(raw).map(|value| value.as_str().to_string()),
            "sandbox" => SandboxMode::parse(raw).map(|value| value.as_str().to_string()),
            "approval" => ApprovalMode::parse(raw).map(|value| value.as_str().to_string()),
            _ => NetworkPolicy::parse(raw).map(|value| value.as_str().to_string()),
        };
        let Some(parsed) = parsed else {
            errors.push(invalid(raw.to_string()));
            continue;
        };
        match key {
            "effort" => overrides.effort = Some(parsed),
            "sandbox" => overrides.sandbox = Some(parsed),
            "approval" => overrides.approval = Some(parsed),
            _ => overrides.network = Some(parsed),
        }
    }
    overrides
}

fn allowed_override_values(key: &str) -> &'static str {
    use std::sync::LazyLock;
    static EFFORT: LazyLock<String> = LazyLock::new(|| EffortRequest::VALUES.join(", "));
    static SANDBOX: LazyLock<String> = LazyLock::new(|| SandboxMode::VALUES.join(", "));
    static APPROVAL: LazyLock<String> = LazyLock::new(|| ApprovalMode::VALUES.join(", "));
    static NETWORK: LazyLock<String> = LazyLock::new(|| NetworkPolicy::VALUES.join(", "));
    match key {
        "effort" => &EFFORT,
        "sandbox" => &SANDBOX,
        "approval" => &APPROVAL,
        "network" => &NETWORK,
        _ => "effort, sandbox, approval, network",
    }
}

/// One entry of an agent's `models` list: a model the agent can run, with what to say about it
/// and the settings that apply when it runs. The first entry of a list is the agent's default.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelEntry {
    /// An alias or a model ID, as `-m` takes it.
    pub model: String,
    pub when: Option<String>,
    /// Shown with its `when`, and used only when a caller asks for it. Unset, it is what the
    /// same model has in the layer below, else false.
    pub no_fallback: Option<bool>,
    pub overrides: ModelPolicyOverride,
    /// Extra instructions appended when this agent runs on this model. A plain string or list
    /// without `"..."` replaces lower layers (`""` or `[]` clears); a list with `"..."` splices
    /// the lower layer's entry for the same model.
    pub append_instructions: Option<AppendInstructions>,
}

/// The line of a config layer's `models` that stands for the list the layer below produced.
pub const MODELS_SPLICE: &str = "...";

/// One item of a config layer's `models`: an entry, [`MODELS_SPLICE`], or a model the line
/// drops from the list below (`{ model = "x", drop = true }`).
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum ModelsItem {
    Rest,
    Entry(ModelEntry),
    /// Takes the model out of what [`MODELS_SPLICE`] brings in; a model the list below doesn't
    /// have is dropped from nothing. Where it stands in the line means nothing.
    Drop(String),
}

impl ModelsItem {
    /// The entry; `None` for [`MODELS_SPLICE`] and a drop.
    pub fn entry(&self) -> Option<&ModelEntry> {
        match self {
            Self::Entry(entry) => Some(entry),
            Self::Rest | Self::Drop(_) => None,
        }
    }

    /// The model the item names, kept or dropped.
    pub fn model(&self) -> Option<&str> {
        match self {
            Self::Rest => None,
            Self::Entry(entry) => Some(&entry.model),
            Self::Drop(model) => Some(model),
        }
    }
}

/// Something a `models` list may not hold, in a profile or in a config file's line.
#[derive(Debug, Clone, PartialEq)]
pub struct ListProblem {
    pub code: &'static str,
    /// The item at fault; `None` for the list as a whole.
    pub index: Option<usize>,
    pub message: String,
}

/// What every reader of a `models` list refuses: a list that keeps nothing, a model named twice
/// (kept or dropped), [`MODELS_SPLICE`] more than once, and `no-fallback` on the first entry,
/// which is the default.
pub fn list_problems<'a>(items: impl IntoIterator<Item = &'a ModelsItem>) -> Vec<ListProblem> {
    let mut problems = Vec::new();
    let mut problem = |code, index, message| {
        problems.push(ListProblem {
            code,
            index,
            message,
        })
    };
    let mut seen: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
    let (mut splices, mut entries, mut drops) = (0, 0, 0);
    for (index, item) in items.into_iter().enumerate() {
        let entry = match item {
            ModelsItem::Rest => {
                splices += 1;
                if splices == 2 {
                    let message = format!("`{MODELS_SPLICE}` may appear once in `models`");
                    problem("models.splice-twice", Some(index), message);
                }
                continue;
            }
            ModelsItem::Drop(_) => {
                drops += 1;
                None
            }
            ModelsItem::Entry(entry) => {
                entries += 1;
                Some(entry)
            }
        };
        let model = item.model().unwrap_or_default();
        let dropped = entry.is_none();
        if let Some(earlier) = seen.insert(model, dropped) {
            let message = match (earlier, dropped) {
                (false, false) => format!("`models` lists `{model}` twice"),
                (true, true) => format!("`models` drops `{model}` twice"),
                _ => format!("`models` both lists and drops `{model}`"),
            };
            problem("models.duplicate", Some(index), message);
        }
        // A line's default is its first entry; a drop before it holds no place.
        let first = splices == 0 && entries == 1;
        if let Some(entry) = entry
            && first
            && entry.no_fallback == Some(true)
        {
            let message = format!(
                "`{}` is the first entry of `models`, so the default, and `no-fallback` marks a model used only when asked for",
                entry.model
            );
            problem("models.default-no-fallback", Some(index), message);
        }
    }
    if entries == 0 && splices == 0 {
        let message = if drops == 0 {
            "`models` is empty: remove the line, or name a model".to_string()
        } else {
            format!(
                "`models` only drops models and has no `{MODELS_SPLICE}`, so it drops from nothing and leaves the list empty: add `{MODELS_SPLICE}`, or name a model"
            )
        };
        problem("models.empty", None, message);
    }
    problems
}

const ENTRY_KEYS: &[&str] = &[
    "model",
    "when",
    "no-fallback",
    "effort",
    "sandbox",
    "approval",
    "network",
    "append-instructions",
    "append_instructions",
];

pub(crate) struct EntryReading {
    pub entry: Result<ModelEntry, Vec<ModelPolicyRuleParseError>>,
    pub unknown: Vec<String>,
}

/// Reads an entry written as a name or as a mapping with flat settings.
pub(crate) fn read_model_entry(value: &serde_yaml::Value, allow_splice: bool) -> EntryReading {
    use ModelPolicyRuleParseError as Error;
    let fail = |error| EntryReading {
        entry: Err(vec![error]),
        unknown: Vec::new(),
    };
    let named = |name: &str| {
        let name = name.trim();
        (!name.is_empty()).then(|| ModelEntry {
            model: name.to_string(),
            ..ModelEntry::default()
        })
    };
    let mapping = match value {
        serde_yaml::Value::String(name) => {
            return match named(name) {
                Some(entry) => EntryReading {
                    entry: Ok(entry),
                    unknown: Vec::new(),
                },
                None => fail(Error::EntryModelInvalid {
                    found: crate::ordered::plain(value),
                }),
            };
        }
        serde_yaml::Value::Mapping(mapping) => mapping,
        other => {
            return fail(Error::EntryMustBeNameOrMapping {
                found: crate::ordered::plain(other),
            });
        }
    };
    let mut errors = Vec::new();
    let unknown = unknown_keys(mapping, ENTRY_KEYS);
    let model = match mapping.get(serde_yaml::Value::String("model".to_string())) {
        None => {
            errors.push(Error::EntryModelMissing);
            None
        }
        Some(serde_yaml::Value::String(name)) if !name.trim().is_empty() => {
            Some(name.trim().to_string())
        }
        Some(other) => {
            errors.push(Error::EntryModelInvalid {
                found: crate::ordered::plain(other),
            });
            None
        }
    };
    let settings: serde_yaml::Mapping = mapping
        .iter()
        .filter(|(key, _)| {
            key.as_str()
                .is_some_and(|key| matches!(key, "effort" | "sandbox" | "approval" | "network"))
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let overrides = read_overrides(&settings, allow_splice, &mut errors);
    let no_fallback = read_no_fallback(mapping, &mut errors);
    let when = read_when(mapping, &mut errors);
    let append_instructions = read_append_instructions(mapping, allow_splice, &mut errors);
    let entry = match model {
        Some(model) if errors.is_empty() => Ok(ModelEntry {
            model,
            when,
            no_fallback,
            overrides,
            append_instructions,
        }),
        _ => Err(errors),
    };
    EntryReading { entry, unknown }
}

fn read_append_instructions(
    mapping: &serde_yaml::Mapping,
    allow_splice: bool,
    errors: &mut Vec<ModelPolicyRuleParseError>,
) -> Option<AppendInstructions> {
    let kebab = mapping.get(serde_yaml::Value::String("append-instructions".to_string()));
    let snake = mapping.get(serde_yaml::Value::String("append_instructions".to_string()));
    if kebab.is_some() && snake.is_some() {
        errors.push(ModelPolicyRuleParseError::AppendInstructionsDuplicate);
        return None;
    }
    let raw = kebab.or(snake)?;
    match AppendInstructions::from_yaml(raw, allow_splice) {
        Ok(value) => value,
        Err(AppendInstructionsError::InvalidType { found }) => {
            errors.push(ModelPolicyRuleParseError::AppendInstructionsInvalid { found });
            None
        }
        Err(AppendInstructionsError::SpliceTwice) => {
            errors.push(ModelPolicyRuleParseError::AppendInstructionsSpliceTwice);
            None
        }
        Err(AppendInstructionsError::SpliceInProfile) => {
            errors.push(ModelPolicyRuleParseError::AppendInstructionsSpliceInProfile);
            None
        }
    }
}

/// The key that turns a config file's `models` entry into a drop. A profile has no list below
/// to drop from, so its reader refuses the key.
pub const DROP_KEY: &str = "drop";

/// A drop entry: `model` and `drop = true`, nothing else. Settings or a `when` on a model the
/// line takes out would apply to nothing, and `drop = false` would be an entry spelled as a drop.
fn read_drop(
    entry: &serde_yaml::Mapping,
    drop: &serde_yaml::Value,
    others: &[String],
) -> Result<ModelsItem, String> {
    if drop.as_bool() != Some(true) {
        return Err(format!(
            "`drop` takes only `true`, found `{}`: remove it to keep the model",
            crate::ordered::plain(drop)
        ));
    }
    let model = match entry.get(serde_yaml::Value::String("model".to_string())) {
        Some(serde_yaml::Value::String(name)) if !name.trim().is_empty() => name.trim(),
        _ => return Err("a `drop` entry needs `model`, a non-empty string".to_string()),
    };
    if !others.is_empty() {
        return Err(format!(
            "the `drop` entry for `{model}` takes only `model`, found `{}`: there is nothing to set on a model the line drops",
            others.join("`, `")
        ));
    }
    Ok(ModelsItem::Drop(model.to_string()))
}

fn entry_error(errors: &[ModelPolicyRuleParseError]) -> String {
    errors
        .iter()
        .map(ModelPolicyRuleParseError::deserialize_message)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Collects the keys an entry reads and hands every other value to serde as ignored, so a
/// reader that reports ignored keys sees an unknown field of an entry.
struct EntryVisitor;

impl<'de> serde::de::Visitor<'de> for EntryVisitor {
    type Value = ModelsItem;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a model name, `...`, or a mapping with `model`")
    }

    fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Self::Value, E> {
        if name == MODELS_SPLICE {
            return Ok(ModelsItem::Rest);
        }
        read_model_entry(&serde_yaml::Value::String(name.to_string()), true)
            .entry
            .map(ModelsItem::Entry)
            .map_err(|errors| E::custom(entry_error(&errors)))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut entry = serde_yaml::Mapping::new();
        let mut drop = None;
        let mut others = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            if key == DROP_KEY {
                drop = Some(map.next_value::<serde_yaml::Value>()?);
                continue;
            }
            if key != "model" {
                others.push(key.clone());
            }
            if ENTRY_KEYS.contains(&key.as_str()) {
                entry.insert(key.into(), map.next_value::<serde_yaml::Value>()?);
            } else {
                map.next_value::<serde::de::IgnoredAny>()?;
            }
        }
        if let Some(drop) = drop {
            return read_drop(&entry, &drop, &others).map_err(serde::de::Error::custom);
        }
        read_model_entry(&serde_yaml::Value::Mapping(entry), true)
            .entry
            .map(ModelsItem::Entry)
            .map_err(|errors| serde::de::Error::custom(entry_error(&errors)))
    }
}

impl<'de> Deserialize<'de> for ModelsItem {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(EntryVisitor)
    }
}

impl Serialize for ModelEntry {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.when.is_none()
            && self.no_fallback.is_none()
            && self.overrides.is_empty()
            && self.append_instructions.is_none()
        {
            return serializer.serialize_str(&self.model);
        }
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("model", &self.model)?;
        if let Some(when) = &self.when {
            map.serialize_entry("when", when)?;
        }
        if let Some(no_fallback) = self.no_fallback {
            map.serialize_entry("no-fallback", &no_fallback)?;
        }
        for key in ["effort", "sandbox", "approval", "network"] {
            if let Some(value) = self.overrides.get(key) {
                map.serialize_entry(key, value)?;
            }
        }
        if let Some(append_instructions) = &self.append_instructions {
            map.serialize_entry("append-instructions", append_instructions)?;
        }
        map.end()
    }
}

impl Serialize for ModelsItem {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Rest => serializer.serialize_str(MODELS_SPLICE),
            Self::Entry(entry) => entry.serialize(serializer),
            Self::Drop(model) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("model", model)?;
                map.serialize_entry(DROP_KEY, &true)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for ModelPolicyRule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        /// Takes the keys a rule reads and hands every other value to serde as ignored, so a
        /// reader that reports ignored keys sees an unknown field of a rule or of its `override`.
        struct RuleVisitor;

        impl<'de> serde::de::Visitor<'de> for RuleVisitor {
            type Value = ModelPolicyRule;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a model policy rule mapping")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut rule = serde_yaml::Mapping::new();
                while let Some(key) = map.next_key::<String>()? {
                    if RULE_KEYS.contains(&key.as_str()) {
                        rule.insert(key.into(), map.next_value::<serde_yaml::Value>()?);
                    } else {
                        map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                read_model_policy_rule(&serde_yaml::Value::Mapping(rule), true)
                    .rule
                    .map_err(|errors| {
                        serde::de::Error::custom(
                            errors
                                .iter()
                                .map(ModelPolicyRuleParseError::deserialize_message)
                                .collect::<Vec<_>>()
                                .join("; "),
                        )
                    })
            }
        }

        deserializer.deserialize_map(RuleVisitor)
    }
}

impl Serialize for ModelPolicyRule {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut map = serializer.serialize_map(None)?;
        let match_key = match self.match_type {
            ModelPolicyMatchType::Model => "model",
            ModelPolicyMatchType::Alias => "alias",
            ModelPolicyMatchType::ModelGlob => "model-glob",
        };

        let mut match_clause = serde_yaml::Mapping::new();
        match_clause.insert(
            serde_yaml::Value::String(match_key.to_string()),
            serde_yaml::Value::String(self.match_value.clone()),
        );
        map.serialize_entry("match", &match_clause)?;
        if !self.overrides.is_empty() {
            map.serialize_entry("override", &self.overrides)?;
        }
        if self.no_fallback {
            map.serialize_entry("no-fallback", &self.no_fallback)?;
        }
        if let Some(when) = &self.when {
            map.serialize_entry("when", when)?;
        }
        map.end()
    }
}
