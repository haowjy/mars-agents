//! Agent definition reader.

use crate::HarnessId;
use serde_yaml::Value;

use crate::diagnostic::{push_invalid, unrecognized_field};
use crate::frontmatter::{Frontmatter, SkillsSpec};
use crate::harness_overrides::{HarnessOverrides, parse_harness_overrides};
use crate::invocability::parse_invocability_axis;
use crate::item::DefinitionKind;
use crate::model_policy::{ModelEntry, ModelPolicyMatchType, ModelPolicyRule, ModelsItem};
use crate::network::{NetworkHost, NetworkPolicy};
use crate::permission_set::PermissionSet;
use crate::tool_policy::{self, EffectiveToolPolicy};

/// The Agent keys Mars lowers into a harness's native file itself, by the field that owns them.
/// A `harness-overrides` entry never replaces one (native lowering keeps Mars's value and reports
/// the override as dropped), so the translation's set-aside never moves one there either.
#[derive(Debug, Clone, Copy)]
pub enum LoweredField {
    Identity,
    Model,
    Skills,
    Tools,
    Effort,
    Mode,
    /// `agy`'s `tools`: an allowlist, every known tool when the policy does not restrict, and no
    /// deny list.
    AllowlistOrAll,
}

impl LoweredField {
    pub const ALL: [Self; 7] = [
        Self::Identity,
        Self::Model,
        Self::Skills,
        Self::Tools,
        Self::Effort,
        Self::Mode,
        Self::AllowlistOrAll,
    ];

    /// Frontmatter keys this field lowers, whether or not the profile has a value for them.
    pub const fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Identity => &["name", "description"],
            Self::Model => &["model"],
            Self::Skills => &["skills"],
            Self::Tools => &["tools", "disallowed-tools"],
            Self::Effort => &["effort"],
            Self::Mode => &["mode"],
            Self::AllowlistOrAll => &["tools"],
        }
    }

    /// Whether Mars lowers `key` itself on some harness.
    pub fn reserves(key: &str) -> bool {
        Self::ALL.iter().any(|field| field.keys().contains(&key))
    }
}

/// Agent execution mode — how the agent is launched.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentMode {
    Primary,
    Subagent,
}

impl AgentMode {
    pub fn as_str(&self) -> &str {
        match self {
            AgentMode::Primary => "primary",
            AgentMode::Subagent => "subagent",
        }
    }
}

impl std::fmt::Display for AgentMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Approval policy field.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalMode {
    Default,
    Auto,
    Confirm,
    Never,
}

impl ApprovalMode {
    /// The values `parse` accepts, as the invalid-value errors list them.
    pub const ALLOWED: &'static str = "default, auto, confirm, never";

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "default" => Some(Self::Default),
            "auto" => Some(Self::Auto),
            "confirm" => Some(Self::Confirm),
            "never" => Some(Self::Never),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Default => "default",
            Self::Auto => "auto",
            Self::Confirm => "confirm",
            Self::Never => "never",
        }
    }
}

/// Sandbox mode field.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxMode {
    Default,
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

impl SandboxMode {
    /// The values `parse` accepts, as the invalid-value errors list them.
    pub const ALLOWED: &'static str = "default, read-only, workspace-write, danger-full-access";

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "default" => Some(Self::Default),
            "read-only" => Some(Self::ReadOnly),
            "workspace-write" => Some(Self::WorkspaceWrite),
            "danger-full-access" => Some(Self::DangerFullAccess),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Default => "default",
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }
}

/// A reasoning level, in ladder order: `none < minimal < low < medium < high < xhigh < max`.
/// These are every effort value models.dev lists for any model.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum EffortLevel {
    None,
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

impl EffortLevel {
    /// The ladder, lowest first.
    pub const LADDER: [EffortLevel; 7] = [
        Self::None,
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
        Self::Max,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.to_ascii_lowercase();
        Self::LADDER.into_iter().find(|level| level.as_str() == s)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// What a layer asks for: a level, or the harness's own default (`auto`, or YAML `null`).
/// A separate type so `auto` never meets ladder order. A layer field is `Option<EffortRequest>`:
/// `None` is a key left out, which falls through to the next layer, and `Some(Default)` overrides
/// the lower layers and sends no effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffortRequest {
    Default,
    Level(EffortLevel),
}

impl EffortRequest {
    /// The values `parse` accepts, as the invalid-value errors list them.
    pub const ALLOWED: &'static str = "auto, none, minimal, low, medium, high, xhigh, max";

    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("auto") {
            return Some(Self::Default);
        }
        EffortLevel::parse(s).map(Self::Level)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "auto",
            Self::Level(level) => level.as_str(),
        }
    }
}

