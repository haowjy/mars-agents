use std::path::Path;

use serde::Serialize;

use crate::compiler::config_entries::render::{PluginHooks, skip_text};
use crate::compiler::hooks::{ParsedHookItem, load_plugin_output, report_native_hook};
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::target::McpServerEntry;
use mars_schema::HarnessId;
use mars_schema::frontmatter::Frontmatter;
use mars_schema::hooks::{FileOutput, HookOutput, Tokens, TreeHooks};
use mars_schema::plugin_metadata::OPENCODE_ROOT_FILE;

use super::super::metadata::PackageMetadata;
use super::super::spec::{Finish, PluginRoot, RootFile, SkillQualification, TreeProfile};
use super::{LoweredAgent, WrittenTreeContents};
use crate::sync::target::TargetItem;

const TARGET_ROOT: &str = ".opencode";
const INDEX_TEMPLATE: &str = include_str!("../opencode/index.mjs");
const DATA_PLACEHOLDER: &str = "/*__MARS_PLUGIN_DATA__*/";

pub(in crate::build::plugin) static PROFILE: TreeProfile = TreeProfile {
    key: "opencode",
    harness: HarnessId::OpenCode,
    root_file: Some(RootFile::NpmPackage {
        file: OPENCODE_ROOT_FILE,
    }),
    agents: Some(keep_plugin_agent_fields),
    native_model_aliases: &[],
    skill_qualification: SkillQualification::PluginPrefixed,
    plugin_root: PluginRoot::RuntimeResolved,
    hooks: TreeHooks::Target,
    check_hook: Some(check_hook),
    write_config: write_config_entries,
    finish: Finish::Custom(write_package),
};

fn check_hook(hook: &ParsedHookItem, diag: &mut DiagnosticCollector) {
    // A hook selected for `[hooks]` alone has no native hook to check.
    let Some(native_hook) = hook.native_hook(TARGET_ROOT).map(|f| f.file.as_str()) else {
        return;
    };
    let target = mars_schema::hooks::targets::target(TARGET_ROOT).expect("OpenCode takes hooks");
    match load_plugin_output(hook, target, TreeHooks::Target, &Tokens::default()) {
        Ok(HookOutput::File(FileOutput {
            native_hook_problem: Some(problem),
            ..
        })) => diag.warn_advisory(
            "hook-native-contract",
            format!(
                "hook `{}` from `{}`: OpenCode native hook `{native_hook}` {problem}; the hook will still be shipped and isolated at runtime",
                hook.def.name, hook.source_name
            ),
        ),
        Ok(_) => {}
        Err(error) => report_native_hook(hook, &error, diag),
    }
}

fn write_config_entries(
    _profile: &TreeProfile,
    root: &Path,
    mcp: &[McpServerEntry],
    _hooks: &PluginHooks,
    _harnesses: &[&'static super::super::spec::PluginHarnessSpec],
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    let servers = super::render_servers(crate::target::for_harness(HarnessId::OpenCode), mcp, diag);
    if servers.is_empty() {
        return Ok(());
    }

    super::write_pretty_json(
        &root.join("mcp.json"),
        &servers,
        "OpenCode MCP configuration",
    )
}

#[derive(Serialize)]
struct PackageManifest<'a> {
    name: &'a str,
    version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<&'a str>,
    main: &'static str,
}

#[derive(Serialize)]
struct PluginData<'a> {
    plugin: &'a str,
    /// Authored directory markers the runtime substitutes per installed file.
    tokens: DirTokens,
    skills: Vec<SkillData>,
    agents: Vec<AgentData>,
    mcp: Vec<&'a str>,
    hooks: Vec<HookData>,
}

#[derive(Serialize)]
struct DirTokens {
    #[serde(rename = "hookDir")]
    hook_dir: &'static str,
    /// `index.mjs` fills it with `.opencode` in every hook file, as a sync install does.
    #[serde(rename = "hookTarget")]
    hook_target: &'static str,
    #[serde(rename = "mcpDir")]
    mcp_dir: &'static str,
}

#[derive(Serialize)]
struct SkillData {
    directory: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

/// One agent for `ctx.agent`'s `editor.update`: the fields of OpenCode's `Agent.Info` that the
/// native lowering produces.
#[derive(Serialize)]
struct AgentData {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<ModelData>,
    system: String,
    permissions: Vec<PermissionRule>,
}

#[derive(Serialize)]
struct ModelData {
    #[serde(rename = "providerID")]
    provider_id: String,
    id: String,
}

#[derive(Serialize)]
struct PermissionRule {
    action: String,
    resource: String,
    effect: String,
}

/// One file `index.mjs` imports as a hook: the authored native hook or the adapter generated
/// from `[hooks]`, both inside `hooks/<name>/`.
#[derive(Serialize)]
struct HookData {
    name: String,
    file: String,
}

fn write_package(
    _profile: &TreeProfile,
    root: &Path,
    metadata: &PackageMetadata,
    contents: &WrittenTreeContents<'_>,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    let manifest = PackageManifest {
        name: &metadata.name,
        version: &metadata.version,
        repository: metadata.repository.as_deref(),
        main: "index.mjs",
    };
    super::write_pretty_json(
        &root.join("package.json"),
        &manifest,
        "OpenCode plugin manifest",
    )?;

