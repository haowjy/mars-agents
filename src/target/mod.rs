mod codex;
mod config_doc;
pub(crate) mod hook_file;
pub(crate) mod keyed_entries;
pub mod mcp_file;
mod opencode;
pub(crate) mod plugin;
mod table;

pub use table::{DirForm, TargetSpec, for_harness, spec};

/// The keyed sections Mars writes entries into for `name`. A retired target has none a sync
/// writes; `mars unlink` reads the MCP file earlier syncs wrote there to remove its entries.
pub fn keyed_sections(name: &str) -> Vec<(KeyedKind, KeyedSection)> {
    if let Some(retired) = mars_schema::retired::retired_target(name) {
        return vec![(
            mcp_file::MCP_KIND,
            KeyedSection {
                path: retired.mcp_path,
                format: SectionFormat::JsonSection(retired.mcp_section),
            },
        )];
    }
    spec(name)
        .map(TargetSpec::keyed_sections)
        .unwrap_or_default()
}

pub use config_doc::SectionFormat;
pub(crate) use config_doc::config_destination;
pub use keyed_entries::{KeyedKind, KeyedSection};
pub use mcp_file::McpFile;
pub(crate) use plugin::HOOK_ENTRY_KIND;

pub(crate) const AGENTS_TARGET: &str = ".agents";

pub(crate) const HOOK_KEY_PREFIX: &str = "hook:";

/// What `${MARS_MCP_DIR}` becomes in a server's `command` and in its `args`, which a harness may
/// resolve differently.
#[derive(Debug, Clone)]
pub struct McpDirs {
    pub command: String,
    pub args: String,
}

impl McpDirs {
    pub fn same(dir: impl Into<String>) -> Self {
        let dir = dir.into();
        Self {
            command: dir.clone(),
            args: dir,
        }
    }
}

/// Env values are variable names (symbolic). Adapters translate them to the
/// target's interpolation syntax (e.g. `${VAR}` for Claude, plain name for Codex).
#[derive(Debug, Clone)]
pub struct McpServerEntry {
    pub name: String,
    pub transport: mars_schema::mcp_server::McpTransport,
    pub eager_tools: Vec<String>,
    /// The source the server came from; `_self` for the project's own.
    pub source: String,
}

impl McpServerEntry {
    pub(crate) fn is_own(&self) -> bool {
        self.source == crate::types::SourceOrigin::LocalPackage.to_string()
    }
}

#[derive(Debug, Clone)]
pub struct HookEntry {
    pub name: String,
    pub native_event: String,
    pub entries: Vec<serde_json::Value>,
}

impl HookEntry {
    pub fn key(&self) -> String {
        format!("{HOOK_KEY_PREFIX}{}:{}", self.native_event, self.name)
    }

    pub(crate) fn record(&self) -> crate::lock::ConfigEntryRecord {
        crate::lock::ConfigEntryRecord {
            emitted_json: serde_json::to_string(&self.entries).expect("JSON values serialize"),
        }
    }

    /// `(native event, name)` of a record key [`Self::key`] made.
    pub(crate) fn parse_key(key: &str) -> Option<(&str, &str)> {
        key.strip_prefix(HOOK_KEY_PREFIX)?.split_once(':')
    }
}

/// Return an error message when an agent name would create a Windows-invalid
/// native filename. Runs on every platform so generated packages stay portable.
pub fn validate_agent_filename(name: &str) -> Result<(), String> {
    mars_schema::names::validate_filename(name).map_err(|why| format!("agent `{name}` {why}"))
}

/// Whether a config file at `path` that Mars recorded as `created`
/// ([`crate::lock::InstalledRecords::created_files`]) is still its own:
/// it is if it is not there yet (Mars writes it), or if it still holds one of Mars's entries.
/// A symlink is always the user's: Mars writes through it and never creates or deletes one.
/// One the user deleted and made again holds none, and is theirs. A file stops being Mars's once
/// Mars has no entry left in it, so the record never outlives what made it true.
pub(crate) fn still_created(
    path: &std::path::Path,
    created: bool,
    existed: bool,
    holds_an_entry: bool,
) -> bool {
    let is_symlink = path
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink());
    !is_symlink && (!existed || (created && holds_an_entry))
}

/// Delete a config file Mars's change emptied, and its directory if that leaves it empty (Mars
/// made `.agents/` for `plugins.json`).
pub(crate) fn remove_emptied_file(path: &std::path::Path) -> Result<(), crate::error::MarsError> {
    std::fs::remove_file(path)
        .map_err(|error| crate::error::MarsError::io("remove", path, error))?;
    if let Some(parent) = path.parent() {
        crate::target_sync::removal::remove_empty_ancestors(parent, parent);
    }
    Ok(())
}

pub fn dest_paths_equivalent(a: &str, b: &str) -> bool {
    a.replace('\\', "/") == b.replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_invalid_agent_filename_is_rejected() {
        assert!(validate_agent_filename("bad:name").is_err());
        assert!(validate_agent_filename("team/lead").is_err());
        assert!(validate_agent_filename(r"team\lead").is_err());
        assert!(validate_agent_filename("CON").is_err());
        assert!(validate_agent_filename("com1").is_err());
    }
}
