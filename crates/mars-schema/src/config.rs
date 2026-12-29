//! What `mars.toml` holds beyond `[package]` and the dependency tables: `[settings]`,
//! `[models]`, `[agents]`, `[skills]` and `[plugin]`, read as the CLI reads them, and the reader
//! the project's other config files share.
//!
//! One serde pass reads a whole file; a key it leaves unread becomes one `field.unknown` note and
//! stays in the file. Nothing here names a key that was once read (see `retired`).

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_ignored::Path as IgnoredPath;

use crate::alias::ModelAlias;
use crate::append_instructions::AppendInstructions;
use crate::dependency::RawEntry;
use crate::diagnostic::{PathSegment, SchemaDiagnostic, unknown_field};
use crate::disabled_models::DisabledModel;
use crate::keys;
use crate::model_policy::{ModelPolicyRule, ModelsItem};
use crate::name_list::{NameList, Subagents};
use crate::names::SourceName;
use crate::network::{NetworkHost, NetworkPolicy};
use crate::package::PackageMetadata as PackageInfo;
use crate::permission_set::PermissionSet;
use crate::skill_overlay::{AgentSkillsOverlay, skills_table};
use crate::tool_rule_map::ToolRuleMap;

/// Top-level mars.toml configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<toml::Value>,
    #[serde(default)]
    pub dependencies: IndexMap<SourceName, RawEntry>,
    /// Local-only dependencies — installed when syncing this repo but NOT
    /// exported to consumers via manifest. Use for dev tooling, prompt
    /// authoring helpers, etc.
    #[serde(
        default,
        skip_serializing_if = "IndexMap::is_empty",
        rename = "local-dependencies"
    )]
    pub local_dependencies: IndexMap<SourceName, RawEntry>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub models: IndexMap<String, ModelAlias>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub agents: IndexMap<String, AgentOverlay>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub skills: IndexMap<String, SkillOverlay>,
    /// A note for each key of the file this Mars did not read, set when the file is read.
    #[serde(skip)]
    pub unknown_keys: Vec<SchemaDiagnostic>,
    /// The Mars the file's tool rules need, set when the file is read.
    #[serde(skip)]
    pub floor: Option<keys::Floor>,
}

/// `approval` and `sandbox` in an overlay take the values an Agent file does, and a bad one
/// fails where it is written.
fn overlay_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
    key: &str,
    valid: fn(&str) -> bool,
    allowed: &str,
) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    match value {
        Some(value) if !valid(&value) => Err(serde::de::Error::custom(format!(
            "`{key}` has invalid value `{value}`; allowed: {allowed}"
        ))),
        value => Ok(value),
    }
}

/// `effort` in an overlay takes the values an Agent file does; TOML has no null, so the
/// harness default is `auto`.
fn overlay_effort<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<crate::agent::EffortRequest>, D::Error> {
    use crate::agent::EffortRequest;
    let Some(value) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    if let Some(request) = EffortRequest::parse(&value) {
        return Ok(Some(request));
    }
    Err(serde::de::Error::custom(format!(
        "`effort` has invalid value `{value}`; allowed: {}",
        EffortRequest::VALUES.join(", ")
    )))
}

fn overlay_approval<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use crate::agent::ApprovalMode;
    overlay_value(
        deserializer,
        "approval",
        |value| ApprovalMode::parse(value).is_some(),
        &ApprovalMode::VALUES.join(", "),
    )
}

fn overlay_sandbox<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use crate::agent::SandboxMode;
    overlay_value(
        deserializer,
        "sandbox",
        |value| SandboxMode::parse(value).is_some(),
        &SandboxMode::VALUES.join(", "),
    )
}

