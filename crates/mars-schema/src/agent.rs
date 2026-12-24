//! Agent definition reader.

use crate::HarnessId;
use serde_yaml::Value;

use crate::append_instructions::{AppendInstructions, AppendInstructionsError};
use crate::diagnostic::{SchemaDiagnostic, Severity, key_path, push_invalid, unrecognized_field};
use crate::field_catalog::{EnumValue, Field, FieldDef, FieldShape, FieldStatus};
use crate::frontmatter::{Frontmatter, SkillsSpec};
use crate::harness_overrides::{HarnessOverrides, parse_harness_overrides};
use crate::invocability::parse_invocability_axis;
use crate::item::DefinitionKind;
use crate::model_policy::{ModelEntry, ModelPolicyMatchType, ModelPolicyRule, ModelsItem};
use crate::network::{NetworkHost, NetworkPolicy};
use crate::permission_set::PermissionSet;
use crate::tool_policy::{self, EffectiveToolPolicy};
use serde_json::json;
use std::sync::LazyLock;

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
    crate::field_catalog::field_values! { (&), self;
        Primary => "primary", "Launch as the main Agent for a session.";
        Subagent => "subagent", "Run as a subagent launched by another Agent.";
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
    crate::field_catalog::allowed_values_alias!();

    crate::field_catalog::field_values! { (&), self;
        Default => "default", "Use the harness’s default approval policy.";
        Auto => "auto", "Approve safe operations automatically and prompt for destructive ones.";
        Confirm => "confirm", "Prompt before every tool call.";
        Never => "never", "Run tool calls without prompting for approval.";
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
    crate::field_catalog::allowed_values_alias!();

    crate::field_catalog::field_values! { (&), self;
        Default => "default", "Use the harness’s default filesystem access.";
        ReadOnly => "read-only", "Read files without writing them.";
        WorkspaceWrite => "workspace-write", "Allow writes within the project workspace.";
        DangerFullAccess => "danger-full-access", "Allow unrestricted filesystem access.";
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

macro_rules! effort_levels {
    ($($level:ident => $text:literal, $summary:literal);+ $(;)?) => {
        /// The ladder, lowest first.
        pub const LADDER: [Self; [$(Self::$level),+].len()] = [$(Self::$level),+];

        pub(crate) const fn choice(self) -> EnumValue {
            match self {
                $(Self::$level => EnumValue::described($text, $summary),)+
            }
        }
    };
}

impl EffortLevel {
    effort_levels! {
        None => "none", "Turn reasoning off.";
        Minimal => "minimal", "Use the lowest reasoning level above off.";
        Low => "low", "Use a small reasoning budget.";
        Medium => "medium", "Use a moderate reasoning budget.";
        High => "high", "Use a large reasoning budget.";
        XHigh => "xhigh", "Use more reasoning than high.";
        Max => "max", "Use the highest reasoning level.";
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.to_ascii_lowercase();
        Self::LADDER.into_iter().find(|level| level.as_str() == s)
    }

    pub const fn as_str(self) -> &'static str {
        self.choice().value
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
    crate::field_catalog::allowed_values_alias!();

    /// The values `parse` accepts, as the invalid-value errors list them.
    pub const VALUES: &'static [&'static str] = &{
        let mut values = [Self::Default.as_str(); EffortLevel::LADDER.len() + 1];
        let mut i = 0;
        while i < EffortLevel::LADDER.len() {
            values[i + 1] = EffortLevel::LADDER[i].as_str();
            i += 1;
        }
        values
    };

    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case(Self::Default.as_str()) {
            return Some(Self::Default);
        }
        EffortLevel::parse(s).map(Self::Level)
    }

    pub const fn as_str(self) -> &'static str {
        self.choice().value
    }

    pub(crate) const fn choice(self) -> EnumValue {
        match self {
            Self::Default => {
                EnumValue::described("auto", "Use the host’s default reasoning effort.")
            }
            Self::Level(level) => level.choice(),
        }
    }

    pub(crate) fn choices(levels: impl IntoIterator<Item = EffortLevel>) -> Vec<EnumValue> {
        std::iter::once(Self::Default.choice())
            .chain(levels.into_iter().map(EffortLevel::choice))
            .collect()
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
                Self::VALUES.join(", ")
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
    #[deprecated(note = "Use VALUES or field_catalog::field_catalog instead")]
    pub const KNOWN: &'static [&'static str] = Self::VALUES;

    crate::field_catalog::field_values! { (), self;
        Lab => "lab", "Choose a model from a different lab than the spawning Agent’s model.";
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
                CrossFamilyCategory::VALUES.join(", ")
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
    /// Extra instructions appended to this agent's prompt on every model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append_instructions: Option<AppendInstructions>,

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
    allowed: &str,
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
        crate::model_policy::ModelPolicyRuleParseError::AppendInstructionsInvalid { found } => {
            push_agent_invalid(
                diags,
                child("append-instructions"),
                found,
                "string or list of strings",
            );
        }
        crate::model_policy::ModelPolicyRuleParseError::AppendInstructionsDuplicate => {
            diags.push(SchemaDiagnostic::new(
                "field.duplicate",
                Severity::Error,
                child("append-instructions"),
                "`append-instructions` and `append_instructions` cannot both be set",
            ));
        }
        crate::model_policy::ModelPolicyRuleParseError::AppendInstructionsSpliceTwice => {
            diags.push(SchemaDiagnostic::new(
                "append-instructions.splice-twice",
                Severity::Error,
                child("append-instructions"),
                "`...` may appear at most once in `append-instructions`",
            ));
        }
        crate::model_policy::ModelPolicyRuleParseError::AppendInstructionsSpliceInProfile => {
            diags.push(SchemaDiagnostic::new(
                "append-instructions.splice",
                Severity::Error,
                child("append-instructions"),
                "`...` stands for the text from the layer below; a profile has none",
            ));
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
        let reading = crate::model_policy::read_model_entry(entry, false);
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

fn read_enum<T>(
    key: &'static str,
    value: &Value,
    values: &[&str],
    parse: fn(&str) -> Option<T>,
    diags: &mut Vec<SchemaDiagnostic>,
) -> Option<T> {
    let value = read_string(value, key, false, diags)?;
    parse(&value).or_else(|| {
        push_agent_invalid(diags, key_path(key), value, &values.join(", "));
        None
    })
}

fn effort_shape() -> FieldShape {
    FieldShape::Enum {
        values: EffortRequest::choices(EffortLevel::LADDER),
    }
}

fn model_overrides() -> Vec<FieldDef> {
    use FieldShape as Shape;
    [
        ("effort", effort_shape(), "Reasoning effort for this model."),
        (
            "sandbox",
            Shape::choices(SandboxMode::CHOICES),
            "Filesystem access for this model.",
        ),
        (
            "approval",
            Shape::choices(ApprovalMode::CHOICES),
            "When this model's tool calls need approval.",
        ),
        (
            "network",
            Shape::choices(NetworkPolicy::CHOICES),
            "Shell network access for this model.",
        ),
    ]
    .into_iter()
    .map(|(key, shape, summary)| FieldDef::new(key, shape, json!(null), summary))
    .collect()
}

pub(crate) static AGENT_FIELDS: LazyLock<[Field<AgentProfile>; 21]> = LazyLock::new(|| {
    use FieldShape as Shape;
    let mut model = Field::new(
        "model",
        Shape::string(true, false),
        json!(null),
        "The default model (use models in new profiles).",
        |key, value, profile: &mut AgentProfile, diags| {
            profile.model = read_string(value, key, true, diags)
        },
    );
    model.def.status = FieldStatus::Deprecated { r#use: "models" };
    let mut model_entry = vec![
        FieldDef::new(
            "model",
            Shape::string(true, false),
            json!(null),
            "Model alias or ID.",
        ),
        FieldDef::new(
            "when",
            Shape::string(true, false),
            json!(null),
            "A one-line hint for when to pick this model.",
        ),
        FieldDef::new(
            "no-fallback",
            Shape::Bool,
            json!(null),
            "Pick this model only when it is asked for.",
        ),
        FieldDef::new(
            "append-instructions",
            Shape::string(false, true),
            json!(null),
            "Extra instructions appended to the prompt when this model runs.",
        ),
    ];
    model_entry.extend(model_overrides());
    [
        Field::new(
            "name",
            Shape::string(true, false),
            json!(null),
            "The name used to refer to this agent.",
            |key, value, profile, diags| profile.name = read_string(value, key, true, diags),
        ),
        Field::new(
            "description",
            Shape::string(false, true),
            json!(null),
            "What this agent does and when to use it.",
            |key, value, profile, diags| {
                profile.description = read_string(value, key, false, diags);
            },
        ),
        Field::new(
            "append-instructions",
            Shape::string(false, true),
            json!(null),
            "Extra instructions appended to this agent's prompt on every model.",
            |key, value, profile: &mut AgentProfile, diags| {
                if profile.append_instructions.is_some() {
                    diags.push(SchemaDiagnostic::new(
                        "field.duplicate",
                        Severity::Error,
                        key_path(key),
                        "`append-instructions` and `append_instructions` cannot both be set",
                    ));
                    return;
                }
                match AppendInstructions::from_yaml(value, false) {
                    Ok(parsed) => profile.append_instructions = parsed,
                    Err(AppendInstructionsError::InvalidType { found }) => {
                        push_agent_invalid(
                            diags,
                            key_path(key),
                            found,
                            "string or list of strings",
                        );
                    }
                    Err(AppendInstructionsError::SpliceTwice) => {
                        diags.push(SchemaDiagnostic::new(
                            "append-instructions.splice-twice",
                            Severity::Error,
                            key_path(key),
                            "`...` may appear at most once in `append-instructions`",
                        ));
                    }
                    Err(AppendInstructionsError::SpliceInProfile) => {
                        diags.push(SchemaDiagnostic::new(
                            "append-instructions.splice",
                            Severity::Error,
                            key_path(key),
                            "`...` stands for the text from the layer below; a profile has none",
                        ));
                    }
                }
            },
        )
        .with_aliases(&["append_instructions"]),
        Field::new(
            "harness",
            Shape::choices(crate::harness::CHOICES),
            json!(null),
            "The harness that runs this agent.",
            |key, value, profile, diags| {
                profile.harness = read_string(value, key, false, diags).and_then(|name| {
                    crate::harness::parse(&name).or_else(|| {
                        match crate::retired::harness_diagnostic(&name, key_path(key)) {
                            Some(retired) => diags.push(retired),
                            None => push_unknown_harness(diags, &name),
                        }
                        None
                    })
                });
            },
        ),
        Field::new(
            "mode",
            Shape::choices(AgentMode::CHOICES),
            json!(null),
            "Whether this agent is primary or a subagent.",
            |key, value, profile, diags| {
                profile.mode = read_enum(key, value, AgentMode::VALUES, AgentMode::parse, diags);
            },
        ),
        Field::new(
            "model-invocable",
            Shape::Bool,
            json!(true),
            "Whether other agents can call this agent.",
            |key, value, profile, diags| {
                (profile.model_invocable, profile.had_model_invocable_field) =
                    parse_invocability_field(key, Some(value), diags);
            },
        ),
        Field::new(
            "user-invocable",
            Shape::Bool,
            json!(true),
            "Whether users can invoke this agent directly.",
            |key, value, profile, diags| {
                (profile.user_invocable, profile.had_user_invocable_field) =
                    parse_invocability_field(key, Some(value), diags);
            },
        ),
        model,
        Field::new(
            "models",
            Shape::Object {
                fields: model_entry,
            }
            .list(),
            json!(null),
            "Models in preference order, starting with the default.",
            |_, value, profile, diags| profile.models = Some(parse_models(value, diags)),
        ),
        Field::new(
            "model-policies",
            Shape::Object {
                fields: vec![
                    FieldDef::new(
                        "match",
                        Shape::Object {
                            fields: [
                                ("model", "An exact model ID."),
                                ("alias", "An exact model alias."),
                                ("model-glob", "A glob pattern for model IDs."),
                            ]
                            .into_iter()
                            .map(|(key, summary)| {
                                FieldDef::new(key, Shape::string(true, false), json!(null), summary)
                            })
                            .collect(),
                        },
                        json!(null),
                        "Match by exactly one of model, alias, or model-glob.",
                    ),
                    FieldDef::new(
                        "override",
                        Shape::Object {
                            fields: model_overrides(),
                        },
                        json!({}),
                        "Settings for models that match the rule.",
                    ),
                    FieldDef::new(
                        "no-fallback",
                        Shape::Bool,
                        json!(false),
                        "Keep matching models out of the backup list.",
                    ),
                    FieldDef::new(
                        "when",
                        Shape::string(true, false),
                        json!(null),
                        "A one-line hint for a named model or alias.",
                    ),
                ],
            }
            .list(),
            json!([]),
            "Rules that override settings for matching models.",
            |_, value, profile, diags| profile.model_policies = parse_model_policies(value, diags),
        ),
        Field::new(
            "cross-family",
            Shape::choices(CrossFamilyCategory::CHOICES).list(),
            json!(null),
            "Ways to prefer a backup model that differs from the caller's model.",
            |key, value, profile, diags| {
                let path = key_path(key);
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
                                CrossFamilyCategory::VALUES.join(", ")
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
            },
        ),
        Field::new(
            "effort",
            effort_shape(),
            json!(null),
            "How much reasoning effort to request from the model.",
            |key, value, profile, diags| {
                profile.effort = if value.is_null() {
                    Some(EffortRequest::Default)
                } else {
                    read_enum(
                        key,
                        value,
                        EffortRequest::VALUES,
                        EffortRequest::parse,
                        diags,
                    )
                };
            },
        ),
        Field::new(
            "approval",
            Shape::choices(ApprovalMode::CHOICES),
            json!(null),
            "When tool calls need approval.",
            |key, value, profile, diags| {
                profile.approval =
                    read_enum(key, value, ApprovalMode::VALUES, ApprovalMode::parse, diags);
            },
        ),
        Field::new(
            "sandbox",
            Shape::choices(SandboxMode::CHOICES),
            json!(null),
            "How much filesystem access to give the agent.",
            |key, value, profile, diags| {
                profile.sandbox =
                    read_enum(key, value, SandboxMode::VALUES, SandboxMode::parse, diags);
            },
        ),
        Field::new(
            "network",
            Shape::choices(NetworkPolicy::CHOICES),
            json!(null),
            "Whether shell commands can reach the network.",
            |key, value, profile, diags| {
                profile.network = read_enum(
                    key,
                    value,
                    NetworkPolicy::VALUES,
                    NetworkPolicy::parse,
                    diags,
                );
            },
        ),
        Field::new(
            "network-allow",
            Shape::string(true, false).list(),
            json!([]),
            "Hosts shell commands may reach; use {replace: [...]} to replace inherited hosts.",
            |key, value, profile, diags| {
                profile.network_allow = read_host_set(key, value, true, diags);
            },
        ),
        Field::new(
            "network-deny",
            Shape::string(true, false).list(),
            json!([]),
            "Hosts shell commands may not reach.",
            |key, value, profile, diags| {
                profile.network_deny = read_host_set(key, value, false, diags);
            },
        ),
        Field::new(
            "skills",
            Shape::Object {
                fields: vec![
                    FieldDef::new(
                        "load",
                        Shape::string(true, false).list(),
                        json!([]),
                        "Skills to load into context at startup.",
                    ),
                    FieldDef::new(
                        "available",
                        Shape::string(true, false).list(),
                        json!([]),
                        "Skills the agent can load when needed.",
                    ),
                ],
            },
            json!({"available": [], "load": []}),
            "Skills this agent loads or can use.",
            |_, value, profile, diags| profile.skills = read_skills(value, diags),
        ),
        Field::new(
            "subagents",
            Shape::string(true, false).list(),
            json!([]),
            "Other agents this agent can call.",
            |key, value, profile, diags| {
                profile.subagents = read_string_list(Some(value), key_path(key), diags);
            },
        ),
        Field::new(
            "tools",
            Shape::choices(tool_policy::ToolAction::CHOICES).map(),
            json!([]),
            "Allow, deny, or ask before using tools that match a rule.",
            |key, value, profile, diags| {
                if value.is_sequence() {
                    diags.push(SchemaDiagnostic::new(
                        "tools.list-form",
                        Severity::Error,
                        key_path(key),
                        "`tools` must be an action map; list form was removed",
                    ));
                } else {
                    let mut invalid = |path, value: &str, allowed: &str| {
                        push_agent_invalid(diags, path, value, allowed);
                    };
                    profile.tools = tool_policy::parse_tool_policy(Some(value), &mut invalid);
                }
            },
        ),
        Field::new(
            "harness-overrides",
            Shape::Any.map().map(),
            json!({}),
            "Native settings passed through to the named harness.",
            |_, value, profile, diags| {
                profile.harness_overrides = parse_harness_overrides("agent", value, diags);
            },
        ),
    ]
});

pub(crate) fn read_fields(
    fm: &Frontmatter,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> AgentProfile {
    let mut profile = AgentProfile {
        name: None,
        description: None,
        append_instructions: None,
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
        if let Some(field) = AGENT_FIELDS
            .iter()
            .find(|field| field.def.key == key || field.aliases.contains(&key.as_str()))
        {
            (field.read)(field.def.key, value, &mut profile, diags);
        } else {
            diags.push(unrecognized_field(DefinitionKind::Agent, &key));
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
