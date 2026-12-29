use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::compiler::agents::lower::{AgentSource, InstalledSkills, lower_for_harness};
use crate::diagnostic::DiagnosticCollector;
use crate::error::{ConfigError, MarsError};
use crate::resolve::ResolvedGraph;
use crate::sync::rewrite::RenameIndex;
use crate::sync::target::{SelectedHook, TargetItem, TargetState};
use crate::target::McpServerEntry;
use crate::types::SourceName;
use mars_schema::alias::name_model;
use mars_schema::item::ItemKind;
use mars_schema::mcp_server::McpTransport;

use super::PluginComponents;
use super::metadata::PackageMetadata;
use super::model::{ModelFallbackReason, ResolvedModel, resolve_model};
use super::references::{qualify_body_references, qualify_prose};
use super::spec::{Finish, TreeProfile};

pub(in crate::build::plugin) mod agy;
pub(in crate::build::plugin) mod claude;
pub(in crate::build::plugin) mod opencode;

/// An agent after native lowering, plugin policy and body qualification, before any
/// serialization: the standard finish writes `doc` to `agents/<name>.md`; OpenCode's turns it
/// into plugin data.
pub(super) struct LoweredAgent {
    pub name: String,
    pub doc: mars_schema::frontmatter::Frontmatter,
}

pub(super) struct WrittenTreeContents<'a> {
    pub skills: &'a [String],
    pub agents: &'a [LoweredAgent],
    pub hooks: &'a [&'a SelectedHook],
    pub mcp_servers: &'a [McpServerEntry],
}

pub(super) struct BuiltTree {
    pub(super) profile: &'static TreeProfile,
    pub components: PluginComponents,
    /// Selected native-only hooks whose `[hooks]` still had unreplaced translated events.
    pub(super) omitted_translated_hooks: Vec<String>,
}

#[derive(serde::Serialize)]
struct StandardPluginManifest<'a> {
    name: &'a str,
    version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<&'a super::metadata::PackageAuthor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    homepage: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    license: Option<&'a str>,
}

pub(super) fn pretty_json_bytes(
    value: &impl serde::Serialize,
    description: &str,
) -> Result<Vec<u8>, MarsError> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        MarsError::Internal(format!("failed to serialize {description}: {error}"))
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Render servers through the sync target's own MCP spec, keyed by name, reporting any lossy
/// fields.
pub(super) fn render_servers(
    target: &crate::target::TargetSpec,
    servers: &[McpServerEntry],
    diag: &mut DiagnosticCollector,
) -> serde_json::Map<String, serde_json::Value> {
    let file = target
        .mcp
        .expect("a plugin tree profile renders through a target that takes MCP servers");
    servers
        .iter()
        .map(|server| {
            let rendered = (file.render)(server);
            report_mcp_lossy(server, rendered.lossy, diag);
            (server.name.clone(), rendered.value)
        })
        .collect()
}

/// Write an `{"mcpServers": {...}}` file using `render`, optionally reporting lossy fields.
pub(super) fn write_mcp_servers_json(
    path: &Path,
    servers: &[McpServerEntry],
    render: impl Fn(&McpServerEntry) -> mars_schema::mcp_servers::McpRender,
    report_lossy: bool,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    let mut root = serde_json::json!({ "mcpServers": {} });
    let mcp_servers = root["mcpServers"]
        .as_object_mut()
        .expect("new MCP root contains an object");

    for server in servers {
        let rendered = render(server);
        if report_lossy {
            report_mcp_lossy(server, rendered.lossy, diag);
        }
        mcp_servers.insert(server.name.clone(), rendered.value);
    }

    write_pretty_json(path, &root, &format!("plugin MCP file {}", path.display()))
}

fn report_mcp_lossy(
    server: &McpServerEntry,
    lossy: Vec<mars_schema::mcp_servers::McpLoss>,
    diag: &mut DiagnosticCollector,
) {
    for lost in lossy {
        diag.warn_advisory(
            "mcp-lossy",
            format!("MCP server `{}`: {}", server.name, lost.text(true)),
        );
    }
}

pub(super) fn write_pretty_json(
    path: &Path,
    value: &impl serde::Serialize,
    description: &str,
) -> Result<(), MarsError> {
    crate::fs::atomic_write(path, &pretty_json_bytes(value, description)?)
}