/// `cross-family` in `[settings]` or an overlay: a category, a list of them, or a boolean read as
/// off (`cross_family_bool_notes` warns).
pub fn cross_family_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    struct CrossFamilyVisitor;

    impl<'de> serde::de::Visitor<'de> for CrossFamilyVisitor {
        type Value = Option<Vec<String>>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a category string or list of category strings")
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
            Ok(Some(vec![value.to_owned()]))
        }

        fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Self::Value, E> {
            Ok(Some(vec![value]))
        }

        fn visit_bool<E: serde::de::Error>(self, _value: bool) -> Result<Self::Value, E> {
            // Treated as off; `cross_family_bool_notes` emits the warning for the file.
            Ok(Some(Vec::new()))
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(item) = seq.next_element::<String>()? {
                out.push(item);
            }
            Ok(Some(out))
        }
    }

    deserializer.deserialize_any(CrossFamilyVisitor)
}

/// One file's `[agents.<name>] subagents`.
pub type SubagentList = NameList<Subagents>;

/// Per-agent launch-bundle overlay policy in mars.toml `[agents.<name>]`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AgentOverlay {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Extra instructions appended to the agent's prompt on every model. A string or list
    /// without `...` replaces the lower layer (`""` or `[]` clears); `...` splices the lower
    /// layer's text at that point.
    #[serde(
        default,
        rename = "append-instructions",
        alias = "append_instructions",
        skip_serializing_if = "Option::is_none"
    )]
    pub append_instructions: Option<AppendInstructions>,
    /// Edits the agent's `load` and `available` skills, each on its own.
    #[serde(
        default,
        deserialize_with = "skills_table",
        skip_serializing_if = "Option::is_none"
    )]
    pub skills: Option<AgentSkillsOverlay>,
    /// Edits the list of agents the agent is offered; a subagent with none can't start any. A config file's alone: a
    /// package cannot grant it to another package's agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents: Option<SubagentList>,
    /// Puts this model first (making it the default and demoting any previous default to a
    /// backup, the same list as `models = [x, "..."]`). Beside `models` in one table it applies
    /// first, then `models` edits the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The agent's ordered list of models for this layer: entries, and [`ModelsItem::Rest`] for
    /// the list the layer below produced. Without `Rest` it replaces that list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ModelsItem>>,
    /// Respects in which a spawned agent's model should differ from its spawner's (e.g. `"lab"` or
    /// `["lab"]`). Setting this key replaces the lower layer's list; `[]` turns it off.
    #[serde(
        default,
        rename = "cross-family",
        alias = "cross_family",
        deserialize_with = "cross_family_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub cross_family: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(
        default,
        deserialize_with = "overlay_effort",
        skip_serializing_if = "Option::is_none"
    )]
    pub effort: Option<crate::agent::EffortRequest>,
    #[serde(
        default,
        deserialize_with = "overlay_approval",
        skip_serializing_if = "Option::is_none"
    )]
    pub approval: Option<String>,
    #[serde(
        default,
        deserialize_with = "overlay_sandbox",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkPolicy>,
    #[serde(
        default,
        rename = "network-allow",
        alias = "network_allow",
        skip_serializing_if = "PermissionSet::is_noop"
    )]
    pub network_allow: PermissionSet<NetworkHost>,
    #[serde(
        default,
        rename = "network-deny",
        alias = "network_deny",
        skip_serializing_if = "PermissionSet::is_noop"
    )]
    pub network_deny: PermissionSet<NetworkHost>,
    #[serde(
        default,
        rename = "model-invocable",
        alias = "model_invocable",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_invocable: Option<bool>,
    #[serde(
        default,
        rename = "user-invocable",
        alias = "user_invocable",
        skip_serializing_if = "Option::is_none"
    )]
    pub user_invocable: Option<bool>,
    #[serde(default, skip_serializing_if = "ToolRuleMap::is_empty")]
    pub tools: ToolRuleMap,
    #[serde(
        default,
        rename = "model-policies",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_policies: Option<Vec<ModelPolicyRule>>,
}

/// Per-skill overlay policy in mars.toml `[skills.<name>]`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SkillOverlay {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(
        default,
        rename = "model-invocable",
        alias = "model_invocable",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_invocable: Option<bool>,
    #[serde(
        default,
        rename = "user-invocable",
        alias = "user_invocable",
        skip_serializing_if = "Option::is_none"
    )]
    pub user_invocable: Option<bool>,
}

