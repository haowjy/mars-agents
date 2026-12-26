/// MCP server compiler lane.
///
/// Discovers, parses, validates, and lowers MCP server definitions from
/// package trees into per-target config entries.
///
/// Responsibilities:
/// - Parse `mcp/<name>/mcp.toml` from package roots
/// - Preserve env references symbolically (mars never resolves secrets)
/// - Warn (or error under `--strict`) when an env var is absent at sync time
/// - Lower each item to a `McpServerEntry` per target for
///   adapter config writing
use std::path::Path;

use crate::diagnostic::DiagnosticCollector;
use crate::error::{ConfigError, MarsError};
use crate::target::McpDirs;
use mars_schema::mcp_server::{
    HeaderValue, MCP_DIR_TOKEN, McpServerDef, McpTransport, ParsedMcpToml, parse_mcp_toml,
};
use mars_schema::mcp_servers::{NAME_INVALID, NAME_RULE, is_server_name};
use mars_schema::visibility::Visibility;

/// A discovered MCP server item with provenance.
#[derive(Debug, Clone)]
pub struct ParsedMcpItem {
    /// Resolved server name (directory name, unless overridden in TOML).
    pub name: String,
    /// Parsed definition.
    pub def: McpServerDef,
    /// Whether this server crosses package boundaries.
    pub visibility: Visibility,
    /// Source package name this item came from.
    pub source_name: String,
    /// Authored definition used for content diagnostics.
    pub source_path: std::path::PathBuf,
}

impl ParsedMcpItem {
    /// Authored directory holding `mcp.toml` and any files the server ships.
    pub fn server_dir(&self) -> &Path {
        self.source_path
            .parent()
            .expect("discovered MCP definition belongs to a server directory")
    }

    /// The server's path in its package, `mcp/<directory>`: what `exclude` names it by.
    pub(crate) fn package_path(&self) -> String {
        format!("mcp/{}", server_dir_name(&self.source_path))
    }

    /// Whether `command` or `args` reference the server's own directory. Only
    /// such a server gets its directory installed beside a target's config.
    pub fn uses_dir_token(&self) -> bool {
        def_uses_dir_token(&self.def)
    }
}

/// Discover MCP server items from a package root.
///
/// Scans `<package_root>/mcp/<name>/mcp.toml` for each subdirectory.
/// Returns the parsed items in directory-sorted order. A directory `wanted` turns down (by its
/// `mcp/<dir>` path) is not read, so excluding a broken server also silences it.
pub(crate) fn discover_mcp_items(
    package_root: &Path,
    source_name: &str,
    wanted: impl Fn(&str) -> bool,
    diag: &mut DiagnosticCollector,
) -> Result<Vec<ParsedMcpItem>, MarsError> {
    let mut definitions = discover_mcp_definition_paths(package_root, diag)?;
    definitions.retain(|toml_path| wanted(&format!("mcp/{}", server_dir_name(toml_path))));
    if definitions.is_empty() {
        return Ok(Vec::new());
    }
    let package = crate::fs::PackageRoot::open(package_root, source_name)?;
    let mut items = Vec::new();
    for toml_path in definitions {
        let server_name = server_dir_name(&toml_path);

        let raw = package.read_to_string(&toml_path)?;
        let ParsedMcpToml {
            def,
            ignored_fields,
            unknown_visibility,
        } = parse_mcp_toml(&raw).map_err(|e| {
            MarsError::Config(ConfigError::Invalid {
                message: format!(
                    "failed to parse {}: {e}",
                    crate::provided::display_path(source_name, package_root, &toml_path)
                ),
            })
        })?;
        let resolved_name = def.name.as_deref().unwrap_or(&server_name).to_string();
        for warning in ignored_fields {
            diag.warn(
                "mcp-ignored-field",
                format!(
                    "{}: {warning}",
                    crate::provided::display_path(source_name, package_root, &toml_path)
                ),
            );
        }
        if let Some(unknown) = &unknown_visibility {
            crate::compiler::warn_unknown_visibility(
                unknown,
                "MCP server",
                &resolved_name,
                source_name,
                diag,
            );
        }
        // Only a server that installs its own directory needs a name that is a
        // safe path component; a token-free server is only a config entry.
        if def_uses_dir_token(&def) && !is_server_name(&resolved_name) {
            let relative = toml_path.strip_prefix(package_root).unwrap_or(&toml_path);
            diag.warn(
                NAME_INVALID,
                format!(
                    "MCP server `{resolved_name}` in `{}` at `{}` uses {MCP_DIR_TOKEN}, so its directory name may use only {NAME_RULE}; skipping this server",
                    crate::layer::source_label(source_name),
                    relative.display()
                ),
            );
            continue;
        }

        items.push(ParsedMcpItem {
            name: resolved_name,
            visibility: def.visibility,
            def,
            source_name: source_name.to_string(),
            source_path: toml_path,
        });
    }
    Ok(items)
}

/// Each authored server's directory name and the name it goes by, which is the directory's when
/// `mcp.toml` can't be read. Reports nothing: [`discover_mcp_items`] does.
pub(crate) fn authored_server_names(
    package_root: &Path,
    source_name: &str,
) -> Vec<(String, String)> {
    let paths = discover_mcp_definition_paths(package_root, &mut DiagnosticCollector::new())
        .unwrap_or_default();
    if paths.is_empty() {
        return Vec::new();
    }
    let package = crate::fs::PackageRoot::open(package_root, source_name).ok();
    paths
        .iter()
        .map(|path| {
            let dir = server_dir_name(path);
            let name = package
                .as_ref()
                .and_then(|package| package.read_to_string(path).ok())
                .and_then(|raw| parse_mcp_toml(&raw).ok())
                .and_then(|parsed| parsed.def.name)
                .unwrap_or_else(|| dir.clone());
            (dir, name)
        })
        .collect()
}

