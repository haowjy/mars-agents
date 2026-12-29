//! Skill definition reading.

use crate::agent::{read_skills, read_string_list, skills_shape};
use crate::diagnostic::{SchemaDiagnostic, Severity, child_path, key_path, unrecognized_field};
use crate::field_catalog::{Field, FieldShape as Shape};
use crate::frontmatter::{Frontmatter, SkillsSpec};
use crate::invocability::parse_invocability_axis;
use crate::item::DefinitionKind;
use serde_json::json;
use serde_yaml::Value;
use std::sync::LazyLock;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct SkillProfile {
    pub name: Option<String>,
    pub description: Option<String>,
    /// `metadata.type`, kept apart for callers; the reading carries it under `metadata`.
    #[serde(skip)]
    pub skill_type: Option<String>,
    pub model_invocable: bool,
    pub user_invocable: bool,
    /// The skills this one loads or offers with it.
    pub skills: SkillsSpec,
    /// The agents this skill has whoever loads it start.
    pub subagents: Vec<String>,
    pub license: Option<String>,
    pub compatibility: Option<String>,
    #[serde(serialize_with = "serialize_metadata")]
    pub metadata: Option<Value>,
    /// true when the source frontmatter explicitly set `model-invocable`
    #[serde(skip)]
    pub had_model_invocable_field: bool,
    #[serde(skip)]
    pub has_frontmatter: bool,
    /// Per-harness native keys (`harness-overrides:`), written only to that harness's file.
    #[serde(skip)]
    pub harness_overrides: crate::harness_overrides::HarnessOverrides,
}

/// Non-JSON YAML (tags, non-string keys) is left out, as in the reading's `frontmatter`,
/// where it carries a `yaml.non-json-value` diagnostic.
fn serialize_metadata<S: serde::Serializer>(
    value: &Option<Value>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::Serialize;
    value
        .as_ref()
        .and_then(|value| crate::ordered::OrderedValue::from_yaml(value).ok())
        .serialize(serializer)
}

/// The frontmatter keys Mars writes into a harness's native skill file itself. A
/// `harness-overrides` entry never replaces one (native lowering keeps Mars's value and reports
/// the override as dropped), so the translation's set-aside never moves one there either. The
/// Agent counterpart is [`crate::agent::LoweredField`].
pub const LOWERED_KEYS: &[&str] = &[
    "name",
    "description",
    "license",
    "metadata",
    "disable-model-invocation",
    "user-invocable",
    "disable-slash-command",
    "alwaysApply",
];

/// The keys that carry a skill's tool policy.
pub(crate) fn tool_keys() -> impl Iterator<Item = &'static str> {
    ["tools", "allowed-tools", "allowed_tools"]
        .into_iter()
        .chain(crate::tool_policy::DISALLOWED_SPELLINGS)
}

fn read_string(value: &Value, key: &str, diags: &mut Vec<SchemaDiagnostic>) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_owned());
    }
    diags.push(SchemaDiagnostic::new(
        "field.type",
        Severity::Error,
        key_path(key),
        format!("`{key}` must be a string"),
    ));
    None
}

fn read_invocable(value: &Value, key: &str, diags: &mut Vec<SchemaDiagnostic>) -> (bool, bool) {
    let (value, had_field, invalid) = parse_invocability_axis(Some(value));
    if invalid.is_some() {
        diags.push(SchemaDiagnostic::new(
            "field.type",
            Severity::Error,
            key_path(key),
            format!("`{key}` must be true or false"),
        ));
    }
    (value, had_field)
}