impl SkillOverlay {
    pub fn is_empty(&self) -> bool {
        self.description.is_none()
            && self.model_invocable.is_none()
            && self.user_invocable.is_none()
    }
}

/// Global settings — extensible via additional fields.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    /// The v0.36 spelling of one target. Retired: nothing reads it as a target. It is a field only
    /// so a warning can name the `targets` to write instead (`retired::managed_root_note`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_root: Option<String>,
    /// Managed target directories materialized from .mars/ canonical store.
    /// When set, only listed targets are populated. When unset, no target-sync
    /// targets are enabled by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<String>>,
    /// Unset means `DEFAULT_MODELS_CACHE_TTL_HOURS`; read it through `models_cache_ttl_hours()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models_cache_ttl_hours: Option<u32>,
    /// Minimum mars binary version required to use this project.
    /// Old binary + new package with this set → compatibility error.
    /// New binary + old package without this set → succeeds with defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_mars_version: Option<String>,
    /// Default harness for launch routing when profile/alias/provider cannot resolve one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_harness: Option<String>,
    /// Project-wide default model token when no CLI override or profile model is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Project-wide network mode when no higher policy layer sets one.
    #[serde(
        default,
        alias = "default-network",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_network: Option<NetworkPolicy>,
    #[serde(
        default,
        rename = "network-allow",
        alias = "network_allow",
        skip_serializing_if = "PermissionSet::is_noop"
    )]
    pub network_allow: PermissionSet<NetworkHost>,
    #[serde(
        default,
        rename = "network-deny",
        alias = "network_deny",
        skip_serializing_if = "PermissionSet::is_noop"
    )]
    pub network_deny: PermissionSet<NetworkHost>,
    /// Tool rules for every agent and for a launch with no agent. Takes every tool action; never `*`.
    #[serde(default, skip_serializing_if = "ToolRuleMap::is_empty")]
    pub tools: ToolRuleMap,
    /// Ordered harness preference for launch-bundle candidate selection.
    ///
    /// When set, replaces built-in provider preference ordering for candidate
    /// selection. First installed candidate wins. When unset, Mars uses the
    /// built-in default (`claude`, `pi`, `codex`, `opencode`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_order: Option<Vec<String>>,
    /// Ordered provider preference for model-first routing tie-breaks.
    ///
    /// Optional soft preference used only after model-name matching. Empty means
    /// preserve harness-reported model order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_order: Option<Vec<String>>,
    /// models.dev provider keys ingested into the models cache.
    ///
    /// Unset uses the built-in default (`anthropic`, `openai`, `google`, `meta`,
    /// `deepseek`, `xai`, `openrouter`). Set replaces that list. `["*"]` ingests
    /// every provider. Catalog-only: a pinned alias still works if the harness
    /// can resolve the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_providers: Option<Vec<String>>,
    /// Controls which harnesses receive native agent files and whether every agent is written.
    #[serde(
        default,
        alias = "native-agents",
        skip_serializing_if = "Option::is_none"
    )]
    pub native_agents: Option<NativeAgentsConfig>,
    #[serde(default, skip_serializing_if = "MeridianSettings::is_empty")]
    pub meridian: MeridianSettings,
    #[serde(
        default,
        rename = "model-policies",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_policies: Option<Vec<ModelPolicyRule>>,
    /// `cross-family` for every agent: replaces each profile's list, and an `[agents.<name>]`
    /// `cross-family` replaces it for that agent. `[]` turns it off everywhere.
    #[serde(
        default,
        rename = "cross-family",
        alias = "cross_family",
        deserialize_with = "cross_family_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub cross_family: Option<Vec<String>>,
    /// Models disabled for this project or user (`{ lab }`, `{ provider }`, or `{ model-glob }`).
    /// Additive across user, project and local config files.
    #[serde(
        default,
        rename = "disabled-models",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub disabled_models: Vec<DisabledModel>,
    /// Extra instructions appended to every launch's prompt, with or without an agent. Layers as
    /// an alias's and an agent's do. Read from a person's own config files only: a package's
    /// `[settings]` never reaches its dependents.
    #[serde(
        default,
        alias = "append-instructions",
        skip_serializing_if = "Option::is_none"
    )]
    pub append_instructions: Option<AppendInstructions>,
}