/// The name of the directory an `mcp.toml` is in.
fn server_dir_name(toml_path: &Path) -> String {
    toml_path
        .parent()
        .and_then(Path::file_name)
        .expect("discovered MCP definition belongs to a server directory")
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn discover_mcp_definition_paths(
    package_root: &Path,
    diag: &mut DiagnosticCollector,
) -> Result<Vec<std::path::PathBuf>, MarsError> {
    if skip_generated_tree(package_root, diag) {
        return Ok(Vec::new());
    }
    let mcp_dir = package_root.join("mcp");
    if !mcp_dir.is_dir() {
        return Ok(Vec::new());
    }
    if skip_generated_tree(&mcp_dir, diag) {
        return Ok(Vec::new());
    }

    let mut entries: Vec<_> = std::fs::read_dir(&mcp_dir)
        .map_err(MarsError::from)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .collect();
    entries.sort_by_key(|e| e.file_name());

    let mut definitions = Vec::new();
    for entry in entries {
        if skip_generated_tree(&entry.path(), diag) {
            continue;
        }
        let dir_name = entry.file_name();
        let server_name = dir_name.to_string_lossy();
        // Skip hidden directories.
        if server_name.starts_with('.') {
            continue;
        }

        let toml_path = entry.path().join("mcp.toml");
        if !toml_path.is_file() {
            continue;
        }

        definitions.push(toml_path);
    }
    Ok(definitions)
}

fn skip_generated_tree(path: &Path, diag: &mut DiagnosticCollector) -> bool {
    let generated = crate::plugin_metadata::has_valid_plugin_sentinel(path);
    if generated {
        crate::fs::report_generated_tree(path, diag);
    }
    generated
}

/// In normal mode: emits a warning per missing variable.
/// Under `strict`: returns an error for the first missing variable.
pub fn check_env_refs(
    items: &[ParsedMcpItem],
    strict: bool,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    for item in items {
        let refs: Vec<(&str, &str)> = match &item.def.transport {
            McpTransport::Stdio { env, .. } => env
                .iter()
                .map(|(key, env_ref)| (key.as_str(), env_ref.var_name()))
                .collect(),
            McpTransport::Http { headers, .. } => headers
                .iter()
                .filter_map(|(key, value)| match value {
                    HeaderValue::Env { env, .. } => Some((key.as_str(), env.var_name())),
                    HeaderValue::Literal(_) => None,
                })
                .collect(),
        };
        for (key, var_name) in refs {
            if std::env::var(var_name).is_err() {
                let msg = format!(
                    "MCP server `{}` (from `{}`): env var `{var_name}` (referenced by `{key}`) \
                     is not set — the server may fail at runtime",
                    item.name,
                    crate::layer::source_label(&item.source_name)
                );
                if strict {
                    return Err(MarsError::Config(ConfigError::Invalid { message: msg }));
                }
                // The shell that ran sync is not necessarily the one that starts the harness.
                diag.info("mcp-env-missing", msg);
            }
        }
    }
    Ok(())
}

fn substitute_mcp_dir(text: &str, mcp_dir: &str) -> String {
    text.replace(MCP_DIR_TOKEN, mcp_dir)
}

fn def_uses_dir_token(def: &McpServerDef) -> bool {
    match &def.transport {
        McpTransport::Stdio { command, args, .. } => {
            command.contains(MCP_DIR_TOKEN) || args.iter().any(|arg| arg.contains(MCP_DIR_TOKEN))
        }
        McpTransport::Http { .. } => false,
    }
}

/// The transport a target writes for a parsed item, with `${MARS_MCP_DIR}`
/// resolved to the directory this target installs the server's files in.
/// Env stays symbolic: adapters write each harness's own reference syntax.
pub fn lower_transport(item: &ParsedMcpItem, dirs: &McpDirs) -> McpTransport {
    match &item.def.transport {
        McpTransport::Stdio { command, args, env } => McpTransport::Stdio {
            command: substitute_mcp_dir(command, &dirs.command),
            args: args
                .iter()
                .map(|arg| substitute_mcp_dir(arg, &dirs.args))
                .collect(),
            env: env.clone(),
        },
        http @ McpTransport::Http { .. } => http.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_mcp_toml_dir(dir: &Path, server_name: &str, toml: &str) {
        let server_dir = dir.join("mcp").join(server_name);
        std::fs::create_dir_all(&server_dir).unwrap();
        std::fs::write(server_dir.join("mcp.toml"), toml).unwrap();
    }

    #[test]
    fn env_ref_preserves_symbolic_var_name() {
        let tmp = TempDir::new().unwrap();
        make_mcp_toml_dir(
            tmp.path(),
            "server",
            r#"
command = "npx"
[env]
TOKEN = { from = "env", var = "SECRET_TOKEN" }
"#,
        );
        let items = discover_mcp_items(
            tmp.path(),
            "base",
            |_| true,
            &mut DiagnosticCollector::new(),
        )
        .unwrap();
        let McpTransport::Stdio { env, .. } =
            lower_transport(&items[0], &McpDirs::same("/installed/mcp/server"))
        else {
            panic!("stdio server expected");
        };
        // The env map carries the variable name, not the resolved value.
        assert_eq!(env["TOKEN"].var_name(), "SECRET_TOKEN");
    }
}
