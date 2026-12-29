//! Keys and target directories Mars moved off, each with the page that says how to fix it. A
//! reader that meets a key warns once (`field.retired`) and does not read it. Delete this module and every key here
//! falls back to the ordinary `field.unknown`.

use crate::diagnostic::{PathSegment, SchemaDiagnostic, Severity, doc_ref};
use crate::tool_policy::DISALLOWED_SPELLINGS;

/// The table a retired key sat in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Agent,
    Skill,
    Package,
    /// A name under `harness-overrides`.
    Namespace,
}

/// (scope, key, the heading on `retired-keys.md`). The tool-policy keys are not listed: they come
/// from [`heading`], which reads the spellings the translators already name.
const RETIRED: &[(Scope, &str, &str)] = &[
    (Scope::Agent, "mcp-tools", "Agent MCP tools"),
    (
        Scope::Agent,
        "model_invocable",
        "Agent underscore spellings",
    ),
    (Scope::Agent, "user_invocable", "Agent underscore spellings"),
    (Scope::Agent, "network_allow", "Agent underscore spellings"),
    (Scope::Agent, "network_deny", "Agent underscore spellings"),
    (Scope::Agent, "permission", "Agent host keys"),
    (Scope::Agent, "resident-rearm-budget", "Agent host keys"),
    (Scope::Agent, "meridian-capabilities", "Agent host keys"),
    (Scope::Agent, "fanout", "Agent fanout"),
    (Scope::Agent, "autocompact", "Agent autocompact"),
    (Scope::Agent, "autocompact_pct", "Agent autocompact"),
    (Scope::Skill, "type", "Skill type and when_to_use"),
    (Scope::Skill, "when_to_use", "Skill type and when_to_use"),
    (
        Scope::Skill,
        "model_invocable",
        "Agent underscore spellings",
    ),
    (Scope::Skill, "user_invocable", "Agent underscore spellings"),
    (Scope::Skill, "disable-model-invocation", "Skill invocation"),
    (Scope::Skill, "invocation", "Skill invocation"),
    (
        Scope::Skill,
        "allow_implicit_invocation",
        "Skill invocation",
    ),
    (Scope::Package, "visibility", "Package visibility"),
    (Scope::Namespace, "flow", "Host namespaces"),
    (Scope::Namespace, "meridian", "Host namespaces"),
    (Scope::Namespace, "Cursor", "Cursor"),
];

/// A target directory Mars no longer writes. Sync leaves it and what it recorded there alone;
/// `mars unlink` removes what the lock records, which for the config files below is the
/// entries Mars added, not the files.
pub struct RetiredTarget {
    pub dir: &'static str,
    /// The heading on `retired-keys.md`.
    pub heading: &'static str,
    /// The JSON file, from the project root, that held MCP servers, and the object in it.
    pub mcp_path: &'static str,
    pub mcp_section: &'static str,
    /// The file under `dir` that held hook entries, under a `hooks` object.
    pub hook_file: &'static str,
    /// Keys Mars wrote beside `hooks`; a file holding only these is empty and `mars unlink`
    /// deletes it.
    pub hook_file_keys: &'static [&'static str],
    /// The marketplace file and its directory, from the package root, that a plugin build
    /// generated. A sentinel an older Mars wrote still records them; a rebuild deletes them.
    pub plugin_root_file: &'static str,
    pub plugin_catalog_directory: &'static str,
}

pub const RETIRED_TARGETS: &[RetiredTarget] = &[RetiredTarget {
    dir: ".cursor",
    heading: "Cursor",
    mcp_path: ".cursor/mcp.json",
    mcp_section: "mcpServers",
    hook_file: "hooks.json",
    hook_file_keys: &["version"],
    plugin_root_file: ".cursor-plugin/marketplace.json",
    plugin_catalog_directory: ".cursor-plugin",
}];

/// The retired target `name` (`cursor`, `.Cursor`) names, if any.
pub fn retired_target(name: &str) -> Option<&'static RetiredTarget> {
    let name = name
        .trim()
        .trim_end_matches(['/', '\\'])
        .to_ascii_lowercase();
    let dir = if name.starts_with('.') {
        name
    } else {
        format!(".{name}")
    };
    RETIRED_TARGETS.iter().find(|target| target.dir == dir)
}

/// Where `retired-keys.md` says what became of the key under `heading`.
fn retired_keys(heading: &str) -> String {
    doc_ref("config/retired-keys.md", heading)
}

/// The warning for a harness name at `path` when `name` is a harness Mars retired; naming it
/// has no effect.
pub(crate) fn harness_diagnostic(name: &str, path: Vec<PathSegment>) -> Option<SchemaDiagnostic> {
    let retired = retired_target(name)?;
    let at = path
        .iter()
        .filter_map(|segment| match segment {
            PathSegment::Key(key) => Some(key.as_str()),
            PathSegment::Index(_) => None,
        })
        .collect::<Vec<_>>()
        .join(".");
    Some(SchemaDiagnostic::new(
        "field.retired",
        Severity::Warning,
        path,
        format!(
            "`{at}` names `{}`, a harness Mars no longer supports, so naming it has no effect; remove it: {}",
            name.trim(),
            retired_keys(retired.heading)
        ),
    ))
}