impl serde::Serialize for EffortRequest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Reads the same spellings `parse` does, so a config field typed `EffortRequest` holds the
/// canonical request and no later reader re-parses a string.
impl<'de> serde::Deserialize<'de> for EffortRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "`effort` has invalid value `{text}`; allowed: {}",
                Self::ALLOWED
            ))
        })
    }
}

/// Categories in `cross-family`: a respect in which a spawned agent's model should differ from its
/// spawner's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrossFamilyCategory {
    Lab,
}

impl CrossFamilyCategory {
    pub const KNOWN: &'static [&'static str] = &["lab"];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "lab" => Some(Self::Lab),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lab => "lab",
        }
    }
}

/// Whether `categories` asks the spawned model to differ from the spawner's lab.
pub fn crosses_lab(categories: &[String]) -> bool {
    categories
        .iter()
        .any(|category| CrossFamilyCategory::parse(category) == Some(CrossFamilyCategory::Lab))
}

/// One `Warning` for each distinct unknown category in a `cross-family` list. Unknown categories
/// stay in the list and are ignored, so a profile or config written for a newer Mars still loads.
pub fn cross_family_unknown_diagnostics(
    values: &[String],
    base_path: &[crate::diagnostic::PathSegment],
    table_label: Option<&str>,
) -> Vec<crate::diagnostic::SchemaDiagnostic> {
    use crate::diagnostic::{PathSegment, SchemaDiagnostic, Severity};
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if CrossFamilyCategory::parse(value).is_some() || !seen.insert(value.as_str()) {
            continue;
        }
        let mut path = base_path.to_vec();
        path.push(PathSegment::Index(index));
        let prefix = match table_label {
            Some(table) => format!("`{table}.cross-family`"),
            None => "`cross-family`".to_string(),
        };
        out.push(SchemaDiagnostic::new(
            "cross-family.unknown",
            Severity::Warning,
            path,
            format!(
                "{prefix} has unknown category `{value}` (known: {}); ignoring it",
                CrossFamilyCategory::KNOWN.join(", ")
            ),
        ));
    }
    out
}

/// Strongly-typed representation of an agent profile's frontmatter.
///
/// Parsed from YAML frontmatter by [`read`].
/// Used for:
/// - Compile-time validation (mode values, passthrough shape)
/// - Dual-surface routing (harness → output target)
/// - Per-target lowering (field lowering per agent-compilation-mapping.md)
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct AgentProfile {
    // --- Identity fields ---
    pub name: Option<String>,
    pub description: Option<String>,

    // --- Routing fields ---
    pub harness: Option<HarnessId>,

    // --- Model fields ---
    pub model: Option<String>,
    /// The agent's ordered `models` list; the first entry is the default. `None` when the
    /// profile uses the older `model` and `model-policies` spelling.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ModelEntry>>,
    /// Respects in which a spawned agent's model should differ from its spawner's (e.g. `["lab"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_family: Vec<String>,

    // --- Runtime policy fields ---
    pub mode: Option<AgentMode>,
    pub model_invocable: bool,
    /// Whether the user can invoke this agent directly (slash command, picker, etc.).
    pub user_invocable: bool,
    /// `true` when source frontmatter explicitly set `model-invocable`.
    #[serde(skip)]
    pub had_model_invocable_field: bool,
    /// `true` when source frontmatter explicitly set `user-invocable`.
    #[serde(skip)]
    pub had_user_invocable_field: bool,
    pub approval: Option<ApprovalMode>,
    pub sandbox: Option<SandboxMode>,
    pub network: Option<NetworkPolicy>,
    pub network_allow: PermissionSet<NetworkHost>,
    pub network_deny: PermissionSet<NetworkHost>,
    pub effort: Option<EffortRequest>,

    // --- Tool fields ---
    pub skills: SkillsSpec,
    pub subagents: Vec<String>,
    /// `tools:` and `disallowed-tools:` as one rule list. An allowlist has an explicit
    /// `'*': deny`; deprecated list form only grants its entries.
    pub tools: EffectiveToolPolicy,

    // --- Override tables ---
    pub harness_overrides: HarnessOverrides,
    pub model_policies: Vec<ModelPolicyRule>,
}