/// Controls which harnesses receive native agent files and whether every agent is written.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeAgentsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harnesses: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_agent: Option<bool>,
}

/// Agents launched by `meridian spawn` only: no native copy, and `mars agents` marks them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FanoutConfig {
    #[serde(default)]
    pub agents: Vec<String>,
}

/// Meridian-managed settings nested under `[settings.meridian]`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MeridianSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fanout: Option<FanoutConfig>,
}

impl MeridianSettings {
    pub fn is_empty(&self) -> bool {
        self.fanout.is_none()
    }
}

const DEFAULT_MODELS_CACHE_TTL_HOURS: u32 = 24;

impl Settings {
    pub fn models_cache_ttl_hours(&self) -> u32 {
        self.models_cache_ttl_hours
            .unwrap_or(DEFAULT_MODELS_CACHE_TTL_HOURS)
    }

    pub fn model_policies(&self) -> &[ModelPolicyRule] {
        self.model_policies.as_deref().unwrap_or_default()
    }

    /// The network keys a project sets in `[settings]` (or inherits from the user config), each
    /// with whether it restricts: `default_network = "allow"` is a grant.
    pub fn network_keys(&self) -> Vec<(&'static str, bool)> {
        [
            (
                "default-network",
                self.default_network
                    .as_ref()
                    .map(|policy| *policy != crate::network::NetworkPolicy::Allow),
            ),
            (
                "network-allow",
                (!self.network_allow.entries().is_empty()).then_some(true),
            ),
            (
                "network-deny",
                (!self.network_deny.entries().is_empty()).then_some(true),
            ),
        ]
        .into_iter()
        .filter_map(|(key, restricts)| restricts.map(|restricts| (key, restricts)))
        .collect()
    }

    /// Fanout agent list from `[settings.meridian.fanout]`.
    pub fn meridian_fanout_agents(&self) -> &[String] {
        self.meridian
            .fanout
            .as_ref()
            .map(|f| f.agents.as_slice())
            .unwrap_or(&[])
    }
}

impl Config {
    /// One note for each key of a dependency entry that Mars did not read.
    pub fn dependency_unknown_keys(&self) -> Vec<SchemaDiagnostic> {
        [
            ("dependencies", &self.dependencies),
            ("local-dependencies", &self.local_dependencies),
        ]
        .into_iter()
        .flat_map(|(table, dependencies)| {
            dependencies.iter().flat_map(move |(name, entry)| {
                entry.unknown.keys().map(move |key| {
                    let path = vec![
                        PathSegment::Key(table.to_owned()),
                        PathSegment::Key(name.to_string()),
                        PathSegment::Key(key.clone()),
                    ];
                    unknown_field(path, &format!("{table}.{name}"), key)
                })
            })
        })
        .collect()
    }
}

/// A file read: the value, one `Info` for each key Mars did not read, and the Mars its tool
/// rules need.
pub struct Read<T> {
    pub value: T,
    pub unknown_keys: Vec<SchemaDiagnostic>,
    pub floor: Option<keys::Floor>,
}

/// Read a `mars.toml`-shaped file. `Err` is the TOML or serde error as the parser words it.
pub fn read<T: DeserializeOwned>(
    content: &str,
    document: keys::Document,
) -> Result<Read<T>, toml::de::Error> {
    let mut ignored = Vec::new();
    let value = serde_ignored::deserialize(toml::Deserializer::new(content), |at| {
        ignored.push(segments(&at));
    })?;
    // `[package]` and `[plugin]` belong to the package readers, which report their own.
    ignored.retain(|at| {
        !matches!(at.as_slice(), [PathSegment::Key(table), _, ..] if table == "package" || table == "plugin")
    });
    let mut unknown_keys = unknown_notes(ignored, &[]);
    let table = content.parse::<toml::Table>().ok();
    unknown_keys.extend(table.iter().flat_map(crate::retired::config_notes));
    unknown_keys.extend(table.iter().flat_map(cross_family_bool_notes));
    let floor = table.and_then(|table| keys::floor(keys::used(&table, document)));
    Ok(Read {
        value,
        unknown_keys,
        floor,
    })
}