    let mut skills = contents
        .skills
        .iter()
        .map(|name| skill_data(root, name))
        .collect::<Result<Vec<_>, _>>()?;
    skills.sort_by(|left, right| left.directory.cmp(&right.directory));

    let mut agents = contents
        .agents
        .iter()
        .map(|agent| agent_data(&metadata.name, agent, diag))
        .collect::<Vec<_>>();
    agents.sort_by(|left, right| left.id.cmp(&right.id));

    let mut mcp = contents
        .mcp_servers
        .iter()
        .map(|server| server.name.as_str())
        .collect::<Vec<_>>();
    mcp.sort_unstable();

    let mut hooks = contents.hooks.to_vec();
    hooks.sort_by(|left, right| {
        (
            left.package_depth,
            left.decl_order,
            left.def.order,
            left.def.name.as_str(),
        )
            .cmp(&(
                right.package_depth,
                right.decl_order,
                right.def.order,
                right.def.name.as_str(),
            ))
    });
    let mut hook_files = Vec::new();
    for hook in &hooks {
        if let Some(native_hook) = hook.native_hook(TARGET_ROOT) {
            hook_files.push(HookData {
                name: hook.def.name.clone(),
                file: native_hook.file.clone(),
            });
        }
        if let Some(file) = write_generated_hook(root, hook, diag)? {
            hook_files.push(HookData {
                name: hook.def.name.clone(),
                file,
            });
        }
    }
    let hooks = hook_files;

    let data = serde_json::to_string_pretty(&PluginData {
        plugin: &metadata.name,
        tokens: DirTokens {
            hook_dir: mars_schema::hooks::HOOK_DIR_TOKEN,
            hook_target: mars_schema::hooks::HOOK_TARGET_TOKEN,
            mcp_dir: mars_schema::mcp_server::MCP_DIR_TOKEN,
        },
        skills,
        agents,
        mcp,
        hooks,
    })
    .map_err(|error| {
        MarsError::Internal(format!("failed to serialize OpenCode plugin data: {error}"))
    })?;
    let index = INDEX_TEMPLATE.replacen(DATA_PLACEHOLDER, &data, 1);
    if index == INDEX_TEMPLATE {
        return Err(MarsError::Internal(
            "OpenCode entry template is missing its data placeholder".to_string(),
        ));
    }
    crate::fs::atomic_write(&root.join("index.mjs"), index.as_bytes())
}

/// Write the adapter generated from a hook's `[hooks]` into its tree directory, the file sync
/// installs as `plugins/mars-<name>.hooks.ts`; `None` when `[hooks]` renders nothing for
/// OpenCode. `${MARS_HOOK_DIR}` stays for `index.mjs` to fill in at runtime, like a native
/// hook's. `${MARS_HOOK_TARGET}` is `.opencode` here, as in a sync install: this tree is
/// OpenCode's alone, so no runtime token is needed.
fn write_generated_hook(
    root: &Path,
    hook: &ParsedHookItem,
    diag: &mut DiagnosticCollector,
) -> Result<Option<String>, MarsError> {
    let target = mars_schema::hooks::targets::target(TARGET_ROOT).expect("OpenCode takes hooks");
    let tokens = Tokens {
        hook_dir: mars_schema::hooks::HOOK_DIR_TOKEN,
        hook_target: TARGET_ROOT,
        ..Default::default()
    };
    let output = hook
        .def
        .output(target, None, hook.origin, &tokens)
        .map_err(|error| MarsError::Internal(format!("hook `{}`: {error}", hook.def.name)))?;
    let HookOutput::File(FileOutput {
        files,
        skips,
        answer_limits,
        ..
    }) = output
    else {
        return Ok(None);
    };
    for skip in &skips {
        diag.warn_advisory(
            "hook-event-skipped",
            format!(
                "hook `{}` from `{}`: the `opencode` plugin tree {}",
                hook.def.name,
                hook.source_name,
                skip_text(skip)
            ),
        );
    }
    for limit in &answer_limits {
        diag.warn_advisory(
            "hook-answer-unsupported",
            format!(
                "hook `{}` from `{}`: `{TARGET_ROOT}` `{}`: {}",
                hook.def.name,
                hook.source_name,
                limit.event.as_deref().unwrap_or(""),
                limit.reason,
            ),
        );
    }
    let Some(generated) = files.into_iter().next() else {
        return Ok(None);
    };
    let file = generated
        .path
        .rsplit('/')
        .next()
        .expect("rsplit yields one item")
        .to_string();
    let destination = root.join("hooks").join(&hook.def.name).join(&file);
    if destination.exists() {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "hook `{}` from `{}`: its file `{file}` has the name of the adapter generated from `[hooks]`; an authored file may not use it",
                hook.def.name, hook.source_name
            ),
        });
    }
    crate::fs::atomic_write(&destination, generated.content.as_bytes())?;
    Ok(Some(file))
}