pub(super) fn write_standard_manifest(
    root: &Path,
    manifest_path: &str,
    manifest_description: &str,
    metadata: &PackageMetadata,
) -> Result<(), MarsError> {
    write_pretty_json(
        &root.join(manifest_path),
        &StandardPluginManifest {
            name: &metadata.name,
            version: &metadata.version,
            description: metadata.description.as_deref(),
            author: metadata.author(),
            homepage: metadata.homepage.as_deref(),
            repository: metadata.repository.as_deref(),
            license: metadata.license.as_deref(),
        },
        manifest_description,
    )
}

/// The one warning for an authored agent field a plugin tree cannot carry.
pub(super) fn warn_agent_field_dropped(
    diag: &mut DiagnosticCollector,
    agent: &str,
    field: &str,
    harness: &str,
) {
    diag.warn(
        "plugin-agent-field-dropped",
        format!("agent `{agent}`: `{field}` is ignored by {harness} plugin agents and was dropped"),
    );
}

/// Run a tree's finish step. The standard manifest path and a custom writer are
/// both tree facts, so the dispatch lives with the writers and `spec` stays
/// declarative.
pub(super) fn finish(
    profile: &TreeProfile,
    root: &Path,
    metadata: &PackageMetadata,
    contents: &WrittenTreeContents<'_>,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    match profile.finish {
        Finish::StandardManifest { path, description } => {
            for agent in contents.agents {
                crate::fs::atomic_write(
                    &root.join("agents").join(format!("{}.md", agent.name)),
                    agent.doc.render().as_bytes(),
                )?;
            }
            write_standard_manifest(root, path, description, metadata)
        }
        Finish::Custom(writer) => writer(profile, root, metadata, contents, diag),
    }
}

pub(super) struct TermSet {
    terms: &'static [&'static str],
    lowercase: Vec<String>,
}

impl TermSet {
    pub(super) fn new(requires_meridian: bool) -> Self {
        let terms: &'static [&'static str] = if requires_meridian {
            &["mars sync", "mars add", ".mars/"]
        } else {
            &["meridian", "mars sync", "mars add", ".mars/"]
        };
        Self {
            terms,
            lowercase: terms.iter().map(|term| term.to_lowercase()).collect(),
        }
    }
}

pub(super) struct TreeInput<'a> {
    pub metadata: &'a PackageMetadata,
    pub root_source: &'a SourceName,
    pub agent_overlays: &'a IndexMap<String, crate::config::AgentOverlay>,
    pub settings_policies: &'a [mars_schema::model_policy::ModelPolicyRule],
    pub aliases: &'a IndexMap<String, crate::models::ModelAlias>,
    pub graph: &'a ResolvedGraph,
    pub target: &'a TargetState,
    pub kept_loadable: &'a crate::compiler::skills::kept_loadable::KeptLoadable,
    pub skill_graph: &'a crate::compiler::skills::graph::SkillGraph,
    pub rename_index: &'a RenameIndex,
    pub terms: &'a TermSet,
    pub harnesses: &'a [&'static super::spec::PluginHarnessSpec],
}

pub(super) fn check_sources(
    input: &TreeInput<'_>,
    profiles: &[&TreeProfile],
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    for item in input.target.items.values() {
        match item.id.kind {
            ItemKind::Agent => check_agent_source(item, input.terms, diag)?,
            ItemKind::Skill => {
                let excluded = if item.is_flat_skill {
                    crate::fs::FLAT_SKILL_EXCLUDED_TOP_LEVEL
                } else {
                    &[]
                };
                warn_terms_in_tree_excluding(
                    &item.source_path,
                    &format!("skills/{}", item.id.name),
                    excluded,
                    input.terms,
                    diag,
                )?;
            }
            ItemKind::BootstrapDoc | ItemKind::Hook | ItemKind::McpServer => {}
        }
    }

    for hook in input.target.accepted_hooks().iter().filter(|hook| {
        profiles.iter().any(|profile| {
            !input
                .target
                .hook_yielded(hook, &profile.harness.target_dir())
        })
    }) {
        warn_terms_in_tree(
            &hook.hook_dir,
            &format!("hooks/{}", hook.def.name),
            input.terms,
            diag,
        )?;
    }

    let mut seen_mcp = std::collections::BTreeSet::new();
    let mut selected_mcp = Vec::new();
    for profile in profiles {
        for (_, item) in input
            .target
            .selected_mcp_for_target(&profile.harness.target_dir())
        {
            if seen_mcp.insert(item.source_path.clone()) {
                let content = std::fs::read_to_string(&item.source_path)?;
                warn_terms_in_content(
                    &format!("mcp/{}/mcp.toml", item.name),
                    &content,
                    input.terms,
                    diag,
                );
                selected_mcp.push(item);
            }
        }
    }
    warn_relative_mcp_args(&selected_mcp, diag);
    for profile in profiles {
        let Some(check_hook) = profile.check_hook else {
            continue;
        };
        for hook in input
            .target
            .selected_hooks_for_target(&profile.harness.target_dir())
            .filter(|hook| profile.selects_hook(&hook.item.def))
        {
            check_hook(&hook.item, diag);
        }
    }
    Ok(())
}