/// One `field.unknown` note for each key a serde pass left unread, `prefix` being where the
/// pass started.
fn unknown_notes(ignored: Vec<Vec<PathSegment>>, prefix: &[PathSegment]) -> Vec<SchemaDiagnostic> {
    let mut notes = Vec::new();
    for at in ignored {
        let mut at: Vec<PathSegment> = prefix.iter().cloned().chain(at).collect();
        let Some(PathSegment::Key(key)) = at.pop() else {
            continue;
        };
        let table = table_name(&at);
        let mut path = at;
        path.push(PathSegment::Key(key.clone()));
        if crate::retired::is_native_agents_key(&path) {
            continue;
        }
        notes.push(unknown_field(path, &table, &key));
    }
    notes
}

/// A table of a `mars.toml` this Mars refused, and why. `path` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigIssue {
    pub path: Vec<PathSegment>,
    pub message: String,
}

/// A `mars.toml` read for its consumer configuration.
pub struct ConsumerRead {
    /// Every table that is valid on its own. A table the file breaks is absent (`models.a` of
    /// `models`, or the whole of `settings`); `package` and the dependency tables come from the
    /// whole-file pass only when it succeeds.
    pub config: Config,
    /// What was refused: a table that failed, `[settings.tools]` with a `*`, a
    /// `min_mars_version` that is not a requirement.
    pub issues: Vec<ConfigIssue>,
    /// The error of the whole-file pass, when it failed. Its text points at the line, and the
    /// CLI, which refuses the project's own file whole, reports it as it always has.
    pub parse_error: Option<toml::de::Error>,
}

/// Read a project's `mars.toml`: the one reading the CLI's `parse_config` and the WASM
/// `read('mars.toml')` share. The whole file is read in one serde pass; when that fails, each
/// table is read apart, so one broken value costs its own table and nothing else.
pub fn read_consumer(content: &str) -> ConsumerRead {
    match read::<Config>(content, keys::Document::Consumer) {
        Ok(read) => {
            let mut config = read.value;
            config.unknown_keys = read.unknown_keys;
            config.unknown_keys.extend(config.dependency_unknown_keys());
            config.unknown_keys.extend(cross_family_warnings(
                config.settings.cross_family.as_deref(),
                &config.agents,
            ));
            config.floor = read.floor;
            let mut issues = settings_refusals(
                Some(&config.settings.tools),
                config.settings.min_mars_version.as_deref(),
                config.settings.cross_family.as_deref(),
            );
            issues.extend(agent_overlay_refusals(&config.agents));
            ConsumerRead {
                config,
                issues,
                parse_error: None,
            }
        }
        Err(error) => {
            let (config, issues) = read_tables(content, &error);
            ConsumerRead {
                config,
                issues,
                parse_error: Some(error),
            }
        }
    }
}

fn key_path(parts: &[&str]) -> Vec<PathSegment> {
    parts
        .iter()
        .map(|part| PathSegment::Key((*part).to_owned()))
        .collect()
}

