use std::path::Path;

use crate::compiler::config_entries::render::PluginHooks;
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::target::McpServerEntry;
use mars_schema::HarnessId;
use mars_schema::hooks::TreeHooks;

use super::super::spec::{Finish, PluginHarnessSpec, PluginRoot, SkillQualification, TreeProfile};

pub(in crate::build::plugin) static PROFILE: TreeProfile = TreeProfile {
    key: "agy",
    harness: HarnessId::Agy,
    root_file: None,
    agents: None,
    native_model_aliases: &[],
    skill_qualification: SkillQualification::Bare,
    plugin_root: PluginRoot::CommandRelative {
        args: "${PLUGIN_ROOT}",
    },
    hooks: TreeHooks::NativeOnly,
    check_hook: None,
    write_config: write_config_entries,
    finish: Finish::StandardManifest {
        path: "plugin.json",
        description: "Antigravity plugin manifest",
    },
};

fn write_config_entries(
    _profile: &TreeProfile,
    root: &Path,
    mcp: &[McpServerEntry],
    hooks: &PluginHooks,
    _harnesses: &[&'static PluginHarnessSpec],
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    if !mcp.is_empty() {
        super::write_mcp_servers_json(
            &root.join("mcp_config.json"),
            mcp,
            |server| mars_schema::mcp_servers::render_agy(&server.transport, &server.eager_tools),
            true,
            diag,
        )?;
    }
    if !hooks.keyed.is_empty() {
        let entries: serde_json::Map<String, serde_json::Value> = hooks
            .keyed
            .iter()
            .map(|entry| (entry.name.clone(), entry.value.clone()))
            .collect();
        super::write_pretty_json(&root.join("hooks.json"), &entries, "Antigravity hooks")?;
    }
    Ok(())
}