impl AgentProfile {
    /// The harness's passthrough block as a JSON map (keys then sort), if it has entries.
    pub fn effective_native_config(
        &self,
        harness: &HarnessId,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        self.harness_overrides
            .get(harness)
            .filter(|map| !map.is_empty())
            .map(|map| {
                map.iter()
                    .map(|(key, value)| (key.clone(), value.to_json()))
                    .collect()
            })
    }
}

fn push_agent_invalid(
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
    path: Vec<crate::diagnostic::PathSegment>,
    value: impl Into<String>,
    allowed: &'static str,
) {
    push_invalid("agent", diags, path, value, allowed);
}

fn push_unknown_harness(diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>, value: &str) {
    use crate::diagnostic::{SchemaDiagnostic, Severity, key_path};
    diags.push(SchemaDiagnostic::new(
        "harness.unknown",
        Severity::Error,
        key_path("harness"),
        format!(
            "unknown harness `{value}`; known: {}",
            crate::harness::names()
        ),
    ));
}

/// `field` is the list the rule or entry sits in: `model-policies` or `models`. An entry writes
/// its settings flat, a rule under `override`.
fn push_model_policy_parse_error(
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
    field: &str,
    position: usize,
    error: crate::model_policy::ModelPolicyRuleParseError,
) {
    use crate::diagnostic::{PathSegment, key_path};
    let mut rule_path = key_path(field);
    rule_path.push(PathSegment::Index(position));
    let child = |key: &str| {
        let mut path = rule_path.clone();
        path.push(PathSegment::Key(key.to_owned()));
        path
    };
    let grandchild = |first: &str, second: &str| {
        if field == "models" {
            return child(second);
        }
        let mut path = child(first);
        path.push(PathSegment::Key(second.to_owned()));
        path
    };
    match error {
        crate::model_policy::ModelPolicyRuleParseError::RuleMustBeMapping { found } => {
            push_agent_invalid(diags, rule_path, found, "mapping with match and override");
        }
        crate::model_policy::ModelPolicyRuleParseError::MatchMissing => {
            push_agent_invalid(
                diags,
                child("match"),
                "<missing>",
                "mapping with exactly one of model, alias, model-glob",
            );
        }
        crate::model_policy::ModelPolicyRuleParseError::MatchMustBeMapping { found } => {
            push_agent_invalid(
                diags,
                child("match"),
                found,
                "mapping with exactly one of model, alias, model-glob",
            );
        }
        crate::model_policy::ModelPolicyRuleParseError::MatchMustContainExactlyOne { found } => {
            push_agent_invalid(
                diags,
                child("match"),
                found,
                "exactly one of model, alias, model-glob",
            );
        }
        crate::model_policy::ModelPolicyRuleParseError::MatchKeyMustBeString { found } => {
            push_agent_invalid(diags, child("match"), found, "model, alias, model-glob");
        }
        crate::model_policy::ModelPolicyRuleParseError::UnknownMatchKey { key } => {
            push_agent_invalid(diags, child("match"), key, "model, alias, model-glob");
        }
        crate::model_policy::ModelPolicyRuleParseError::MatchValueMustBeString { key, found } => {
            push_agent_invalid(diags, grandchild("match", &key), found, "non-empty string");
        }
        crate::model_policy::ModelPolicyRuleParseError::MatchValueEmpty { key } => {
            push_agent_invalid(
                diags,
                grandchild("match", &key),
                "<empty>",
                "non-empty string",
            );
        }
        crate::model_policy::ModelPolicyRuleParseError::OverrideMustBeMapping { found } => {
            push_agent_invalid(diags, child("override"), found, "mapping");
        }
        crate::model_policy::ModelPolicyRuleParseError::UnknownOverrideKey { key } => {
            push_agent_invalid(
                diags,
                grandchild("override", &key),
                key,
                "effort, sandbox, approval, network",
            );
        }
        crate::model_policy::ModelPolicyRuleParseError::NetworkHostsNotAllowed { key } => {
            push_agent_invalid(
                diags,
                grandchild("override", &key),
                key,
                "network host sets on settings, profile, overlay, or CLI",
            );
        }
        crate::model_policy::ModelPolicyRuleParseError::OverrideValueInvalid {
            key,
            found,
            allowed,
        } => {
            push_agent_invalid(diags, grandchild("override", &key), found, allowed);
        }
        crate::model_policy::ModelPolicyRuleParseError::NoFallbackMustBeBoolean { found } => {
            push_agent_invalid(diags, child("no-fallback"), found, "boolean");
        }
        crate::model_policy::ModelPolicyRuleParseError::WhenInvalid { found } => {
            push_agent_invalid(diags, child("when"), found, "non-empty one-line string");
        }
        crate::model_policy::ModelPolicyRuleParseError::EntryMustBeNameOrMapping { found } => {
            push_agent_invalid(
                diags,
                rule_path,
                found,
                "model name or mapping with `model`",
            );
        }
        crate::model_policy::ModelPolicyRuleParseError::EntryModelMissing => {
            push_agent_invalid(diags, child("model"), "<missing>", "non-empty string");
        }
        crate::model_policy::ModelPolicyRuleParseError::EntryModelInvalid { found } => {
            push_agent_invalid(diags, child("model"), found, "non-empty string");
        }
    }
}

