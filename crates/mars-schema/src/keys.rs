//! The keys a Mars release gates: a file that uses one needs a floor at or above the release that
//! first read it. This lists keys Mars reads today and when they arrived, nothing about keys it
//! no longer reads. A file's version floor is [`floor`] over the keys [`used`] finds in it, plus
//! the uses a caller derives from other files (a hook, a profile's tool rule).

use std::fmt;

/// Where a gated key appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Agent frontmatter.
    AgentProfile,
    /// Skill frontmatter.
    SkillProfile,
    /// `[package]` in `mars.toml`.
    Package,
    /// A top-level table of a package's `mars.toml`, such as `[plugin]`.
    Manifest,
    /// `hook.toml`.
    HookToml,
    /// `[settings]` in `mars.toml`, `mars.local.toml` and the user config.
    Settings,
    /// `[settings]` in `mars.local.toml` alone, where a key can mean more than in `mars.toml`.
    LocalSettings,
    /// An entry of `[settings] disabled-models`.
    DisabledModelsEntry,
    /// `[agents.<name>]` in the consumer config files.
    AgentOverlay,
    /// `[models.<alias>]` in `mars.toml`.
    ModelAlias,
    /// An entry table of an `[agents.<name>]` `models` line.
    ModelsEntry,
    /// A `model-policies` rule's `override` table (in a profile, overlay, or `[settings]`).
    PolicyOverride,
}

/// A Mars release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Release(pub u64, pub u64, pub u64);

impl fmt::Display for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

impl Release {
    pub fn version(self) -> semver::Version {
        semver::Version::new(self.0, self.1, self.2)
    }
}

/// When a file that writes a gated key needs the row's `since`.
#[derive(Debug, Clone, Copy)]
pub enum Gate {
    /// The key's presence: an older Mars misreads how the package reads (`schema`, `plugin`).
    Present,
    /// The key holds tool rules, and the rule's action decides: an older Mars that drops the rule
    /// must not meet a restricting one (`deny`, `ask`), while an `allow` loses only a grant. The
    /// function takes the rule's key and its action.
    Rules(fn(&str, &str) -> bool),
    /// The key's value decides: an older Mars refuses a value it doesn't know and fails the
    /// whole sync, so a file that writes a new value needs the row's `since`.
    Value(fn(&str) -> bool),
}

/// A key a Mars release gates: a file that uses it needs a floor at or above `since`.
#[derive(Debug, Clone, Copy)]
pub struct Gated {
    pub key: &'static str,
    pub surfaces: &'static [Surface],
    /// The first Mars release that reads the key. Mars before it ignores the key or misreads
    /// it; the row's comment says which.
    pub since: Release,
    pub gate: Gate,
}

use crate::agent::EffortRequest;
use crate::mcp::{McpSegment, underscored};
use crate::tool_names::{parse_mars_tool_name, split_tool_name};
use Surface::*;

fn denies_or_asks(_: &str, action: &str) -> bool {
    matches!(action, "deny" | "ask")
}

fn defers(_: &str, action: &str) -> bool {
    action == "defer"
}

fn loads_or_defers_mcp(key: &str, action: &str) -> bool {
    let names_mcp = || parse_mars_tool_name(key).is_ok_and(|name| name.capability.names_mcp());
    action == "load" || action == "defer" && names_mcp()
}

fn restricts_by_partial_mcp_name(key: &str, action: &str) -> bool {
    let partial = |segment: &McpSegment| matches!(segment, McpSegment::Pattern(_));
    denies_or_asks(key, action)
        && parse_mars_tool_name(key)
            .ok()
            .and_then(|name| name.capability.mcp_ref())
            .is_some_and(|mcp| partial(&mcp.server) || partial(&mcp.tool))
}