/// The warnings a config file earns for what Mars retired: `settings.managed_root`, the keys
/// `[settings.native_agents]` replaced, and a retired harness named in `settings.default_harness`, `settings.harness_order` or a
/// `[models.<alias>] harness`. The one place the CLI and the WASM reader find them.
pub(crate) fn config_notes(table: &toml::Table) -> Vec<SchemaDiagnostic> {
    let key = |part: &str| PathSegment::Key(part.to_owned());
    let settings = table.get("settings").and_then(toml::Value::as_table);
    let mut diagnostics: Vec<SchemaDiagnostic> = managed_root_note(
        settings
            .and_then(|settings| settings.get("managed_root"))
            .and_then(toml::Value::as_str),
    )
    .into_iter()
    .collect();
    diagnostics.extend(settings.and_then(native_agents_note));
    let mut check = |value: Option<&toml::Value>, path: Vec<PathSegment>| {
        if let Some(name) = value.and_then(toml::Value::as_str) {
            diagnostics.extend(harness_diagnostic(name, path));
        }
    };
    check(
        settings.and_then(|settings| settings.get("default_harness")),
        vec![key("settings"), key("default_harness")],
    );
    let order = settings
        .and_then(|settings| settings.get("harness_order"))
        .and_then(toml::Value::as_array);
    for (index, name) in order.into_iter().flatten().enumerate() {
        check(
            Some(name),
            vec![
                key("settings"),
                key("harness_order"),
                PathSegment::Index(index),
            ],
        );
    }
    diagnostics.extend(model_harness_diagnostics(table));
    diagnostics
}

/// The warnings for a retired harness a `[models.<alias>] harness` names: the one place a
/// dependent reads a package's harness choice.
pub fn model_harness_diagnostics(table: &toml::Table) -> Vec<SchemaDiagnostic> {
    table
        .get("models")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter_map(|(alias, entry)| {
            let name = entry.get("harness")?.as_str()?;
            let path = ["models", alias, "harness"]
                .map(|part| PathSegment::Key(part.to_owned()))
                .to_vec();
            harness_diagnostic(name, path)
        })
        .collect()
}

impl RetiredTarget {
    /// What a project that links this target is told; `unlink` is the command that removes it.
    pub fn message(&self, unlink: &str) -> String {
        format!(
            "`{}` is a target Mars no longer writes: nothing is synced to it. Run `{unlink}` to remove what earlier syncs installed there: {}",
            self.dir,
            retired_keys(self.heading)
        )
    }
}

/// The `field.retired` note for a file's `managed_root`, which Mars no longer reads. It is built
/// from the file alone, so the CLI and the WASM reader say the same thing.
fn managed_root_note(managed_root: Option<&str>) -> Option<SchemaDiagnostic> {
    let managed_root = managed_root?;
    Some(SchemaDiagnostic::new(
        "field.retired",
        Severity::Warning,
        vec![
            PathSegment::Key("settings".to_owned()),
            PathSegment::Key("managed_root".to_owned()),
        ],
        format!(
            "`settings.managed_root` is a key Mars no longer reads, so it has no effect, and a sync removes what Mars installed in `{managed_root}` unless `targets` names it. To keep `{managed_root}`, write `targets = [\"{managed_root}\"]` under `[settings]` (`mars link {managed_root}` writes it and installs again) and delete `managed_root`. Without `targets`, routing is no longer limited to the harnesses the project named: {}",
            retired_keys("managed_root")
        ),
    ))
}

/// Whether [`config_notes`] reports the unread key at `path`, so it is not called unknown too.
pub(crate) fn is_native_agents_key(path: &[PathSegment]) -> bool {
    let keys: Vec<&str> = path
        .iter()
        .filter_map(|segment| match segment {
            PathSegment::Key(key) => Some(key.as_str()),
            PathSegment::Index(_) => None,
        })
        .collect();
    matches!(
        keys.as_slice(),
        ["settings", "agent_emission"] | ["settings", "meridian", "agent_copy"]
    )
}