fn parse_model_policies(
    val: &Value,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> Vec<ModelPolicyRule> {
    let Some(seq) = val.as_sequence() else {
        push_agent_invalid(
            diags,
            crate::diagnostic::key_path("model-policies"),
            crate::ordered::plain(val),
            "sequence of rules",
        );
        return vec![];
    };

    let mut out = Vec::new();
    for (index, entry) in seq.iter().enumerate() {
        let reading = crate::model_policy::read_model_policy_rule(entry);
        for unknown in reading.unknown {
            let mut path = crate::diagnostic::key_path("model-policies");
            path.push(crate::diagnostic::PathSegment::Index(index));
            path.push(crate::diagnostic::PathSegment::Key(unknown.clone()));
            diags.push(crate::diagnostic::unknown_field(
                path,
                &format!("model-policies[{index}]"),
                &unknown,
            ));
        }
        match reading.rule {
            Ok(rule) => out.push(rule),
            Err(errors) => {
                for error in errors {
                    push_model_policy_parse_error(diags, "model-policies", index, error);
                }
            }
        }
    }
    out
}

fn parse_models(
    val: &Value,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> Vec<ModelEntry> {
    let Some(seq) = val.as_sequence() else {
        push_agent_invalid(
            diags,
            crate::diagnostic::key_path("models"),
            crate::ordered::plain(val),
            "sequence of model names or mappings",
        );
        return vec![];
    };

    let mut out = Vec::new();
    for (index, entry) in seq.iter().enumerate() {
        let entry_path = || {
            let mut path = crate::diagnostic::key_path("models");
            path.push(crate::diagnostic::PathSegment::Index(index));
            path
        };
        if entry.as_str() == Some(crate::model_policy::MODELS_SPLICE) {
            diags.push(crate::diagnostic::SchemaDiagnostic::new(
                "models.splice",
                crate::diagnostic::Severity::Error,
                entry_path(),
                format!(
                    "`models[{index}]` is `{}`, which stands for the list of the layer below; a profile has none",
                    crate::model_policy::MODELS_SPLICE
                ),
            ));
            continue;
        }
        if entry
            .as_mapping()
            .is_some_and(|entry| entry.contains_key(crate::model_policy::DROP_KEY))
        {
            diags.push(crate::diagnostic::SchemaDiagnostic::new(
                "models.drop",
                crate::diagnostic::Severity::Error,
                entry_path(),
                format!(
                    "`models[{index}]` has `drop`, which takes a model out of the list of the layer below; a profile has none, so leave the model out"
                ),
            ));
            continue;
        }
        let reading = crate::model_policy::read_model_entry(entry);
        for unknown in reading.unknown {
            let mut path = entry_path();
            path.push(crate::diagnostic::PathSegment::Key(unknown.clone()));
            diags.push(crate::diagnostic::unknown_field(
                path,
                &format!("models[{index}]"),
                &unknown,
            ));
        }
        match reading.entry {
            Ok(entry) => out.push(entry),
            Err(errors) => {
                for error in errors {
                    push_model_policy_parse_error(diags, "models", index, error);
                }
            }
        }
    }
    out
}

fn parse_invocability_field(
    field: &str,
    raw: Option<&Value>,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> (bool, bool) {
    let (value, had_field, invalid) = parse_invocability_axis(raw);
    if let Some(invalid) = invalid {
        push_agent_invalid(
            diags,
            crate::diagnostic::key_path(field),
            invalid,
            "boolean",
        );
    }
    (value, had_field)
}

fn read_string(
    value: &Value,
    field: &'static str,
    non_empty: bool,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> Option<String> {
    let Some(value) = value.as_str() else {
        diags.push(crate::diagnostic::SchemaDiagnostic::new(
            "field.type",
            crate::diagnostic::Severity::Error,
            crate::diagnostic::key_path(field),
            format!("`{field}` must be a string"),
        ));
        return None;
    };
    if non_empty {
        let value = value.trim();
        if value.is_empty() {
            diags.push(crate::diagnostic::SchemaDiagnostic::new(
                "field.value",
                crate::diagnostic::Severity::Error,
                crate::diagnostic::key_path(field),
                format!("`{field}` must be a non-empty string"),
            ));
            return None;
        }
        return Some(value.to_owned());
    }
    Some(value.to_owned())
}

fn read_string_list(
    value: Option<&Value>,
    path: Vec<crate::diagnostic::PathSegment>,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> Vec<String> {
    use crate::diagnostic::{PathSegment, SchemaDiagnostic, Severity, display_path};
    let Some(value) = value else {
        return Vec::new();
    };
    let Some(values) = value.as_sequence() else {
        let display = display_path(&path);
        diags.push(SchemaDiagnostic::new(
            "field.type",
            Severity::Error,
            path,
            format!("`{display}` must be a list of non-empty strings"),
        ));
        return Vec::new();
    };
    let display = display_path(&path);
    values
        .iter()
        .enumerate()
        .filter_map(|(index, value)| {
            if let Value::String(text) = value
                && !text.trim().is_empty()
            {
                return Some(text.clone());
            }
            let mut entry_path = path.clone();
            entry_path.push(PathSegment::Index(index));
            diags.push(SchemaDiagnostic::new(
                if value.is_string() {
                    "field.value"
                } else {
                    "field.type"
                },
                Severity::Error,
                entry_path,
                format!("`{display}` entry {} must be a non-empty string", index + 1),
            ));
            None
        })
        .collect()
}

/// A host set: a list of hosts, or for an allow set `{replace: [...]}`, which clears the lower
/// layers' hosts. A package profile cannot replace a deny set, so a project's deny always applies.
fn read_host_set(
    field: &'static str,
    value: &Value,
    allow_replace: bool,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> PermissionSet<NetworkHost> {
    use crate::diagnostic::{PathSegment, key_path};
    const SHAPE: &str = "list of exact hosts, IPs, *.example.com, or **.example.com; or {replace: [...]} for an allow set";
    let mut path = key_path(field);
    let (replace, entries) = match value {
        Value::Sequence(entries) => (false, entries),
        Value::Mapping(mapping)
            if mapping.len() == 1
                && mapping
                    .get("replace")
                    .is_some_and(|entries| entries.is_sequence()) =>
        {
            if !allow_replace {
                push_agent_invalid(
                    diags,
                    path,
                    crate::ordered::plain(value),
                    "plain list; package profiles cannot replace a deny set",
                );
                return PermissionSet::default();
            }
            path.push(PathSegment::Key("replace".to_owned()));
            let entries = mapping.get("replace").and_then(Value::as_sequence);
            (true, entries.expect("checked to be a sequence"))
        }
        _ => {
            push_agent_invalid(diags, path, crate::ordered::plain(value), SHAPE);
            return PermissionSet::default();
        }
    };
    let hosts = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let parsed = entry
                .as_str()
                .ok_or_else(|| crate::ordered::plain(entry))
                .and_then(|text| text.parse::<NetworkHost>().map_err(|_| text.to_owned()));
            parsed
                .map_err(|found| {
                    let mut entry_path = path.clone();
                    entry_path.push(PathSegment::Index(index));
                    push_agent_invalid(diags, entry_path, found, NetworkHost::ALLOWED);
                })
                .ok()
        })
        .collect();
    if replace {
        PermissionSet::Replace { replace: hosts }
    } else {
        PermissionSet::Add(hosts)
    }
}

fn read_skills(value: &Value, diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>) -> SkillsSpec {
    use crate::diagnostic::{PathSegment, key_path};
    let root = key_path("skills");
    let Value::Mapping(mapping) = value else {
        return SkillsSpec {
            load: read_string_list(Some(value), root, diags),
            available: Vec::new(),
        };
    };
    let read_axis = |name: &str, diags: &mut Vec<_>| {
        let mut path = root.clone();
        path.push(PathSegment::Key(name.to_owned()));
        read_string_list(mapping.get(Value::String(name.to_owned())), path, diags)
    };
    SkillsSpec {
        load: read_axis("load", diags),
        available: read_axis("available", diags),
    }
}

pub(crate) fn read_fields(
    fm: &Frontmatter,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> AgentProfile {
    use crate::diagnostic::{SchemaDiagnostic, Severity, key_path};

    let mut profile = AgentProfile {
        name: None,
        description: None,
        harness: None,
        model: None,
        models: None,
        cross_family: Vec::new(),
        mode: None,
        model_invocable: true,
        user_invocable: true,
        had_model_invocable_field: false,
        had_user_invocable_field: false,
        approval: None,
        sandbox: None,
        network: None,
        network_allow: PermissionSet::default(),
        network_deny: PermissionSet::default(),
        effort: None,
        skills: SkillsSpec::default(),
        subagents: Vec::new(),
        tools: EffectiveToolPolicy::default(),
        harness_overrides: HarnessOverrides::default(),
        model_policies: Vec::new(),
    };

    for key in fm.keys() {
        let value = fm.get(&key).expect("frontmatter key came from mapping");
        match key.as_str() {
            "name" => profile.name = read_string(value, "name", true, diags),
            "description" => {
                profile.description = read_string(value, "description", false, diags);
            }
            "harness" => {
                profile.harness = read_string(value, "harness", false, diags).and_then(|name| {
                    crate::harness::parse(&name).or_else(|| {
                        match crate::retired::harness_diagnostic(&name, key_path("harness")) {
                            Some(retired) => diags.push(retired),
                            None => push_unknown_harness(diags, &name),
                        }
                        None
                    })
                });
            }
            "model" => profile.model = read_string(value, "model", true, diags),
            "mode" => {
                profile.mode =
                    read_string(value, "mode", false, diags).and_then(|mode| match mode.as_str() {
                        "primary" => Some(AgentMode::Primary),
                        "subagent" => Some(AgentMode::Subagent),
                        other => {
                            push_agent_invalid(
                                diags,
                                key_path("mode"),
                                other.to_string(),
                                "primary, subagent",
                            );
                            None
                        }
                    });
            }
            "model-invocable" => {
                (profile.model_invocable, profile.had_model_invocable_field) =
                    parse_invocability_field("model-invocable", Some(value), diags);
            }
            "user-invocable" => {
                (profile.user_invocable, profile.had_user_invocable_field) =
                    parse_invocability_field("user-invocable", Some(value), diags);
            }
            "approval" => {
                profile.approval =
                    read_string(value, "approval", false, diags).and_then(|approval| {
                        ApprovalMode::parse(&approval).or_else(|| {
                            push_agent_invalid(
                                diags,
                                key_path("approval"),
                                approval,
                                ApprovalMode::ALLOWED,
                            );
                            None
                        })
                    });
            }
            "sandbox" => {
                profile.sandbox = read_string(value, "sandbox", false, diags).and_then(|sandbox| {
                    SandboxMode::parse(&sandbox).or_else(|| {
                        push_agent_invalid(
                            diags,
                            key_path("sandbox"),
                            sandbox,
                            SandboxMode::ALLOWED,
                        );
                        None
                    })
                });
            }
            "network" => {
                profile.network = read_string(value, "network", false, diags).and_then(|network| {
                    NetworkPolicy::parse(&network).or_else(|| {
                        push_agent_invalid(
                            diags,
                            key_path("network"),
                            network,
                            NetworkPolicy::ALLOWED,
                        );
                        None
                    })
                });
            }
            "network-allow" => {
                profile.network_allow = read_host_set("network-allow", value, true, diags);
            }
            "network-deny" => {
                profile.network_deny = read_host_set("network-deny", value, false, diags);
            }
            "effort" if value.is_null() => profile.effort = Some(EffortRequest::Default),
            "effort" => {
                profile.effort = read_string(value, "effort", false, diags).and_then(|effort| {
                    EffortRequest::parse(&effort).or_else(|| {
                        push_agent_invalid(
                            diags,
                            key_path("effort"),
                            effort,
                            EffortRequest::ALLOWED,
                        );
                        None
                    })
                });
            }
            "skills" => profile.skills = read_skills(value, diags),
            "subagents" => {
                profile.subagents = read_string_list(Some(value), key_path("subagents"), diags);
            }
            "tools" => {
                if value.is_sequence() {
                    diags.push(SchemaDiagnostic::new(
                        "tools.list-form",
                        Severity::Error,
                        key_path("tools"),
                        "`tools` must be an action map; list form was removed",
                    ));
                } else {
                    let mut invalid = |path, value: &str, allowed: &'static str| {
                        push_agent_invalid(diags, path, value, allowed);
                    };
                    profile.tools = tool_policy::parse_tool_policy(Some(value), &mut invalid);
                }
            }
            "harness-overrides" => {
                profile.harness_overrides = parse_harness_overrides("agent", value, diags);
            }
            "model-policies" => profile.model_policies = parse_model_policies(value, diags),
            "models" => profile.models = Some(parse_models(value, diags)),
            "cross-family" => {
                let path = key_path("cross-family");
                let values = match value {
                    Value::String(text) => {
                        if text.trim().is_empty() {
                            diags.push(SchemaDiagnostic::new(
                                "field.value",
                                Severity::Error,
                                path.clone(),
                                "`cross-family` must be a non-empty category or list of categories",
                            ));
                            Vec::new()
                        } else {
                            vec![text.clone()]
                        }
                    }
                    Value::Sequence(_) => read_string_list(Some(value), path.clone(), diags),
                    Value::Null | Value::Bool(_) => {
                        diags.push(SchemaDiagnostic::new(
                            "cross-family.invalid",
                            Severity::Warning,
                            path.clone(),
                            format!(
                                "`cross-family` expects a category or list of categories (known: {}); treating as off",
                                CrossFamilyCategory::KNOWN.join(", ")
                            ),
                        ));
                        Vec::new()
                    }
                    _ => {
                        diags.push(SchemaDiagnostic::new(
                            "field.type",
                            Severity::Error,
                            path.clone(),
                            "`cross-family` must be a category or list of categories",
                        ));
                        Vec::new()
                    }
                };
                diags.extend(cross_family_unknown_diagnostics(&values, &path, None));
                profile.cross_family = values;
            }
            _ => diags.push(unrecognized_field(DefinitionKind::Agent, &key)),
        }
    }

    check_model_list(&profile, diags);
    profile
}

/// What the profile's two spellings of its model list may not do together, and what a list may
/// not repeat. `mars sync` fails the package that has such a profile.
fn check_model_list(profile: &AgentProfile, diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>) {
    use crate::diagnostic::{PathSegment, SchemaDiagnostic, Severity, key_path};
    for (index, rule) in profile.model_policies.iter().enumerate() {
        if rule.match_type != ModelPolicyMatchType::ModelGlob || rule.when.is_none() {
            continue;
        }
        let mut path = key_path("model-policies");
        path.extend([PathSegment::Index(index), PathSegment::Key("when".into())]);
        diags.push(SchemaDiagnostic::new(
            "models.glob-when",
            Severity::Warning,
            path,
            format!(
                "`model-policies[{index}]` is a glob rule, and only list entries show their `when`"
            ),
        ));
    }
    let Some(models) = &profile.models else {
        return;
    };
    let error = |code: &str, path, message: String| {
        SchemaDiagnostic::new(code, Severity::Error, path, message)
    };
    if profile.model.is_some() {
        diags.push(error(
            "models.with-model",
            key_path("model"),
            "`model` beside `models`: the first entry of `models` is the default; delete `model`"
                .into(),
        ));
    }
    for (index, rule) in profile.model_policies.iter().enumerate() {
        if rule.match_type == ModelPolicyMatchType::ModelGlob {
            continue;
        }
        let mut path = key_path("model-policies");
        path.push(PathSegment::Index(index));
        diags.push(error(
            "models.with-rule",
            path,
            format!(
                "`model-policies[{index}]` names `{}` beside `models`: write it as an entry of `models`; `model-policies` keeps only glob rules there",
                rule.match_value
            ),
        ));
    }
    let items: Vec<ModelsItem> = models.iter().cloned().map(ModelsItem::Entry).collect();
    for problem in crate::model_policy::list_problems(&items) {
        let mut path = key_path("models");
        path.extend(problem.index.map(PathSegment::Index));
        diags.push(error(problem.code, path, problem.message));
    }
}

/// Read an Agent definition through the versioned schema contract.
pub fn read(content: &str) -> crate::read::DefinitionRead<AgentProfile> {
    crate::read::read_with(content, read_fields)
}
