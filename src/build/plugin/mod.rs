//! Build installable harness plugin trees from a package's publish graph.

mod inspect;
mod metadata;
mod model;
pub mod output;
mod provenance;
mod references;
mod root_files;
mod spec;
mod support;
mod tree;

pub(crate) use inspect::inspect_validated;
pub use inspect::{
    PluginBuilderState, PluginDirectoryState, PluginInputsState, PluginOutputState,
    PluginRootFileState, PluginVersionState, inspect,
};

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::Serialize;

use crate::config::{
    Config, EffectiveConfig, EffectiveDependency, EffectiveProjectConfig, Settings, SourceSpec,
};
use crate::diagnostic::{Diagnostic, DiagnosticCollector, DiagnosticLevel, LossinessMode};
use crate::error::{ConfigError, MarsError};
use crate::fs::{PackageEntryKind, PackageRoot, WalkFilter};
use crate::resolve::{PublishLens, ResolveOptions};
use crate::types::{SourceId, SourceName};
use mars_schema::filter::FilterMode;
use mars_schema::names::RenameMap;
use mars_schema::plugin_metadata::{PluginSentinel, ResolvedDependency, SENTINEL_SCHEMA_VERSION};

use metadata::PackageMetadata;

#[derive(Debug)]
pub enum PluginBuildDestination {
    Configured,
    Out(PathBuf),
}

impl PluginBuildDestination {
    fn resolve(
        &self,
        package_root: &Path,
        configured_dir: Option<&Path>,
    ) -> Result<PathBuf, MarsError> {
        let configured = configured_dir
            .map(|dir| configured_output_path(package_root, dir))
            .transpose()?;
        match self {
            Self::Configured => configured.ok_or_else(|| MarsError::InvalidRequest {
                message: "a configured plugin build needs a [plugin] table in mars.toml"
                    .to_string(),
            }),
            Self::Out(path) => {
                let out = std::path::absolute(path)?;
                if configured
                    .as_ref()
                    .map(|configured| paths_resolve_equal(&out, configured))
                    .transpose()?
                    .unwrap_or(false)
                {
                    return Err(MarsError::InvalidRequest {
                        message: format!(
                            "--out {} resolves to [plugin].dir; omit --out for a configured build",
                            path.display()
                        ),
                    });
                }
                Ok(out)
            }
        }
    }
}

pub(crate) fn configured_output_path(
    package_root: &Path,
    dir: &Path,
) -> Result<PathBuf, MarsError> {
    crate::config::validate_plugin_dir(dir)?;
    let package_root = crate::fs::canonicalize_existing_prefix(package_root)?;
    let output = std::path::absolute(package_root.join(dir))?;
    let identity = crate::fs::canonicalize_existing_prefix(&output)?;
    if identity == package_root || !identity.starts_with(&package_root) {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "[plugin].dir `{}` must resolve inside the package root",
                dir.display()
            ),
        });
    }
    let canonical_relative = identity
        .strip_prefix(&package_root)
        .expect("contained plugin output has a package-relative path");
    crate::config::validate_plugin_dir(canonical_relative)?;
    Ok(output)
}

fn paths_resolve_equal(left: &Path, right: &Path) -> Result<bool, MarsError> {
    Ok(crate::fs::canonicalize_existing_prefix(left)?
        == crate::fs::canonicalize_existing_prefix(right)?)
}

pub(crate) struct PluginBuildRequest {
    pub package_root: PathBuf,
    pub destination: PluginBuildDestination,
    pub metadata: PackageMetadata,
    pub version: Option<String>,
    pub lossiness_mode: LossinessMode,
}

#[derive(Debug, Serialize)]
pub struct PluginBuildReport {
    pub plugin_name: String,
    pub version: String,
    pub trees: Vec<PluginTreeReport>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Serialize)]
pub struct PluginTreeReport {
    pub tree: &'static str,
    pub output: PathBuf,
    #[serde(flatten)]
    pub components: PluginComponents,
}