pub(crate) static SKILL_FIELDS: LazyLock<[Field<SkillProfile>; 10]> = LazyLock::new(|| {
    [
        Field::new(
            "name",
            Shape::string(true, false),
            json!(null),
            "The name used to refer to this skill.",
            |key, value, profile: &mut SkillProfile, diags| {
                profile.name = read_string(value, key, diags).map(|text| text.trim().to_owned())
            },
        ),
        Field::new(
            "description",
            Shape::string(true, true),
            json!(null),
            "What this skill teaches and when to use it.",
            |key, value, profile: &mut SkillProfile, diags| {
                profile.description = read_string(value, key, diags)
            },
        ),
        Field::new(
            "license",
            Shape::string(false, false),
            json!(null),
            "The license that applies to this skill.",
            |key, value, profile: &mut SkillProfile, diags| {
                profile.license = read_string(value, key, diags)
            },
        ),
        Field::new(
            "compatibility",
            Shape::string(false, false),
            json!(null),
            "Requirements for using this skill.",
            |key, value, profile: &mut SkillProfile, diags| {
                profile.compatibility = read_string(value, key, diags)
            },
        ),
        Field::new(
            "metadata",
            Shape::Any.map(),
            json!(null),
            "Author-defined metadata; the optional type entry must be a string.",
            |key, value, profile, diags| {
                profile.metadata = Some(value.clone());
                if let Some(mapping) = value.as_mapping() {
                    if let Some(skill_type) = mapping.get(Value::String("type".to_string())) {
                        if let Some(skill_type) = skill_type.as_str() {
                            profile.skill_type = Some(skill_type.to_owned());
                        } else {
                            diags.push(SchemaDiagnostic::new(
                                "field.type",
                                Severity::Error,
                                child_path(key, "type"),
                                "`metadata.type` must be a string",
                            ));
                        }
                    }
                } else {
                    diags.push(SchemaDiagnostic::new(
                        "field.type",
                        Severity::Error,
                        key_path(key),
                        "`metadata` must be a map",
                    ));
                }
            },
        ),
        Field::new(
            "model-invocable",
            Shape::Bool,
            json!(true),
            "Whether agents can load this skill.",
            |key, value, profile, diags| {
                (profile.model_invocable, profile.had_model_invocable_field) =
                    read_invocable(value, key, diags);
            },
        ),
        Field::new(
            "user-invocable",
            Shape::Bool,
            json!(true),
            "Whether users can invoke this skill directly.",
            |key, value, profile, diags| {
                (profile.user_invocable, _) = read_invocable(value, key, diags);
            },
        ),
        Field::new(
            "skills",
            skills_shape(
                "Skills loaded together with this one.",
                "Skills that can be loaded when needed once this one is.",
            ),
            json!({"available": [], "load": []}),
            "Other skills this skill depends on.",
            |_, value, profile, diags| profile.skills = read_skills(value, diags),
        ),
        Field::new(
            "subagents",
            Shape::string(true, false).list(),
            json!([]),
            "Agents this skill offers to start once it is loaded.",
            |key, value, profile, diags| {
                profile.subagents = read_string_list(Some(value), key_path(key), diags);
            },
        ),
        Field::new(
            "harness-overrides",
            Shape::Any.map().map(),
            json!(null),
            "Native settings passed through to the named harness.",
            |_, value, profile, diags| {
                profile.harness_overrides =
                    crate::harness_overrides::parse_harness_overrides("skill", value, diags);
            },
        ),
    ]
});

pub(crate) fn read_fields(
    fm: &Frontmatter,
    diags: &mut Vec<crate::diagnostic::SchemaDiagnostic>,
) -> SkillProfile {
    let mut profile = SkillProfile {
        name: None,
        description: None,
        skill_type: None,
        model_invocable: true,
        user_invocable: true,
        skills: SkillsSpec::default(),
        subagents: Vec::new(),
        license: None,
        compatibility: None,
        metadata: None,
        had_model_invocable_field: false,
        has_frontmatter: fm.has_frontmatter(),
        harness_overrides: Default::default(),
    };
    let mut classification_diagnostics = Vec::new();
    let mut field_diagnostics = Vec::new();

    for key in fm.keys() {
        let value = fm.get(&key).expect("frontmatter key came from mapping");
        if let Some(field) = SKILL_FIELDS.iter().find(|field| field.def.key == key) {
            (field.read)(field.def.key, value, &mut profile, &mut field_diagnostics);
        } else {
            classification_diagnostics.push(unrecognized_field(DefinitionKind::Skill, &key));
        }
    }

    diags.append(&mut classification_diagnostics);

    if !fm.has_frontmatter() {
        diags.push(SchemaDiagnostic::new(
            "skill.no-frontmatter",
            Severity::Warning,
            Vec::new(),
            "body-only skill has no frontmatter",
        ));
    } else {
        for (key, value) in [
            ("name", profile.name.as_deref()),
            ("description", profile.description.as_deref()),
        ] {
            if value.is_none_or(|value| value.trim().is_empty()) {
                diags.push(SchemaDiagnostic::new(
                    "field.required",
                    Severity::Error,
                    key_path(key),
                    format!("`{key}` must be a non-empty string"),
                ));
            }
        }
    }
    diags.append(&mut field_diagnostics);

    profile
}

/// Read a `variants/<harness>/SKILL.md`. A harness gets its body under the base skill's lowered
/// frontmatter; a variant this refuses is not used, and the harness gets the base body.
pub fn read_variant(bytes: &[u8]) -> Result<crate::frontmatter::Frontmatter, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    crate::frontmatter::parse(text).map_err(|error| error.to_string())
}

/// Read a skill definition through the versioned schema contract.
pub fn read(content: &str) -> crate::read::DefinitionRead<SkillProfile> {
    crate::read::read_with(content, read_fields)
}