fn check_agent_source(
    item: &TargetItem,
    terms: &TermSet,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    let authored_content = std::fs::read_to_string(&item.source_path)?;
    warn_terms_in_content(
        &format!("agents/{}.md", item.id.name),
        &authored_content,
        terms,
        diag,
    );
    let content = item
        .rewritten_content
        .as_deref()
        .unwrap_or(&authored_content);
    emit_agent_parse_diagnostics(item, &mars_schema::agent::read(content).diagnostics, diag)
}

pub(super) fn write_tree(
    root: &Path,
    input: &TreeInput<'_>,
    profile: &'static TreeProfile,
    diag: &mut DiagnosticCollector,
) -> Result<BuiltTree, MarsError> {
    let target_dir = profile.harness.target_dir();

    let installed_skills: IndexMap<String, String> = input
        .target
        .items
        .values()
        .filter(|item| item.id.kind == ItemKind::Skill)
        .map(|item| {
            let name = item.id.name.to_string();
            let formatted = profile
                .skill_qualification
                .format(&input.metadata.name, &name);
            (name, formatted)
        })
        .collect();
    let skill_names = installed_skills.keys().cloned().collect::<Vec<_>>();

    let mut summary = PluginComponents::default();
    let mut model_fallbacks = ModelFallbackCounts::default();
    // Skills first: an agent file can hold the text of its tree's skills.
    for item in input.target.items.values() {
        if item.id.kind == ItemKind::Skill {
            write_skill(root, item, input, profile, &installed_skills, diag)?;
        }
    }
    let mut agents = Vec::new();
    for item in input.target.items.values() {
        match item.id.kind {
            ItemKind::Agent => {
                let (agent, model) =
                    lower_agent(root, item, input, profile, &installed_skills, diag)?;
                if let Some(model) = model {
                    model_fallbacks.record(&agent.name, &model);
                }
                agents.push(agent);
                summary.agents += 1;
            }
            ItemKind::Skill | ItemKind::BootstrapDoc | ItemKind::Hook | ItemKind::McpServer => {}
        }
    }
    model_fallbacks.emit(profile, diag);

    // One pass per kind: copy each hook selected by this tree's hook contract, then record
    // where the generated config points at this tree's copy.
    let hook_target = mars_schema::hooks::targets::target(&target_dir);
    let hooks = input
        .target
        .selected_hooks_for_target(&target_dir)
        .filter(|hook| profile.selects_hook(&hook.item.def))
        .map(|selected| {
            let SelectedHook {
                dir, item: hook, ..
            } = selected;
            let excluded = other_hook_native_hooks(hook, &target_dir);
            crate::fs::copy_dir_filtered(&hook.hook_dir, &root.join(dir.native()), &excluded)?;
            let native = dir.native();
            let hook_dir = if hook_target.is_some_and(|t| t.hooks_run_from_target_root()) {
                native
            } else {
                profile
                    .plugin_root
                    .resolve(mars_schema::hooks::HOOK_DIR_TOKEN, &native)
            };
            Ok((hook_dir, selected))
        })
        .collect::<Result<Vec<_>, MarsError>>()?;
    let target = crate::target::for_harness(profile.harness);
    // A server whose `command`/`args` name no directory ships no copy.
    let mcp = input
        .target
        .selected_mcp_for_target(&target_dir)
        .map(|(dir, item)| {
            if item.uses_dir_token() {
                crate::fs::copy_dir_filtered(item.server_dir(), &root.join(dir.native()), &[])?;
            }
            let dirs = profile.plugin_root.mcp_dirs(&dir.native());
            Ok((dirs, item))
        })
        .collect::<Result<Vec<_>, MarsError>>()?;
    let mcp_servers = crate::compiler::config_entries::lower_mcp_servers(&mcp);
    let (hook_entries, omitted_translated_hooks) =
        crate::compiler::config_entries::render::lower_plugin_hooks(
            &hooks,
            target,
            profile.hooks,
            diag,
        );
    (profile.write_config)(
        profile,
        root,
        &mcp_servers,
        &hook_entries,
        input.harnesses,
        diag,
    )?;
    let hook_items = hooks.iter().map(|(_, hook)| *hook).collect::<Vec<_>>();
    let contents = WrittenTreeContents {
        skills: &skill_names,
        agents: &agents,
        hooks: &hook_items,
        mcp_servers: &mcp_servers,
    };
    summary.skills = contents.skills.len();
    summary.hooks = contents.hooks.len();
    summary.mcp_servers = contents.mcp_servers.len();

    finish(profile, root, input.metadata, &contents, diag)?;

    let shipped = input
        .target
        .items
        .values()
        .filter_map(|item| {
            let folder = match item.id.kind {
                ItemKind::Agent => "agents",
                ItemKind::Skill => "skills",
                ItemKind::BootstrapDoc | ItemKind::Hook | ItemKind::McpServer => return None,
            };
            Some((
                format!("{folder}/{}", item.id.name),
                item.source_name.as_str(),
            ))
        })
        .chain(hook_items.iter().map(|hook| {
            (
                format!("hooks/{}", hook.item.def.name),
                hook.item.source_name.as_str(),
            )
        }))
        .chain(
            mcp.iter()
                .map(|(_, item)| (format!("mcp/{}", item.name), item.source_name.as_str())),
        )
        .collect();
    super::provenance::write(root, input, shipped)?;

    normalize_text_tree(root)?;
    Ok(BuiltTree {
        profile,
        components: summary,
        omitted_translated_hooks,
    })
}