/// A rule on an MCP call's parameter, or a name written with characters Mars turns into `_`.
fn restricts_by_mcp_parameter_or_renamed(key: &str, action: &str) -> bool {
    let renamed = |name: &str| underscored(name.trim()) != name.trim();
    let any_renamed = || match split_tool_name(key) {
        (token, "") => renamed(token),
        (_, names) => names.trim_matches(['(', ')']).split('/').any(renamed),
    };
    denies_or_asks(key, action)
        && parse_mars_tool_name(key).is_ok_and(|name| {
            name.capability.names_mcp() && (name.pattern.is_some() || any_renamed())
        })
}

/// Effort requests Mars before 0.35.0 refuses. `null` is YAML's spelling of `auto`.
fn new_effort_request(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "minimal" | "auto" | "null"
    )
}

/// `default_effort` spellings Mars before 0.35.0 refuses: it matched `low`, `medium`, `high`,
/// `xhigh`, `max` and `auto` exactly, in lowercase. Mars now reads any case and the new levels.
fn new_default_effort(value: &str) -> bool {
    !matches!(value, "low" | "medium" | "high" | "xhigh" | "max" | "auto")
        && EffortRequest::parse(value).is_some()
}

/// For a key every value of which is new, where the message should quote the value.
fn any_value(_: &str) -> bool {
    true
}

/// The first Mars that honours `min_mars_version`. A floor at or below it protects nothing a
/// `min_mars_version` line could: Mars before it ignores the line.
pub const MIN_MARS_VERSION_SINCE: Release = Release(0, 30, 0);