/// The `field.retired` note for `agent_emission` and `meridian.agent_copy`, which
/// `[settings.native_agents]` replaced. One note for both, because the two were read together:
/// it gives the line that does what this file asked for.
fn native_agents_note(settings: &toml::Table) -> Option<SchemaDiagnostic> {
    let emission = settings.get("agent_emission");
    let copy = settings
        .get("meridian")
        .and_then(toml::Value::as_table)
        .and_then(|meridian| meridian.get("agent_copy"));
    let (subject, it, path) = match (emission, copy) {
        (Some(_), None) => (
            "`settings.agent_emission` is a key",
            "it",
            &["settings", "agent_emission"][..],
        ),
        (None, Some(_)) => (
            "`settings.meridian.agent_copy` is a key",
            "it",
            &["settings", "meridian", "agent_copy"][..],
        ),
        (Some(_), Some(_)) => (
            "`settings.agent_emission` and `settings.meridian.agent_copy` are keys",
            "they",
            &["settings", "agent_emission"][..],
        ),
        (None, None) => return None,
    };
    let list = |names: Vec<&str>| {
        let names: Vec<String> = names.iter().map(|name| format!("{name:?}")).collect();
        format!("[{}]", names.join(", "))
    };
    let copied: Vec<&str> = copy
        .and_then(|copy| copy.get("harnesses"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .collect();
    let write = |line: String| format!("Write `native_agents = {line}` under `[settings]` instead");
    let advice = if settings.contains_key("native_agents") || settings.contains_key("native-agents")
    {
        "This file already sets `native_agents`, so only the old setting is left to delete"
            .to_owned()
    } else {
        match emission.and_then(toml::Value::as_str) {
            Some("always") => {
                let targets: Vec<&str> = settings
                    .get("targets")
                    .and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(toml::Value::as_str)
                    .collect();
                let linked: Vec<&str> = crate::harness::ALL
                    .iter()
                    .filter(|harness| targets.contains(&harness.target_dir().as_str()))
                    .map(|harness| harness.as_str())
                    .collect();
                // The file is read alone, so a target linked in another one is not in `linked`.
                let (harnesses, which) = if linked.is_empty() {
                    (
                        list(vec!["claude"]),
                        "naming each harness you use, in whichever config file it is linked",
                    )
                } else {
                    (
                        list(linked),
                        "adding each harness you link in another config file",
                    )
                };
                format!(
                    "{}, {which}, or delete it if you do not run Mars through Meridian, where every Agent is written by default",
                    write(format!("{{ harnesses = {harnesses}, every_agent = true }}"))
                )
            }
            Some("never") => write(format!(
                "{{ harnesses = {}, every_agent = false }}",
                list(copied)
            )),
            _ if !copied.is_empty() => format!(
                "{}; unlike the old key, it also limits a sync outside Meridian to those harnesses",
                write(format!("{{ harnesses = {} }}", list(copied)))
            ),
            _ => "Delete it: it asked for what Mars does by default".to_owned(),
        }
    };
    Some(SchemaDiagnostic::new(
        "field.retired",
        Severity::Warning,
        path.iter()
            .map(|part| PathSegment::Key((*part).to_owned()))
            .collect(),
        format!(
            "{subject} Mars no longer reads, so what {it} set has no effect. {advice}: {}",
            retired_keys("agent_emission and agent_copy")
        ),
    ))
}

fn heading(scope: Scope, key: &str) -> Option<&'static str> {
    let listed = RETIRED
        .iter()
        .find(|(known_scope, known, _)| *known_scope == scope && *known == key)
        .map(|(_, _, heading)| *heading);
    listed.or_else(|| match scope {
        Scope::Agent if DISALLOWED_SPELLINGS.contains(&key) => Some("Agent deny lists"),
        Scope::Skill if crate::skill::tool_keys().any(|known| known == key) => {
            Some("Skill tool policy")
        }
        _ => None,
    })
}

/// The warning for `key` of `scope` at `path`, when Mars retired it.
pub(crate) fn diagnostic(
    scope: Scope,
    key: &str,
    path: Vec<PathSegment>,
) -> Option<SchemaDiagnostic> {
    let heading = heading(scope, key)?;
    let name = match scope {
        Scope::Package => format!("package.{key}"),
        Scope::Namespace => format!("harness-overrides.{key}"),
        Scope::Agent | Scope::Skill => key.to_owned(),
    };
    Some(
        SchemaDiagnostic::new(
            "field.retired",
            Severity::Warning,
            path,
            format!(
                "`{name}` is a key Mars no longer reads, so what it set has no effect: {}",
                retired_keys(heading)
            ),
        )
        .losing(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_heading_a_warning_names_is_in_retired_keys_md() {
        let page = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/config/retired-keys.md"
        ))
        .unwrap();
        let headings = page
            .lines()
            .filter(|line| line.starts_with('#'))
            .map(|line| line.trim_start_matches('#').trim())
            .collect::<Vec<_>>();
        let named = RETIRED
            .iter()
            .map(|(_, _, heading)| *heading)
            .chain(RETIRED_TARGETS.iter().map(|target| target.heading))
            .chain([
                "Agent deny lists",
                "Skill tool policy",
                "managed_root",
                "agent_emission and agent_copy",
                "Package without schema",
                "Package primary-agent",
            ]);
        for heading in named {
            assert!(headings.contains(&heading), "no section \"{heading}\"");
        }
    }
}