/// The tables of `content` that are valid alone. `package` and `[plugin]` are the package
/// readers' and the dependency entries are only read for their unknown keys: their refusals are
/// reported where the package and its dependencies are read.
fn read_tables(content: &str, whole: &toml::de::Error) -> (Config, Vec<ConfigIssue>) {
    let mut config = Config::default();
    let Ok(table) = content.parse::<toml::Table>() else {
        let issue = ConfigIssue {
            path: Vec::new(),
            message: whole.to_string(),
        };
        return (config, vec![issue]);
    };
    let mut issues = Vec::new();
    let mut unknown = Vec::new();
    config.floor = keys::floor(keys::used(&table, keys::Document::Consumer));
    config.plugin = table.get("plugin").cloned();
    unknown.extend(crate::retired::config_notes(&table));
    unknown.extend(cross_family_bool_notes(&table));
    if let Some(value) = table.get("settings") {
        let mut disabled_models = Vec::new();
        let settings_without_disabled = match value {
            toml::Value::Table(settings_table) => {
                if let Some(raw_disabled) = settings_table.get("disabled-models") {
                    disabled_models = read_disabled_models(raw_disabled, &mut issues);
                }
                let mut rest = settings_table.clone();
                rest.remove("disabled-models");
                Some(toml::Value::Table(rest))
            }
            _ => None,
        };
        let target = settings_without_disabled.as_ref().unwrap_or(value);
        match read_value::<Settings>(target, key_path(&["settings"]), &mut unknown) {
            Ok(mut settings) => {
                issues.extend(settings_refusals(
                    Some(&settings.tools),
                    settings.min_mars_version.as_deref(),
                    settings.cross_family.as_deref(),
                ));
                settings.disabled_models = disabled_models;
                config.settings = settings;
            }
            Err(issue) => {
                issues.push(issue);
                // Keep valid `disabled-models` entries even when another `[settings]` key fails.
                config.settings.disabled_models = disabled_models;
            }
        }
    }
    config.models = read_entries(&table, "models", &mut unknown, &mut issues);
    config.agents = read_entries(&table, "agents", &mut unknown, &mut issues);
    issues.extend(agent_overlay_refusals(&config.agents));
    config.skills = read_entries(&table, "skills", &mut unknown, &mut issues);
    config.dependencies = read_dependency_entries(&table, "dependencies", &mut unknown);
    config.local_dependencies = read_dependency_entries(&table, "local-dependencies", &mut unknown);
    config.unknown_keys = unknown;
    config.unknown_keys.extend(config.dependency_unknown_keys());
    config.unknown_keys.extend(cross_family_warnings(
        config.settings.cross_family.as_deref(),
        &config.agents,
    ));
    (config, issues)
}

fn read_disabled_models(value: &toml::Value, issues: &mut Vec<ConfigIssue>) -> Vec<DisabledModel> {
    let Some(items) = value.as_array() else {
        issues.push(ConfigIssue {
            path: key_path(&["settings", "disabled-models"]),
            message: "`settings.disabled-models` must be a list of `{ lab }`, `{ provider }`, `{ model }`, or `{ model-glob }` tables".to_owned(),
        });
        return Vec::new();
    };
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item.clone().try_into::<DisabledModel>() {
            Ok(entry) => out.push(entry),
            Err(error) => {
                let mut path = key_path(&["settings", "disabled-models"]);
                path.push(PathSegment::Index(index));
                issues.push(ConfigIssue {
                    path,
                    message: error.to_string().trim_end().to_owned(),
                });
            }
        }
    }
    out
}

/// `value` read alone; `at` is where it stands in the file.
pub(crate) fn read_value<T: DeserializeOwned>(
    value: &toml::Value,
    at: Vec<PathSegment>,
    unknown: &mut Vec<SchemaDiagnostic>,
) -> Result<T, ConfigIssue> {
    let mut ignored = Vec::new();
    match serde_ignored::deserialize(value.clone(), |path| ignored.push(segments(&path))) {
        Ok(read) => {
            unknown.extend(unknown_notes(ignored, &at));
            Ok(read)
        }
        Err(error) => Err(ConfigIssue {
            path: at,
            message: error.to_string().trim_end().to_owned(),
        }),
    }
}