/// Keys a Mars release gates; the comment on each says what an older Mars does with it. A key can
/// have several rows, each gating other values of it.
pub static GATED: &[Gated] = &[
    // Mars before 0.20.0 reads a `schema = 1` package as pre-v1 and drops what it cannot place.
    Gated {
        key: "schema",
        surfaces: &[Package],
        since: Release(0, 20, 0),
        gate: Gate::Present,
    },
    // Mars before 0.20.0 fails `skill__provider` refs with `skill not found`.
    Gated {
        key: "uses-providers",
        surfaces: &[Package],
        since: Release(0, 20, 0),
        gate: Gate::Present,
    },
    // Mars before 0.19.0 drops `[plugin]` when `mars version` rewrites the manifest.
    Gated {
        key: "plugin",
        surfaces: &[Manifest],
        since: Release(0, 19, 0),
        gate: Gate::Present,
    },
    // Mars before 0.25.0 rejects `[hooks]` and fails the whole sync.
    Gated {
        key: "hooks",
        surfaces: &[HookToml],
        since: Release(0, 25, 0),
        gate: Gate::Present,
    },
    // Tool rule tables. Mars before 0.29.0 ignores them without a word; 0.29.x reads `deny`
    // under the older precedence, where a narrower allow can beat it, and fails on `allow` or
    // `ask`; 0.30.0 is the first where the strictest rule wins. `allow` is not a restriction:
    // a Mars that drops one loses a grant only.
    Gated {
        key: "tools",
        surfaces: &[Package, Settings, AgentOverlay, AgentProfile],
        since: Release(0, 30, 0),
        gate: Gate::Rules(denies_or_asks),
    },
    // `defer` in a tool rule table. Mars before 0.56.1 refuses the value: the Agent is invalid, and
    // a `mars.toml` that uses it fails to load.
    Gated {
        key: "tools",
        surfaces: &[Package, Settings, AgentOverlay, AgentProfile],
        since: Release(0, 56, 1),
        gate: Gate::Rules(defers),
    },
    // `load`, and `defer` on an MCP server or tool. Mars before 0.56.8 refuses the rule, as above.
    Gated {
        key: "tools",
        surfaces: &[Package, Settings, AgentOverlay, AgentProfile],
        since: Release(0, 56, 8),
        gate: Gate::Rules(loads_or_defers_mcp),
    },
    // A `deny` or `ask` on part of an MCP name (`mcp(github/delete_*)`). Mars before 0.56.11 reads
    // the `*` as a character of the name: Meridian Flow is given no name for the rule, and Claude
    // agent files get one Claude ignores, with nothing reported.
    Gated {
        key: "tools",
        surfaces: &[Package, Settings, AgentOverlay, AgentProfile],
        since: Release(0, 56, 11),
        gate: Gate::Rules(restricts_by_partial_mcp_name),
    },
    // A `deny` or `ask` on an MCP call's parameter (`mcp(github/create_issue(repo:x))`): Mars before
    // 0.56.11 reads it as a tool's name, so nothing applies it and nothing says so, and 0.56.11 refuses
    // it. On a name with a character Mars turns into `_` (`mcp(claude.ai Gmail)`): Mars before 0.56.13
    // writes the name as typed, which Claude Code ignores.
    Gated {
        key: "tools",
        surfaces: &[Package, Settings, AgentOverlay, AgentProfile],
        since: Release(0, 56, 13),
        gate: Gate::Rules(restricts_by_mcp_parameter_or_renamed),
    },
    // Mars before 0.39.0 reads a local `targets` as the whole list, not an addition to the
    // project's, and under its advised `--force` rewrites the shared lock to match.
    Gated {
        key: "targets",
        surfaces: &[LocalSettings],
        since: Release(0, 39, 0),
        gate: Gate::Present,
    },
    // An Agent's `effort`, an overlay's `effort` and a model policy's `override.effort`. Mars
    // before 0.35.0 refuses `minimal`, `auto` and `null` and fails the whole sync.
    Gated {
        key: "effort",
        surfaces: &[AgentProfile, AgentOverlay, Settings, PolicyOverride],
        since: Release(0, 35, 0),
        gate: Gate::Value(new_effort_request),
    },
    // An agent's `models` list, in a profile and in an overlay. Mars before 0.42.0 ignores the key
    // and, for a profile with no `model`, runs the harness's own default.
    Gated {
        key: "models",
        surfaces: &[AgentProfile, AgentOverlay],
        since: Release(0, 42, 0),
        gate: Gate::Present,
    },
    // An overlay's `cross-family`, in both spellings Mars reads. Mars before 0.46.0 ignores the
    // key, so the profile's `cross-family` decides: `[]` would not turn it off, nor `"lab"` on.
    Gated {
        key: "cross-family",
        surfaces: &[AgentOverlay],
        since: Release(0, 46, 0),
        gate: Gate::Present,
    },
    Gated {
        key: "cross_family",
        surfaces: &[AgentOverlay],
        since: Release(0, 46, 0),
        gate: Gate::Present,
    },
    // `[settings] cross-family`, in both spellings. Mars before 0.46.1 ignores it (a note only in
    // the user config), so each agent keeps its profile's or overlay's `cross-family`.
    Gated {
        key: "cross-family",
        surfaces: &[Settings],
        since: Release(0, 46, 1),
        gate: Gate::Present,
    },
    Gated {
        key: "cross_family",
        surfaces: &[Settings],
        since: Release(0, 46, 1),
        gate: Gate::Present,
    },
    // `[settings.native_agents]` (and its kebab-case alias). Mars 0.49 and earlier ignore the
    // table as `field.unknown`, so under Meridian Claude native copies disappear and outside
    // Meridian every agent is written to every configured harness.
    Gated {
        key: "native_agents",
        surfaces: &[Settings],
        since: Release(0, 50, 0),
        gate: Gate::Present,
    },
    Gated {
        key: "native-agents",
        surfaces: &[Settings],
        since: Release(0, 50, 0),
        gate: Gate::Present,
    },
    // `[settings] disabled-models`. Mars before 0.52.0 ignores it as `field.unknown`, so models
    // the file disabled would still run.
    Gated {
        key: "disabled-models",
        surfaces: &[Settings],
        since: Release(0, 52, 0),
        gate: Gate::Present,
    },
    // A `disabled-models` entry's `model`. Mars 0.52.0 refuses the entry and fails the command;
    // Mars before 0.52.0 ignores the whole list.
    Gated {
        key: "model",
        surfaces: &[DisabledModelsEntry],
        since: Release(0, 52, 1),
        gate: Gate::Value(any_value),
    },
    // A `models` entry's `drop`. Mars 0.42.0 to 0.45.3 ignores the key and adds the model to the
    // list where the entry stands, as the default when it is the line's first.
    Gated {
        key: "drop",
        surfaces: &[ModelsEntry],
        since: Release(0, 45, 4),
        gate: Gate::Present,
    },
    // A model alias's `default_effort`. Mars before 0.35.0 refuses `none` and `minimal`.
    Gated {
        key: "default_effort",
        surfaces: &[ModelAlias],
        since: Release(0, 35, 0),
        gate: Gate::Value(new_default_effort),
    },
    // A model alias's `note`. Mars before 0.42.0 refuses the unknown key and fails the whole sync.
    Gated {
        key: "note",
        surfaces: &[ModelAlias],
        since: Release(0, 42, 0),
        gate: Gate::Present,
    },
    // A `[models.<alias>]` with no routing field (it only adds to the layer below). Mars before
    // 0.42.0 refuses it as "must have either 'model' or 'match'". `scan_aliases` reports it.
    Gated {
        key: ROUTING_LESS,
        surfaces: &[ModelAlias],
        since: Release(0, 42, 0),
        gate: Gate::Present,
    },
    // `[package.agents.<name>]`. Mars before 0.55.9 ignores the table, so the package's skills and
    // instructions for another package's agents are missing.
    Gated {
        key: "agents",
        surfaces: &[Package],
        since: Release(0, 55, 9),
        gate: Gate::Present,
    },
    // `[package.primary]`. Mars before 0.56.2 ignores the table, so the package supplies no
    // default agent.
    Gated {
        key: "primary",
        surfaces: &[Package],
        since: Release(0, 56, 2),
        gate: Gate::Present,
    },
    // `[package] primary-agent`. Mars before 0.55.13 ignores the key, so `mars add --json` names no
    // primary agent and the user gets no default.
    Gated {
        key: "primary-agent",
        surfaces: &[Package],
        since: Release(0, 55, 13),
        gate: Gate::Present,
    },
    // `[agents.<name>.skills]`. Mars before 0.55.9 ignores the table, so the agent keeps its
    // profile's skills.
    Gated {
        key: "skills",
        surfaces: &[AgentOverlay],
        since: Release(0, 55, 9),
        gate: Gate::Present,
    },
    // `[agents.<name>] subagents`. Mars before 0.55.12 ignores the key, so the agent keeps its
    // profile's list: one `[]` takes away stays, and one the file adds is missing.
    Gated {
        key: "subagents",
        surfaces: &[AgentOverlay],
        since: Release(0, 55, 12),
        gate: Gate::Present,
    },
    // A skill's `skills` and `subagents`. Mars before 0.56.14 ignores both: it installs a companion
    // only if something else names it, and nobody is told to load it.
    Gated {
        key: "skills",
        surfaces: &[SkillProfile],
        since: Release(0, 56, 14),
        gate: Gate::Present,
    },
    Gated {
        key: "subagents",
        surfaces: &[SkillProfile],
        since: Release(0, 56, 14),
        gate: Gate::Present,
    },
    // `append_instructions` / `append-instructions` in `[settings]`, on a model alias, an agent
    // overlay, a `models` entry, or a `model-policies` override. Mars before 0.52.0 ignores the key
    // in settings, on aliases, overlays, and `models` entries and rejects unknown `override` keys.
    Gated {
        key: "append_instructions",
        surfaces: &[
            Settings,
            ModelAlias,
            AgentOverlay,
            ModelsEntry,
            PolicyOverride,
        ],
        since: Release(0, 52, 0),
        gate: Gate::Present,
    },
    Gated {
        key: "append-instructions",
        surfaces: &[
            Settings,
            ModelAlias,
            AgentOverlay,
            ModelsEntry,
            PolicyOverride,
        ],
        since: Release(0, 52, 0),
        gate: Gate::Present,
    },
];