#[derive(Default)]
struct ModelFallbackCounts {
    not_package_alias: usize,
    no_deterministic_id: usize,
    /// Agents whose model came from a `model-policies` rule, with the rule's alias.
    via_policy: Vec<(String, String)>,
}

impl ModelFallbackCounts {
    fn record(&mut self, agent: &str, model: &ResolvedModel) {
        if let (true, Some(token)) = (model.from_policy, &model.token) {
            self.via_policy.push((agent.to_string(), token.clone()));
        }
        match model.fallback {
            Some(ModelFallbackReason::NotPackageAlias) => self.not_package_alias += 1,
            Some(ModelFallbackReason::NoDeterministicId) => self.no_deterministic_id += 1,
            None => {}
        }
    }

    fn emit(&self, profile: &TreeProfile, diag: &mut DiagnosticCollector) {
        if !self.via_policy.is_empty() {
            let agents = self
                .via_policy
                .iter()
                .map(|(agent, alias)| format!("{agent} (alias `{alias}`)"))
                .collect::<Vec<_>>()
                .join(", ");
            let (noun, verb) = if self.via_policy.len() == 1 {
                ("agent", "uses")
            } else {
                ("agents", "use")
            };
            diag.info(
                "plugin-model-fallback",
                format!(
                    "{} {noun} {verb} a model-policies fallback model in the {} tree: {agents}",
                    self.via_policy.len(),
                    profile.harness.display_name()
                ),
            );
        }
        let total = self.not_package_alias + self.no_deterministic_id;
        if total == 0 {
            return;
        }
        let agents = if total == 1 { "agent" } else { "agents" };
        let verb = if total == 1 { "uses" } else { "use" };
        let reason = match (self.not_package_alias, self.no_deterministic_id) {
            (0, _) => format!(
                "configured models have no deterministic {} id",
                profile.harness.display_name()
            ),
            (_, 0) => "configured model tokens are not package aliases".to_string(),
            (not_aliases, no_ids) => format!(
                "{not_aliases} model tokens are not package aliases and {no_ids} have no deterministic {} id",
                profile.harness.display_name()
            ),
        };
        diag.info(
            "plugin-model-default",
            format!(
                "{total} {agents} {verb} the {} harness default because {reason}",
                profile.harness.display_name()
            ),
        );
    }
}