fn skill_data(root: &Path, directory: &str) -> Result<SkillData, MarsError> {
    let path = root.join("skills").join(directory).join("SKILL.md");
    let content = std::fs::read_to_string(&path)?;
    let reading = mars_schema::skill::read(&content);
    let fields = reading.fields.ok_or_else(|| {
        MarsError::Internal(format!(
            "generated OpenCode skill {} has invalid frontmatter: {}",
            path.display(),
            reading
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    Ok(SkillData {
        directory: directory.to_string(),
        name: fields.name.unwrap_or_else(|| directory.to_string()),
        description: fields.description,
    })
}

/// The frontmatter keys `ctx.agent` takes; `name` and `permission` are read apart from the
/// plain strings. Any other key, from the lowering or an author override, is dropped.
const AGENT_KEYS: &[&str] = &["name", "description", "mode", "model", "permission"];

fn keep_plugin_agent_fields(
    doc: &mut Frontmatter,
    _source: &Frontmatter,
    item: &TargetItem,
    diag: &mut DiagnosticCollector,
) {
    for key in doc.keys() {
        if !AGENT_KEYS.contains(&key.as_str()) {
            super::warn_agent_field_dropped(diag, item.id.name.as_str(), &key, "OpenCode");
            doc.remove(&key);
        }
    }
}

/// One lowered agent as `ctx.agent` data. OpenCode loads no agent files from a plugin, and the
/// fixed `index.mjs` reads only `DATA`, so the lowered agent travels as data.
fn agent_data(plugin: &str, agent: &LoweredAgent, diag: &mut DiagnosticCollector) -> AgentData {
    let doc = &agent.doc;
    let text = |key: &str| doc.get(key).and_then(serde_yaml::Value::as_str);
    // OpenCode's own agent files default to `all`; a plugin agent defaults to `primary`,
    // which the `subagent` tool refuses.
    let model = text("model")
        .and_then(|model| model.split_once('/'))
        .map(|(provider, id)| ModelData {
            provider_id: provider.to_string(),
            id: id.to_string(),
        });
    let permissions = match doc.get("permission") {
        Some(serde_yaml::Value::Mapping(map)) => permission_rules(&agent.name, map, diag),
        Some(_) => {
            super::warn_agent_field_dropped(diag, &agent.name, "permission", "OpenCode");
            Vec::new()
        }
        None => Vec::new(),
    };
    AgentData {
        id: format!("{plugin}:{}", agent.name),
        name: agent.name.clone(),
        description: text("description").map(str::to_string),
        mode: text("mode").unwrap_or("all").to_string(),
        model,
        system: doc.body().to_string(),
        permissions,
    }
}

/// OpenCode's `permission` map as `Agent.Info` rules: `tool: effect` or `tool: {pattern: effect}`.
/// The lowering writes v1 keys, which OpenCode's file loader translates and `ctx.agent` does not.
fn permission_rules(
    agent: &str,
    map: &serde_yaml::Mapping,
    diag: &mut DiagnosticCollector,
) -> Vec<PermissionRule> {
    let mut rules = Vec::new();
    for (action, value) in map {
        let Some(action) = action.as_str() else {
            super::warn_agent_field_dropped(diag, agent, "permission", "OpenCode");
            continue;
        };
        let v2_action = mars_schema::tool_natives::opencode_v2_action(action);
        let entries: Vec<(Option<&str>, &serde_yaml::Value)> = match value {
            serde_yaml::Value::Mapping(patterns) => patterns
                .iter()
                .map(|(resource, effect)| (resource.as_str(), effect))
                .collect(),
            effect => vec![(Some("*"), effect)],
        };
        for (resource, effect) in entries {
            match (resource, effect.as_str()) {
                (Some(resource), Some(effect)) => rules.push(PermissionRule {
                    action: v2_action.to_string(),
                    resource: resource.to_string(),
                    effect: effect.to_string(),
                }),
                _ => super::warn_agent_field_dropped(
                    diag,
                    agent,
                    &format!("permission.{action}"),
                    "OpenCode",
                ),
            }
        }
    }
    rules
}