/// The entries of a table of named entries (`[models.<alias>]`), each read alone.
fn read_entries<T: DeserializeOwned>(
    table: &toml::Table,
    key: &str,
    unknown: &mut Vec<SchemaDiagnostic>,
    issues: &mut Vec<ConfigIssue>,
) -> IndexMap<String, T> {
    let mut entries = IndexMap::new();
    match table.get(key) {
        None => {}
        Some(toml::Value::Table(named)) => {
            for (name, value) in named {
                match read_value(value, key_path(&[key, name]), unknown) {
                    Ok(entry) => {
                        entries.insert(name.clone(), entry);
                    }
                    Err(issue) => issues.push(issue),
                }
            }
        }
        Some(_) => issues.push(ConfigIssue {
            path: key_path(&[key]),
            message: format!("`{key}` must be a table"),
        }),
    }
    entries
}

fn read_dependency_entries(
    table: &toml::Table,
    key: &str,
    unknown: &mut Vec<SchemaDiagnostic>,
) -> IndexMap<SourceName, RawEntry> {
    let mut entries = IndexMap::new();
    let Some(toml::Value::Table(named)) = table.get(key) else {
        return entries;
    };
    for (name, value) in named {
        let Ok(source) = toml::Value::String(name.clone()).try_into::<SourceName>() else {
            continue;
        };
        if let Ok(entry) = read_value(value, key_path(&[key, name]), unknown) {
            entries.insert(source, entry);
        }
    }
    entries
}

/// Only the `[models]` table of a manifest: a dependency's other consumer tables belong to its
/// own project, not to its dependents.
pub fn read_models(content: &str) -> Result<IndexMap<String, ModelAlias>, toml::de::Error> {
    #[derive(Deserialize)]
    struct Models {
        #[serde(default)]
        models: IndexMap<String, ModelAlias>,
    }
    toml::from_str::<Models>(content).map(|parsed| parsed.models)
}

/// What an overlay refuses: invalid `models` entries ([`crate::model_policy::list_problems`])
/// and empty `cross-family` category strings.
pub fn agent_overlay_refusals(agents: &IndexMap<String, AgentOverlay>) -> Vec<ConfigIssue> {
    let mut issues = Vec::new();
    for (name, overlay) in agents {
        if let Some(models) = &overlay.models {
            for problem in crate::model_policy::list_problems(models) {
                issues.push(ConfigIssue {
                    path: key_path(&["agents", name, "models"]),
                    message: format!("[agents.{name}] {}", problem.message),
                });
            }
        }
        if let Some(categories) = &overlay.cross_family {
            issues.extend(empty_category_refusals(
                categories,
                &["agents", name],
                &format!("[agents.{name}]"),
            ));
        }
    }
    issues
}

/// One refusal for each empty category string of the `cross-family` in `table`.
fn empty_category_refusals(categories: &[String], table: &[&str], label: &str) -> Vec<ConfigIssue> {
    categories
        .iter()
        .enumerate()
        .filter(|(_, category)| category.trim().is_empty())
        .map(|(index, _)| {
            let mut path = key_path(table);
            path.push(PathSegment::Key("cross-family".to_owned()));
            path.push(PathSegment::Index(index));
            ConfigIssue {
                path,
                message: format!(
                    "{label} `cross-family` entry {} must be a non-empty string",
                    index + 1
                ),
            }
        })
        .collect()
}

/// Warnings for `cross-family = true/false` in `[settings]` or `[agents.<name>]`, which is
/// treated as off rather than failing the file load.
fn cross_family_bool_notes(table: &toml::Table) -> Vec<SchemaDiagnostic> {
    let settings = table
        .get("settings")
        .and_then(toml::Value::as_table)
        .map(|settings| (vec!["settings"], settings));
    let agents = table
        .get("agents")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((vec!["agents", name.as_str()], value.as_table()?)));
    let mut out = Vec::new();
    for (at, fields) in settings.into_iter().chain(agents) {
        for key in ["cross-family", "cross_family"] {
            if let Some(toml::Value::Boolean(_)) = fields.get(key) {
                let dotted = at.join(".");
                let mut path = at.clone();
                path.push(key);
                out.push(SchemaDiagnostic::new(
                    "cross-family.invalid",
                    crate::diagnostic::Severity::Warning,
                    key_path(&path),
                    format!(
                        "`{dotted}.{key}` expects a category or list of categories (known: {}); treating as off",
                        crate::agent::CrossFamilyCategory::VALUES.join(", ")
                    ),
                ));
            }
        }
    }
    out
}