fn lower_agent(
    root: &Path,
    item: &TargetItem,
    input: &TreeInput<'_>,
    tree_profile: &TreeProfile,
    installed_skills: &IndexMap<String, String>,
    diag: &mut DiagnosticCollector,
) -> Result<(LoweredAgent, Option<ResolvedModel>), MarsError> {
    let authored_content = std::fs::read_to_string(&item.source_path)?;
    let content = item.rewritten_content.clone().unwrap_or(authored_content);
    // `check_agent_source` already reported the file's diagnostics, so only a file with no
    // fields to lower fails here. The authored frontmatter carries the keys a plugin keeps
    // that no native file would.
    let reading = mars_schema::agent::read(&content);
    let (Some(profile), Some(body)) = (reading.fields, reading.body) else {
        return Err(invalid_item(
            "agent",
            item,
            reading
                .diagnostics
                .first()
                .map_or("unreadable".to_owned(), |d| d.message().to_owned()),
        ));
    };
    let source = mars_schema::frontmatter::parse(&content)
        .map_err(|error| invalid_item("agent", item, error.to_string()))?;

    let overlay_name = (item.source_name == *input.root_source).then_some(item.id.name.as_str());
    let raw_overlay = overlay_name.and_then(|name| input.agent_overlays.get(name));
    let composed = raw_overlay.map(crate::config::ComposedOverlay::from);
    let overlay = composed.as_ref();
    let body_refs = body_reference_map(item, input, installed_skills);
    // A plugin is the package author's, built from its `mars.toml` as published: the
    // author's own project-wide rules are not part of it.
    let mut effective = crate::compiler::effective_native_profile(
        &profile,
        overlay,
        &crate::config::EffectiveProjectConfig::default(),
        input.skill_graph,
    );
    let lowering = crate::compiler::lowering::lowering(tree_profile.harness);
    if lowering.needs_description && effective.description.is_none() {
        diag.warn(
            "native-agent-no-description",
            format!(
                "{} does not load an Agent without a `description`; add one to: {}",
                tree_profile.harness.display_name(),
                item.id.name
            ),
        );
    }
    qualify_agent_skills(&mut effective.skills, installed_skills);
    // Policies apply only to a model the file names, as in native lowering; skip model
    // resolution and model policies altogether when the harness's agent file has no model field.
    let (model, append_instructions) = if lowering.agent.has_model_field() {
        let layer = raw_overlay.and_then(|overlay| {
            crate::config::ListLayer::of(crate::config::ConfigFile::Project, None, overlay)
        });
        let list = crate::build::policy::ModelList::build(&profile, layer.as_slice(), None);
        let model = resolve_model(
            &list,
            tree_profile.harness,
            tree_profile.native_model_aliases,
            input.aliases,
        );
        // `resolve_model` sets only a token that is an alias with a model.
        let named = model
            .token
            .as_deref()
            .and_then(|token| Some((token, name_model(token, input.aliases, &[]).ok()?)));
        let model_ref = named
            .as_ref()
            .map(|(token, named)| crate::build::policy::ModelRef::new(token, named, &[]));
        // A package build has no catalog: only the harness's own levels apply, which is also right
        // for a plugin other people install.
        let empty_cache = crate::models::ModelsCache::default();
        // The manifest's agents and rules; its `[settings]` text is for the author's own launches.
        let mut layers = mars_schema::config_layers::ConfigLayers::default();
        layers.push(
            None,
            None,
            Some(input.settings_policies),
            &IndexMap::new(),
            input.agent_overlays,
        );
        let agent = crate::build::policy::agent_rules(
            overlay_name,
            &profile,
            None,
            item.packages_add.append_instructions.as_ref(),
        );
        let resolved = crate::build::policy::profile_for_model(
            &effective,
            overlay,
            &layers,
            &agent,
            &mars_schema::config_layers::AliasView {
                dependency: input.aliases,
                merged: input.aliases,
                rows: &empty_cache.models,
            },
            model_ref,
            &crate::build::policy::EffortRoute {
                harness: tree_profile.harness,
                catalog: &empty_cache.catalog,
            },
        );
        effective = resolved.profile;
        if let Some(moved) = resolved.effort_moved {
            diag.record_effort_move(
                item.id.name.as_str(),
                tree_profile.harness.as_str(),
                &moved,
                &[],
            );
        }
        (Some(model), resolved.append_instructions)
    } else {
        (None, None)
    };
    let native_model = model
        .as_ref()
        .map_or(&crate::compiler::agents::lower::NativeModel::Clear, |m| {
            &m.native
        });
    let lowered = lower_for_harness(
        tree_profile.harness,
        AgentSource {
            name: item.id.name.as_str(),
            profile: &effective,
            body: &qualify_prose(&body, &body_refs),
            model: native_model,
            append_instructions: append_instructions
                .map(|text| qualify_prose(&text, &body_refs))
                .as_deref(),
            installed_skills: Some(InstalledSkills {
                skill_md: &|skill| {
                    installed_skills
                        .contains_key(skill)
                        .then(|| {
                            std::fs::read_to_string(
                                root.join("skills").join(skill).join("SKILL.md"),
                            )
                            .ok()
                        })
                        .flatten()
                },
                shown_dir: "skills",
                root: &format!("the root of the `{}` plugin", input.metadata.name),
            }),
        },
    );
    diag.record_lossy_fields("agent", item.id.name.as_str(), &lowered.lossy_fields, &[]);

    let lowered = String::from_utf8(lowered.bytes).map_err(|error| {
        MarsError::Internal(format!(
            "{} agent lowering produced invalid UTF-8 for `{}`: {error}",
            tree_profile.harness, item.id.name
        ))
    })?;
    let mut doc = mars_schema::frontmatter::parse(&lowered).map_err(|error| {
        MarsError::Internal(format!(
            "{} agent lowering produced an unreadable agent `{}`: {error}",
            tree_profile.harness, item.id.name
        ))
    })?;
    if let Some(agent_policy) = tree_profile.agents {
        agent_policy(&mut doc, &source, item, diag);
    }

    let agent = LoweredAgent {
        name: item.id.name.to_string(),
        doc,
    };
    Ok((agent, model))
}