/// The marker `scan_aliases` reports for a `[models.<alias>]` with no routing field.
const ROUTING_LESS: &str = "routing-less";

/// What a file writes under a gated key, as far as a [`Gate`] can depend on it.
pub enum Written {
    /// Only the key's presence matters.
    Present,
    Value(String),
    Rule {
        tool: String,
        action: String,
    },
}

impl Gate {
    fn holds(self, written: &Written) -> bool {
        match (self, written) {
            (Gate::Present, _) => true,
            (Gate::Value(holds), Written::Value(value)) => holds(value),
            (Gate::Rules(holds), Written::Rule { tool, action }) => holds(tool, action),
            (Gate::Value(_) | Gate::Rules(_), _) => false,
        }
    }
}

/// A key a file uses, as [`floor`] reads it.
pub struct Used {
    pub surface: Surface,
    pub key: String,
    pub written: Written,
    /// Where the file uses it, for the message: "`[package.tools]` `bash` = \"deny\"".
    pub at: String,
}

impl Used {
    /// A portable hook in a `hook.toml`, which an older Mars rejects.
    pub fn hook(name: &str) -> Self {
        Self {
            surface: HookToml,
            key: "hooks".into(),
            written: Written::Present,
            at: format!("hook `{name}` using `[hooks]`"),
        }
    }