/// Warnings for unknown `cross-family` categories in `[settings]` and the `[agents.<name>]`
/// overlays.
pub fn cross_family_warnings(
    settings: Option<&[String]>,
    agents: &IndexMap<String, AgentOverlay>,
) -> Vec<SchemaDiagnostic> {
    let settings = settings.map(|categories| (vec!["settings"], "settings".to_owned(), categories));
    let agents = agents.iter().filter_map(|(name, overlay)| {
        let categories = overlay.cross_family.as_deref()?;
        Some((
            vec!["agents", name.as_str()],
            format!("agents.{name}"),
            categories,
        ))
    });
    settings
        .into_iter()
        .chain(agents)
        .flat_map(|(mut at, label, categories)| {
            at.push("cross-family");
            crate::agent::cross_family_unknown_diagnostics(categories, &key_path(&at), Some(&label))
        })
        .collect()
}

/// What a file's `[settings]` refuses. `[settings.tools]` takes no `*`: it would turn every agent
/// into an allowlist or sit ahead of every profile's `approval`, which already is the default for
/// calls no rule matches. A `min_mars_version` that is not a requirement is refused because the
/// key's job is to stop an older Mars (see [`parse_min_mars_version`]).
pub fn settings_refusals(
    tools: Option<&ToolRuleMap>,
    min_mars_version: Option<&str>,
    cross_family: Option<&[String]>,
) -> Vec<ConfigIssue> {
    let tools = tools
        .and_then(|tools| {
            tools.wildcard_refusal(
                "[settings.tools]",
                "`approval` is the default for calls no rule matches",
            )
        })
        .map(|message| ConfigIssue {
            path: key_path(&["settings", "tools"]),
            message,
        });
    let min = min_mars_version
        .and_then(|raw| parse_min_mars_version(raw).err())
        .map(|message| ConfigIssue {
            path: key_path(&["settings", "min_mars_version"]),
            message,
        });
    let cross_family = cross_family
        .map(|categories| empty_category_refusals(categories, &["settings"], "[settings]"))
        .unwrap_or_default();
    tools.into_iter().chain(min).chain(cross_family).collect()
}

/// The first Mars that reads a `mars.lock` of versions only and the paths that work on every machine.
pub const PORTABLE_SINCE: semver::Version = semver::Version::new(0, 57, 0);

/// A project's `min_mars_version`, read as `requires-mars` is: a bare version means that version
/// or newer, and a range is accepted. One that does not parse would let an older Mars through
/// the one key whose job is to stop it, so the file does not load.
pub fn parse_min_mars_version(raw: &str) -> Result<semver::VersionReq, String> {
    crate::package::parse_requirement(raw).map_err(|error| {
        format!("`min_mars_version = \"{raw}\"` is not a version requirement: {error}")
    })
}

fn segments(at: &IgnoredPath<'_>) -> Vec<PathSegment> {
    match at {
        IgnoredPath::Root => Vec::new(),
        IgnoredPath::Seq { parent, index } => {
            let mut out = segments(parent);
            out.push(PathSegment::Index(*index));
            out
        }
        IgnoredPath::Map { parent, key } => {
            let mut out = segments(parent);
            out.push(PathSegment::Key(key.clone()));
            out
        }
        IgnoredPath::Some { parent }
        | IgnoredPath::NewtypeStruct { parent }
        | IgnoredPath::NewtypeVariant { parent } => segments(parent),
    }
}

/// `agents.a.model-policies[0]`: the dotted table, with list positions in brackets.
fn table_name(at: &[PathSegment]) -> String {
    let mut name = String::new();
    for segment in at {
        match segment {
            PathSegment::Key(key) => {
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(key);
            }
            PathSegment::Index(index) => name.push_str(&format!("[{index}]")),
        }
    }
    name
}