pub struct StagedPluginBuild {
    output: output::StagedPlugin,
    root_files: root_files::RootFilePlan,
    report: PluginBuildReport,
}

impl StagedPluginBuild {
    pub fn touched_root_files(&self) -> Vec<PathBuf> {
        self.root_files.touched_paths()
    }

    pub(crate) fn deleted_root_files(&self) -> Vec<PathBuf> {
        self.root_files.deleted_paths()
    }

    pub(crate) fn created_root_directories(&self) -> Vec<PathBuf> {
        self.root_files.created_directories()
    }

    pub fn publish(mut self) -> Result<PluginBuildReport, MarsError> {
        // Replace the tree and sentinel first: that step is a rename swap, so it
        // either completes or restores the previous tree, and a failure there
        // leaves the package's root files untouched. Root files are rewritten
        // after, and the new sentinel records the hashes it replaces, so an
        // interrupted second step is recovered by the next build instead of
        // refused. Once they are written the record is stale, and leaving it
        // would make the next no-change build rewrite the sentinel.
        self.output.publish()?;
        root_files::apply(&self.root_files)?;
        self.output
            .clear_recovery_records(self.root_files.retired_directories())?;
        Ok(self.report)
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct PluginComponents {
    pub agents: usize,
    pub skills: usize,
    pub hooks: usize,
    pub mcp_servers: usize,
}

pub(crate) fn validate_plugin_build(config: &Config) -> Result<PackageMetadata, ConfigError> {
    metadata::validate(config)
}

pub(crate) fn build_plugin(request: &PluginBuildRequest) -> Result<PluginBuildReport, MarsError> {
    stage_plugin(request)?.publish()
}

pub(crate) fn stage_plugin(request: &PluginBuildRequest) -> Result<StagedPluginBuild, MarsError> {
    let mut diag = DiagnosticCollector::with_lossiness_mode(request.lossiness_mode)
        .rerun_verbose_with("mars build plugin --verbose");
    match stage_plugin_inner(request, &mut diag) {
        Ok(staged) => Ok(staged),
        Err(source) => {
            let diagnostics = diag.drain();
            if diagnostics.is_empty() {
                Err(source)
            } else {
                Err(MarsError::WithDiagnostics {
                    diagnostics,
                    source: Box::new(source),
                })
            }
        }
    }
}

fn stage_plugin_inner(
    request: &PluginBuildRequest,
    diag: &mut DiagnosticCollector,
) -> Result<StagedPluginBuild, MarsError> {
    let package_root =
        dunce::canonicalize(&request.package_root).map_err(|source| MarsError::Io {
            operation: "resolve plugin package root".to_string(),
            path: request.package_root.clone(),
            source,
        })?;
    let authored = std::sync::Arc::new(crate::package_prepare::prepare_authored(
        &package_root,
        mars_schema::prepare::PrepareContext::Package,
        None,
        diag,
    )?);
    diag.fail_on_errors()?;
    let lens = PublishLens::from_prepared_manifest(
        &package_root,
        authored
            .manifest
            .as_ref()
            .map(|manifest| manifest.normalized_bytes.as_slice()),
    )?;
    let manifest = lens.manifest.as_ref().ok_or_else(|| {
        MarsError::Config(ConfigError::Invalid {
            message: format!(
                "{} is not a publishable package: mars.toml needs a [package] table",
                package_root.display()
            ),
        })
    })?;
    let mut metadata = request.metadata.clone();
    if let Some(version) = &request.version {
        metadata.version.clone_from(version);
    }
    let package = manifest
        .package
        .as_ref()
        .expect("PackageMetadata validates the package table");
    let out_dir = request.destination.resolve(
        &package_root,
        manifest.plugin.as_ref().map(|_| metadata.dir.as_path()),
    )?;
    let plugin_name = metadata.name.clone();
    let root_source = SourceName::from(package.name.clone());
    let profiles = requested_tree_profiles(&metadata.harnesses);

    let graph_staging = crate::fs::temp_dir()?;
    let effective = implicit_consumer_config(&lens, &root_source, &profiles)?;
    let resolve_options = ResolveOptions::default()
        .with_prepared_source(root_source.clone(), std::sync::Arc::clone(&authored));
    let mut graph = crate::resolve::resolve_publish_graph_from_config(
        &lens,
        &effective,
        &resolve_options,
        diag,
    )?;
    diag.fail_on_errors()?;
    crate::staging::materialize_prepared_graph(
        &mut graph,
        &effective,
        &graph_staging.path().join("resolve"),
        diag,
    )?;
    // No previous install to keep: an invalid dependency hook is left out with a warning.
    let built_target =
        crate::sync::build_target_state(&graph, &effective, &root_source, None, diag, |_, _| {
            Ok(Vec::new())
        })?;
    let mut prepared_target = crate::sync::apply_target_renames(
        built_target,
        &graph,
        // The plugin root is a graph node, so its own `[package.tools]` arrives from there.
        &mars_schema::tool_rule_map::ToolRuleMap::default(),
        diag,
    )?;
    // The author's `[agents.<name>]` is about the package's own agents, as in `tree::lower_agent`.
    let own_overlay = |item: &crate::sync::target::TargetItem| {
        (item.source_name == root_source)
            .then(|| manifest.agents.get(item.id.name.as_str())?.skills.as_ref())
            .flatten()
    };
    // A plugin build has no project-local items (its root is a graph node) and carries no
    // provided skills, so it passes no installed record: every ref is judged by what the graph
    // ships.
    crate::sync::validate::validate_skill_refs(
        &prepared_target.target,
        &graph,
        None,
        &crate::sync::validate::OwnSource {
            dir: package_root.clone(),
            declared: None,
        },
        &std::collections::HashSet::new(),
        &crate::sync::validate::ConfigSkills {
            dependencies: &effective.dependencies,
            overlay: &own_overlay,
            file: &|_, _| {
                (
                    crate::config::ConfigFile::Project,
                    crate::layout::CONFIG_FILE.to_string(),
                )
            },
        },
        diag,
    );
    crate::sync::validate::report_skill_graph(&prepared_target.target, &graph, &package_root, diag);
    // The plugin ships the installed tree, so its skills' links, the root's among them, are
    // judged the way a sync judges them.
    crate::sync::validate::report_skill_links(&prepared_target.target, &graph, &[], diag);
    let copies: Vec<_> = profiles
        .iter()
        .map(|profile| (profile.harness.as_str(), None))
        .collect();
    crate::sync::validate::report_skill_variants(&prepared_target.target, &graph, &copies, diag)?;
    materialize_rewritten_skills(&mut prepared_target.target)?;

    let aliases = crate::models::merged_model_aliases(&graph, &effective, diag);
    let terms = tree::TermSet::new(package.requires_meridian.is_some());
    let tree_harnesses: Vec<_> = profiles.iter().map(|profile| profile.harness).collect();
    let skill_graph =
        crate::compiler::skills::graph::SkillGraphs::new(&prepared_target.target).for_project;
    let kept_loadable = crate::compiler::skills::kept_loadable::KeptLoadable::for_plugin(
        &prepared_target.target,
        &skill_graph,
        &tree_harnesses,
        own_overlay,
    );
    kept_loadable.report(diag);
    let tree_input = tree::TreeInput {
        metadata: &metadata,
        root_source: &root_source,
        agent_overlays: &manifest.agents,
        settings_policies: manifest.settings.model_policies(),
        aliases: &aliases,
        graph: &graph,
        target: &prepared_target.target,
        kept_loadable: &kept_loadable,
        skill_graph: &skill_graph,
        rename_index: &prepared_target.rename_index,
        terms: &terms,
        harnesses: &metadata.harnesses,
    };
    tree::check_sources(&tree_input, &profiles, diag)?;
    let (staged_output, (built_trees, diagnostics, root_file_plan)) =
        output::stage(&out_dir, |staging| {
            let inputs_hash = plugin_inputs_hash_from_prepared(&package_root, &authored)?;
            let mut built_trees = Vec::with_capacity(profiles.len());
            for profile in &profiles {
                let tree_root = staging.join(profile.key);
                built_trees.push(tree::write_tree(&tree_root, &tree_input, profile, diag)?);
            }
            support::emit(
                &metadata.harnesses,
                &prepared_target.target,
                &built_trees,
                diag,
            );
            let root_file_plan = root_files::plan(
                &package_root,
                &out_dir,
                staging,
                &request.destination,
                &metadata,
                &metadata.harnesses,
                diag,
            )?;
            let collected = diag.drain();
            if let Err(error) = fail_on_diagnostic_errors(&collected) {
                diag.extend(collected);
                return Err(error);
            }
            Ok((
                PluginSentinel {
                    schema_version: SENTINEL_SCHEMA_VERSION,
                    mars_version: crate::plugin_metadata::MARS_VERSION.to_string(),
                    plugin_name: plugin_name.clone(),
                    version: metadata.version.clone(),
                    inputs_hash,
                    dependencies: resolved_dependency_identities(&graph, &root_source),
                    files: std::collections::BTreeMap::new(),
                    root_files: root_file_plan.root_files.clone(),
                    root_files_previous: root_file_plan.root_files_previous.clone(),
                    root_directories: root_file_plan.root_directories.clone(),
                },
                (built_trees, collected, root_file_plan),
            ))
        })?;

    let trees = built_trees
        .into_iter()
        .map(|built| PluginTreeReport {
            tree: built.profile.key,
            output: out_dir.join(built.profile.key),
            components: built.components,
        })
        .collect();

    Ok(StagedPluginBuild {
        output: staged_output,
        root_files: root_file_plan,
        report: PluginBuildReport {
            plugin_name,
            version: metadata.version,
            trees,
            diagnostics,
        },
    })
}

fn materialize_rewritten_skills(
    target: &mut crate::sync::target::TargetState,
) -> Result<(), MarsError> {
    for item in target.items.values_mut() {
        if item.id.kind != mars_schema::item::ItemKind::Skill {
            continue;
        }
        if item.is_flat_skill {
            for excluded in crate::fs::FLAT_SKILL_EXCLUDED_TOP_LEVEL {
                crate::platform::fs::safe_remove(&item.source_path.join(excluded))?;
            }
        }
        let Some(content) = item.rewritten_content.take() else {
            continue;
        };
        crate::fs::atomic_write_preserving_permissions(
            &item.source_path.join("SKILL.md"),
            content.as_bytes(),
        )?;
    }
    Ok(())
}

fn requested_tree_profiles(
    harnesses: &[&'static spec::PluginHarnessSpec],
) -> Vec<&'static spec::TreeProfile> {
    spec::trees()
        .filter(|profile| {
            harnesses
                .iter()
                .any(|harness| harness.tree.key == profile.key)
        })
        .collect()
}

fn implicit_consumer_config(
    lens: &PublishLens,
    root_source: &SourceName,
    profiles: &[&'static spec::TreeProfile],
) -> Result<EffectiveConfig, MarsError> {
    let package_root = dunce::canonicalize(lens.package_root())?;
    let source_id = SourceId::path_with_subpath(lens.package_root(), &package_root, None)?;
    let mut dependencies = IndexMap::from([(
        root_source.clone(),
        EffectiveDependency {
            declared_source_id: source_id.clone(),
            source_id,
            spec: SourceSpec::Path(package_root),
            subpath: None,
            filter: FilterMode::All,
            rename: RenameMap::new(),
            dialect: None,
            items_only: false,
        },
    )]);
    // A plugin is built as its author's own project syncs, so the package's entries are also the
    // consumer's own: their `exclude` blocks an item an Agent's skill ref would pull in, their
    // `rename` applies, and their packages are direct, which ships their `local` MCP servers.
    for (source_name, dependency) in &lens.effective.dependencies {
        // Keep the building package as the root if a malformed manifest reuses
        // its package name; the resolver can then report the self-dependency.
        dependencies
            .entry(source_name.clone())
            .or_insert_with(|| dependency.clone());
    }
    Ok(EffectiveConfig {
        dependencies,
        project: EffectiveProjectConfig {
            settings: Settings {
                targets: Some(
                    profiles
                        .iter()
                        .map(|profile| profile.harness.target_dir())
                        .collect(),
                ),
                ..Settings::default()
            },
            ..lens.effective.project.clone()
        },
    })
}

fn fail_on_diagnostic_errors(diagnostics: &[Diagnostic]) -> Result<(), MarsError> {
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.level == DiagnosticLevel::Error)
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(MarsError::Config(ConfigError::Invalid {
            message: errors.join("\n"),
        }))
    }
}

pub(crate) fn plugin_inputs_hash(package_root: &Path) -> Result<String, MarsError> {
    let mut diag = DiagnosticCollector::new();
    let prepared = crate::package_prepare::prepare_authored(
        package_root,
        mars_schema::prepare::PrepareContext::Package,
        None,
        &mut diag,
    )?;
    diag.fail_on_errors()?;
    plugin_inputs_hash_from_prepared(package_root, &prepared)
}

fn plugin_inputs_hash_from_prepared(
    package_root: &Path,
    prepared: &mars_schema::prepare::Prepared,
) -> Result<String, MarsError> {
    let mut entries = std::collections::BTreeMap::new();
    let manifest_path = package_root.join("mars.toml");
    let package = PackageRoot::open(package_root, &package_root.display().to_string())?;
    let raw_manifest = package.read_to_string(&manifest_path)?;
    let mut manifest: toml::Value = toml::from_str(&raw_manifest).map_err(ConfigError::Parse)?;
    if let Some(package) = manifest
        .get_mut("package")
        .and_then(toml::Value::as_table_mut)
    {
        package.remove("version");
    }
    for table_name in [
        "package",
        "plugin",
        "dependencies",
        "models",
        "skills",
        "agents",
    ] {
        if let Some(value) = manifest.get(table_name) {
            let value = serde_json::to_value(value).map_err(|error| {
                MarsError::Internal(format!("failed to fingerprint [{table_name}]: {error}"))
            })?;
            let bytes = serde_json::to_vec(&canonical_json(value)).map_err(|error| {
                MarsError::Internal(format!("failed to fingerprint [{table_name}]: {error}"))
            })?;
            entries.insert(
                format!("@config/{table_name}"),
                crate::hash::hash_bytes(&bytes),
            );
        }
    }

    let mut diag = DiagnosticCollector::new();
    let mut items =
        crate::discover::discover_binary_owned_items(package_root, None, None, false, &mut diag)?;
    items.extend(
        prepared.definitions.iter().map(|definition| {
            crate::discover::definition_item(definition, &definition.source_path)
        }),
    );
    let filter = crate::fs::TreeIgnoreFilter::for_package(package_root);
    for input in crate::staging::publish_inputs_for_items(package_root, &items, true, &mut diag)? {
        let source = package_root.join(&input.relative);
        let relative = crate::hash::portable_relative(package_root, &source).ok_or_else(|| {
            MarsError::InvalidRequest {
                message: format!(
                    "plugin input path must be valid Unicode and remain under the package root: {}",
                    source.display()
                ),
            }
        })?;
        for kind in &input.item_kinds {
            entries.insert(
                format!("@inventory/{kind}/{relative}"),
                crate::hash::hash_bytes(kind.to_string().as_bytes()),
            );
        }
        // Skill files come from `prepared` below so build and fingerprint share one walker.
        if input
            .item_kinds
            .iter()
            .all(|kind| *kind == mars_schema::item::ItemKind::Skill)
        {
            continue;
        }
        if std::fs::metadata(&source)?.is_dir() {
            let filter = WalkFilter {
                rules: &filter,
                prefix: &relative,
                scope: None,
            };
            for entry in package.walk(&source, &filter, &mut diag)? {
                if entry.kind == PackageEntryKind::File {
                    let path = source.join(&entry.relative);
                    fingerprint_authored_file(&package, package_root, &path, &mut entries)?;
                }
            }
        } else {
            fingerprint_authored_file(&package, package_root, &source, &mut entries)?;
        }
    }
    let has_flat_skill = prepared.definitions.iter().any(|definition| {
        definition.kind == mars_schema::item::DefinitionKind::Skill
            && definition.source_path == "SKILL.md"
    });
    let flat_excluded = if has_flat_skill {
        crate::staging::flat_skill_publish_exclusions(package_root)?
    } else {
        Vec::new()
    };
    for definition in &prepared.definitions {
        if definition.kind == mars_schema::item::DefinitionKind::Skill {
            fingerprint_authored_file(
                &package,
                package_root,
                &package_root.join(&definition.source_path),
                &mut entries,
            )?;
        }
    }
    for payload in &prepared.payload {
        let relative = Path::new(&payload.source_path);
        if flat_excluded
            .iter()
            .any(|excluded| relative.starts_with(excluded))
        {
            continue;
        }
        fingerprint_authored_file(
            &package,
            package_root,
            &package_root.join(relative),
            &mut entries,
        )?;
    }
    Ok(crate::hash::hash_file_manifest(
        entries.into_iter().collect(),
    ))
}

fn fingerprint_authored_file(
    package: &PackageRoot,
    package_root: &Path,
    path: &Path,
    entries: &mut std::collections::BTreeMap<String, String>,
) -> Result<(), MarsError> {
    let relative = crate::hash::portable_relative(package_root, path).ok_or_else(|| {
        MarsError::InvalidRequest {
            message: format!(
                "plugin input path must be valid Unicode and remain under the package root: {}",
                path.display()
            ),
        }
    })?;
    let bytes = package.read(path)?;
    let normalized = std::str::from_utf8(&bytes).map_or(
        std::borrow::Cow::Borrowed(bytes.as_slice()),
        |content| {
            std::borrow::Cow::Owned(
                content
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .into_bytes(),
            )
        },
    );
    entries.insert(
        format!("@source/{relative}"),
        crate::hash::hash_bytes(&normalized),
    );
    Ok(())
}

fn canonical_json(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(canonical_json).collect())
        }
        serde_json::Value::Object(values) => {
            let sorted: std::collections::BTreeMap<_, _> = values
                .into_iter()
                .map(|(key, value)| (key, canonical_json(value)))
                .collect();
            serde_json::to_value(sorted).expect("JSON values serialize infallibly")
        }
        scalar => scalar,
    }
}

fn resolved_dependency_identities(
    graph: &crate::resolve::ResolvedGraph,
    root_source: &SourceName,
) -> std::collections::BTreeMap<String, ResolvedDependency> {
    let mut dependencies = std::collections::BTreeMap::new();
    for source_name in &graph.order {
        if source_name == root_source {
            continue;
        }
        let resolved = resolved_dependency(&graph.nodes[source_name]);
        if resolved.version.is_none() && resolved.commit.is_none() {
            continue;
        }
        dependencies.insert(source_name.to_string(), resolved);
    }
    dependencies
}

fn resolved_dependency(node: &crate::resolve::ResolvedNode) -> ResolvedDependency {
    let resolved = &node.resolved_ref;
    ResolvedDependency {
        version: resolved
            .version
            .as_ref()
            .map(ToString::to_string)
            .or_else(|| resolved.version_tag.clone())
            .or_else(|| {
                node.manifest
                    .as_ref()
                    .map(|manifest| manifest.package.version.clone())
            })
            // A manifest without a version reads as an empty one.
            .filter(|version| !version.is_empty()),
        commit: resolved.commit.as_ref().map(ToString::to_string),
    }
}