    /// An effort an Agent's frontmatter writes, as written, named by `label` (`effort`, or a
    /// model policy's override): `null` is YAML null, anything else the text of a string.
    pub fn profile_effort(agent: &str, label: &str, written: Option<&str>) -> Self {
        let (value, shown) = match written {
            Some(text) => (text, format!("\"{text}\"")),
            None => ("null", "null".to_string()),
        };
        Self {
            surface: AgentProfile,
            key: "effort".into(),
            written: Written::Value(value.into()),
            at: format!("agent `{agent}` {label} = {shown}"),
        }
    }

    /// An agent's frontmatter `models` list.
    pub fn profile_models(agent: &str) -> Self {
        Self {
            surface: AgentProfile,
            key: "models".into(),
            written: Written::Present,
            at: format!("agent `{agent}` `models`"),
        }
    }

    /// `append-instructions` / `append_instructions` in an agent's `models` entry or `model-policies` override.
    pub fn profile_append_instructions(agent: &str, label: &str) -> Self {
        Self {
            surface: PolicyOverride,
            key: "append-instructions".into(),
            written: Written::Present,
            at: format!("agent `{agent}` `{label}`"),
        }
    }

    /// `key` (`skills` or `subagents`) in a skill's frontmatter.
    pub fn skill_companions(skill: &str, key: &str) -> Self {
        Self {
            surface: SkillProfile,
            key: key.into(),
            written: Written::Present,
            at: format!("skill `{skill}` `{key}`"),
        }
    }

    /// A tool rule in an agent's frontmatter `tools`.
    pub fn profile_rule(agent: &str, rule: &str, action: &str) -> Self {
        Self {
            surface: AgentProfile,
            key: "tools".into(),
            written: Written::Rule {
                tool: rule.into(),
                action: action.into(),
            },
            at: format!("agent `{agent}` `tools` `{rule}` = \"{action}\""),
        }
    }
}

/// Which file [`used`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Document {
    /// A package's `mars.toml`.
    Package,
    /// `mars.toml` or the user `config.toml` as a project's configuration.
    Consumer,
    /// `mars.local.toml`: a consumer file with the keys only it gates.
    Local,
}