fn qualify_agent_skills(
    skills: &mut mars_schema::frontmatter::SkillsSpec,
    references: &IndexMap<String, String>,
) {
    for skill in skills.load.iter_mut().chain(&mut skills.available) {
        if let Some(qualified) = references.get(skill) {
            *skill = qualified.clone();
        }
    }
}

fn write_skill(
    root: &Path,
    item: &TargetItem,
    input: &TreeInput<'_>,
    profile: &TreeProfile,
    installed_skills: &IndexMap<String, String>,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    let destination = root.join("skills").join(item.id.name.as_str());
    crate::compiler::variants::project_skill_for_target(
        &item.source_path,
        &destination,
        Some(profile.harness.as_str()),
        input
            .kept_loadable
            .keeps(item.id.name.as_str(), profile.harness),
        diag,
        item.id.name.as_str(),
    )?;
    let body_refs = body_reference_map(item, input, installed_skills);
    for entry in walkdir::WalkDir::new(&destination).sort_by_file_name() {
        let entry = entry.map_err(|error| MarsError::Internal(error.to_string()))?;
        if !entry.file_type().is_file()
            || entry
                .path()
                .extension()
                .and_then(|extension| extension.to_str())
                != Some("md")
        {
            continue;
        }
        let content = std::fs::read_to_string(entry.path())?;
        let qualified = qualify_body_references(&content, &body_refs)
            .map_err(|error| invalid_item("skill", item, error.to_string()))?;
        if qualified != content {
            std::fs::write(entry.path(), qualified)?;
        }
    }

    let skill_md = destination.join("SKILL.md");
    let qualified = std::fs::read_to_string(&skill_md)?;
    mars_schema::frontmatter::parse(&qualified)
        .map_err(|error| invalid_item("skill", item, error.to_string()))?;
    Ok(())
}

fn other_hook_native_hooks(
    hook: &crate::compiler::hooks::ParsedHookItem,
    target_dir: &str,
) -> Vec<PathBuf> {
    let current = hook
        .native_hook(target_dir)
        .map(|native_hook| &native_hook.file);
    hook.def
        .native_hooks()
        .filter(|(target, _)| *target != target_dir)
        .map(|(_, native_hook)| &native_hook.file)
        .filter(|file| Some(*file) != current)
        .map(PathBuf::from)
        .collect()
}

