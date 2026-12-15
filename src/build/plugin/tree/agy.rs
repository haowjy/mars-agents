use std::path::Path;

use crate::compiler::config_entries::render::PluginHooks;
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::target::McpServerEntry;
use mars_schema::HarnessId;

use super::super::spec::{Finish, PluginHarnessSpec, PluginRoot, SkillQualification, TreeProfile};

pub(in crate::build::plugin) static PROFILE: TreeProfile = TreeProfile {
    key: "agy",
    harness: HarnessId::Agy,
    root_file: None,
    dropped_agent_fields: &[],
    agents: None,
    native_model_aliases: &[],
    skill_qualification: SkillQualification::Bare,
    plugin_root: PluginRoot::Token("${PLUGIN_ROOT}"),
    shared_hook_profile: None,
    check_hook,
    write_config: write_config_entries,
    finish: Finish::StandardManifest {
        path: "plugin.json",
        description: "Antigravity plugin manifest",
    },
};

fn check_hook(_hook: &crate::compiler::hooks::ParsedHookItem, _diag: &mut DiagnosticCollector) {}

fn write_config_entries(
    _profile: &TreeProfile,
    root: &Path,
    mcp: &[McpServerEntry],
    hooks: &PluginHooks,
    _harnesses: &[&'static PluginHarnessSpec],
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    if !mcp.is_empty() {
        write_mcp_config(&root.join("mcp_config.json"), mcp, diag)?;
    }
    for file in &hooks.files {
        crate::fs::atomic_write(&root.join(&file.path), file.content.as_bytes())?;
    }
    if !hooks.keyed.is_empty() {
        let entries: serde_json::Map<String, serde_json::Value> = hooks
            .keyed
            .iter()
            .map(|entry| (entry.name.clone(), entry.value.clone()))
            .collect();
        super::write_pretty_json(&root.join("hooks.json"), &entries, "Antigravity hooks")?;
    }
    if !hooks.translated.is_empty() {
        let mut names = hooks.translated.clone();
        names.sort();
        names.dedup();
        let list = names
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let (noun, verb) = if names.len() == 1 {
            ("hook", "runs")
        } else {
            ("hooks", "run")
        };
        let os_family = if cfg!(windows) {
            "Windows"
        } else {
            "POSIX (Linux/macOS)"
        };
        diag.warn(
            "plugin-agy-translated-hooks",
            format!(
                "the `agy` plugin tree: translated {noun} {list} {verb} only where `mars` is on PATH, and only on {os_family}, the build host's OS family; add a native Antigravity hook (`[targets.\".agy\"]`) to run without Mars"
            ),
        );
    }
    Ok(())
}

fn write_mcp_config(
    path: &Path,
    servers: &[McpServerEntry],
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    let mut root = serde_json::json!({ "mcpServers": {} });
    let mcp_servers = root["mcpServers"]
        .as_object_mut()
        .expect("new MCP root contains an object");

    for server in servers {
        let rendered =
            mars_schema::mcp_servers::render_agy_plugin(&server.transport, &server.eager_tools);
        for lost in rendered.lossy {
            diag.warn_advisory(
                "mcp-lossy",
                format!("MCP server `{}`: {}", server.name, lost.text(true)),
            );
        }
        mcp_servers.insert(server.name.clone(), rendered.value);
    }

    super::write_pretty_json(path, &root, &format!("plugin MCP file {}", path.display()))
}