/// The gated keys `document` uses: every key of a table that has a gated row on that table's
/// surface, and for a key that holds rules, each rule.
pub fn used(document: &toml::Table, kind: Document) -> Vec<Used> {
    let mut used = Vec::new();
    let mut scan = |surface: Surface, label: String, table: &toml::Table| {
        let rows = GATED.iter().enumerate().filter(|(index, row)| {
            // One use per key: `floor` reads every row of it.
            let named = |earlier: &Gated| earlier.key == row.key && on(earlier.surfaces, surface);
            on(row.surfaces, surface) && !GATED[..*index].iter().any(named)
        });
        for (_, row) in rows {
            let Some(value) = table.get(row.key) else {
                continue;
            };
            match (row.gate, value) {
                (Gate::Rules(_), toml::Value::Table(rules)) => {
                    let table = if label.is_empty() {
                        row.key.to_string()
                    } else {
                        format!("{label}.{}", row.key)
                    };
                    for (name, action) in rules {
                        let Some(action) = action.as_str() else {
                            continue;
                        };
                        used.push(Used {
                            surface,
                            key: row.key.into(),
                            written: Written::Rule {
                                tool: name.clone(),
                                action: action.into(),
                            },
                            at: format!("`[{table}]` `{name}` = \"{action}\""),
                        });
                    }
                }
                (Gate::Rules(_), _) => {}
                (Gate::Value(_), toml::Value::String(text)) => used.push(Used {
                    surface,
                    key: row.key.into(),
                    written: Written::Value(text.clone()),
                    at: if label.is_empty() {
                        format!("`{} = \"{text}\"`", row.key)
                    } else {
                        format!("`[{label}]` `{} = \"{text}\"`", row.key)
                    },
                }),
                (Gate::Value(_), _) => {}
                (Gate::Present, _) if row.key == ROUTING_LESS => used.push(Used {
                    surface,
                    key: row.key.into(),
                    written: Written::Present,
                    at: format!("`[{label}]` with no `model` or `match`"),
                }),
                (Gate::Present, value) => used.push(Used {
                    surface,
                    key: row.key.into(),
                    written: Written::Present,
                    at: match value {
                        toml::Value::Table(_) if label.is_empty() => format!("`[{}]`", row.key),
                        toml::Value::Table(_) => format!("`[{label}.{}]`", row.key),
                        toml::Value::Integer(_) | toml::Value::Boolean(_) => {
                            format!("`{} = {value}`", row.key)
                        }
                        _ => format!("`{}`", row.key),
                    },
                }),
            }
        }
    };
    match kind {
        Document::Package => {
            scan(Manifest, String::new(), document);
            if let Some(package) = document.get("package").and_then(toml::Value::as_table) {
                scan(Package, "package".into(), package);
            }
            scan_aliases(document, &mut scan);
        }
        Document::Consumer | Document::Local => {
            if let Some(settings) = document.get("settings").and_then(toml::Value::as_table) {
                scan(Settings, "settings".into(), settings);
                let disabled = settings
                    .get("disabled-models")
                    .and_then(toml::Value::as_array);
                for entry in disabled
                    .into_iter()
                    .flatten()
                    .filter_map(toml::Value::as_table)
                {
                    scan(
                        DisabledModelsEntry,
                        "settings.disabled-models".into(),
                        entry,
                    );
                }
                if kind == Document::Local {
                    scan(LocalSettings, "settings".into(), settings);
                }
            }
            let agents = document.get("agents").and_then(toml::Value::as_table);
            for (name, agent) in agents.into_iter().flatten() {
                if let Some(agent) = agent.as_table() {
                    scan(AgentOverlay, format!("agents.{name}"), agent);
                    scan_policies(&format!("agents.{name}"), agent, &mut scan);
                    let models = agent.get("models").and_then(toml::Value::as_array);
                    for (index, entry) in models.into_iter().flatten().enumerate() {
                        if let Some(entry) = entry.as_table() {
                            scan(ModelsEntry, format!("agents.{name}.models[{index}]"), entry);
                        }
                    }
                }
            }
            if let Some(settings) = document.get("settings").and_then(toml::Value::as_table) {
                scan_policies("settings", settings, &mut scan);
            }
            scan_aliases(document, &mut scan);
        }
    }
    used
}