fn body_reference_map(
    item: &TargetItem,
    input: &TreeInput<'_>,
    installed_skills: &IndexMap<String, String>,
) -> IndexMap<String, String> {
    let mut references = installed_skills.clone();
    for (original, installed) in input
        .rename_index
        .references(&item.source_name, ItemKind::Skill)
    {
        if let Some(qualified) = installed_skills.get(&installed) {
            references.insert(original, qualified.clone());
        }
    }
    references.retain(|from, to| from != to);
    references
}

fn emit_agent_parse_diagnostics(
    item: &TargetItem,
    findings: &[mars_schema::diagnostic::SchemaDiagnostic],
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    for finding in findings {
        let message = format!("agent `{}`: {}", item.id.name, finding.message());
        if finding.is_error() {
            return Err(invalid_item("agent", item, message));
        }
        diag.warn("plugin-agent-schema", message);
    }
    Ok(())
}

fn warn_relative_mcp_args(
    items: &[&crate::compiler::mcp::ParsedMcpItem],
    diag: &mut DiagnosticCollector,
) {
    for item in items {
        let McpTransport::Stdio { args, .. } = &item.def.transport else {
            continue;
        };
        for arg in args {
            if ["./", "../", ".\\", "..\\"]
                .iter()
                .any(|prefix| arg.starts_with(prefix))
            {
                diag.warn(
                    "plugin-mcp-relative-path",
                    format!(
                        "MCP server `{}` from `{}` has package-relative argument `{arg}`; plugin roots are not rewritten",
                        item.name, item.source_name
                    ),
                );
            }
        }
    }
}

fn warn_terms_in_tree(
    root: &Path,
    display_prefix: &str,
    terms: &TermSet,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    warn_terms_in_tree_excluding(root, display_prefix, &[], terms, diag)
}

fn warn_terms_in_tree_excluding(
    root: &Path,
    display_prefix: &str,
    excluded_top_level: &[&str],
    terms: &TermSet,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() != 1
                || entry
                    .file_name()
                    .to_str()
                    .is_none_or(|name| !excluded_top_level.contains(&name))
        })
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.into_path())
        .collect();
    files.sort_by_key(|path| crate::hash::portable_relative(root, path));

    for path in files {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let relative = crate::hash::portable_relative(root, &path)
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let display = if relative.is_empty() {
            display_prefix.to_string()
        } else {
            format!("{display_prefix}/{relative}")
        };
        warn_terms_in_content(&display, &content, terms, diag);
    }
    Ok(())
}

fn warn_terms_in_content(
    display_path: &str,
    content: &str,
    terms: &TermSet,
    diag: &mut DiagnosticCollector,
) {
    // A consumer namespace is kept for its own consumer and never reaches a tree, so the scan
    // reads only what the package ships.
    let content = mars_schema::harness_overrides::mask_consumer_namespaces(content);
    for (index, line) in content.lines().enumerate() {
        let lower = line.to_lowercase();
        if let Some((position, _)) = terms
            .lowercase
            .iter()
            .enumerate()
            .find(|(_, term)| lower.contains(term.as_str()))
        {
            diag.warn(
                "plugin-term",
                format!(
                    "{display_path}:{} mentions {:?}",
                    index + 1,
                    terms.terms[position]
                ),
            );
        }
    }
}

fn normalize_text_tree(root: &Path) -> Result<(), MarsError> {
    for entry in walkdir::WalkDir::new(root).sort_by_file_name() {
        let entry = entry.map_err(|error| MarsError::Internal(error.to_string()))?;
        if !entry.file_type().is_file() {
            continue;
        }
        if entry
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
            })
        {
            continue;
        }
        let bytes = std::fs::read(entry.path())?;
        let Ok(content) = String::from_utf8(bytes) else {
            continue;
        };
        let mut normalized = content.replace("\r\n", "\n").replace('\r', "\n");
        if entry
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            == Some("json")
            && !normalized.ends_with('\n')
        {
            normalized.push('\n');
        }
        if normalized != content {
            std::fs::write(entry.path(), normalized)?;
        }
    }
    Ok(())
}

fn invalid_item(kind: &str, item: &TargetItem, message: String) -> MarsError {
    MarsError::Config(ConfigError::Invalid {
        message: format!(
            "plugin {kind} `{}` from `{}` is invalid: {message}",
            item.id.name, item.source_name
        ),
    })
}