/// The Mars a file needs, and what in it asks for that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Floor {
    pub since: Release,
    pub at: String,
}

impl Floor {
    /// The requirement that states it: `>=0.30.0`.
    pub fn requirement(&self) -> String {
        format!(">={}", self.since)
    }
}

/// The highest `since` among the keys used whose row says an older Mars would misread them.
/// The first of equal ones names the floor.
pub fn floor(used: impl IntoIterator<Item = Used>) -> Option<Floor> {
    let mut floor: Option<Floor> = None;
    for used in used {
        let since = GATED
            .iter()
            .filter(|row| row.key == used.key && on(row.surfaces, used.surface))
            .filter(|row| row.gate.holds(&used.written))
            .map(|row| row.since)
            .max();
        if let Some(since) = since
            && floor.as_ref().is_none_or(|floor| since > floor.since)
        {
            floor = Some(Floor { since, at: used.at });
        }
    }
    floor
}

/// Each `[models.<alias>]` table.
fn scan_aliases(document: &toml::Table, scan: &mut impl FnMut(Surface, String, &toml::Table)) {
    let aliases = document.get("models").and_then(toml::Value::as_table);
    for (name, alias) in aliases.into_iter().flatten() {
        if let Some(alias) = alias.as_table() {
            let label = format!("models.{name}");
            scan(ModelAlias, label.clone(), alias);
            let routes = ["model", "match", "exclude", "provider", "harness"]
                .iter()
                .any(|key| alias.contains_key(*key));
            if !routes {
                let mut marker = toml::Table::new();
                marker.insert(ROUTING_LESS.into(), ROUTING_LESS.into());
                scan(ModelAlias, label, &marker);
            }
        }
    }
}

/// The `override` table of each `model-policies` rule in `table`.
fn scan_policies(
    label: &str,
    table: &toml::Table,
    scan: &mut impl FnMut(Surface, String, &toml::Table),
) {
    let rules = table.get("model-policies").and_then(toml::Value::as_array);
    for (index, rule) in rules.into_iter().flatten().enumerate() {
        if let Some(overrides) = rule.get("override").and_then(toml::Value::as_table) {
            scan(
                PolicyOverride,
                format!("{label}.model-policies[{index}].override"),
                overrides,
            );
        }
    }
}

fn on(surfaces: &[Surface], surface: Surface) -> bool {
    surfaces.contains(&surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deferred_tool_needs_a_newer_mars_than_the_rest_of_its_table() {
        let floor_of = |toml: &str, kind| {
            floor(used(&toml.parse().unwrap(), kind)).map(|floor| (floor.since, floor.at))
        };
        let defer = Release(0, 56, 1);
        assert_eq!(
            floor_of(
                "[package.tools]\nbash = 'deny'\nedit = 'defer'\n",
                Document::Package
            ),
            Some((defer, "`[package.tools]` `edit` = \"defer\"".into()))
        );
        for table in ["settings.tools", "agents.a.tools"] {
            let (since, _) =
                floor_of(&format!("[{table}]\nedit = 'defer'\n"), Document::Consumer).unwrap();
            assert_eq!(since, defer, "{table}");
        }
        let (since, _) = floor_of("[settings.tools]\nbash = 'deny'\n", Document::Consumer).unwrap();
        assert_eq!(since, Release(0, 30, 0));
        assert_eq!(
            floor([Used::profile_rule("a", "edit", "defer")])
                .unwrap()
                .since,
            defer
        );
        assert!(floor([Used::profile_rule("a", "edit", "allow")]).is_none());
    }
}
