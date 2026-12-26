//! Filesystem projection of crate-owned prepared packages.
//!
//! Schema classification, discovery, normalization, and reading happen in
//! `mars-schema`; this module only copies prepared bytes and binary-owned payload.

mod overlay;
mod publish;

pub(crate) use publish::{
    flat_skill_publish_exclusions, inputs_for_items as publish_inputs_for_items,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::config::SkillOverlay;
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::fs::{PackageEntryKind, PackageRoot, WalkFilter};
use crate::platform::cache::safe_component;
use crate::resolve::RootedSourceRef;
use crate::sync::target::{RenamableKind, name_item};
use crate::types::SourceName;
use mars_schema::frontmatter::Frontmatter;
use mars_schema::item::ItemKind;

pub(crate) use overlay::{apply_skill_overlay, skill_source_name};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HookSurfaceState {
    Readable,
    Unreadable {
        hook_names: std::collections::BTreeSet<String>,
    },
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn materialize_prepared_rooted(
    source_name: &SourceName,
    rooted: RootedSourceRef,
    prepared: Arc<mars_schema::prepare::Prepared>,
    skill_overrides: &IndexMap<String, SkillOverlay>,
    installed_name: &dyn Fn(&str) -> String,
    staging_root: &Path,
    clean_export: bool,
    diag: &mut DiagnosticCollector,
) -> Result<(RootedSourceRef, HookSurfaceState), MarsError> {
    let destination = staging_dir_for(staging_root, source_name);
    materialize_prepared_tree(
        source_name,
        &rooted.authored_root,
        &destination,
        &prepared,
        skill_overrides,
        installed_name,
        clean_export,
        diag,
    )?;
    let hook_surface = detect_unreadable_hook_surface(&destination, source_name.as_str(), diag)?;
    Ok((
        RootedSourceRef {
            checkout_root: rooted.checkout_root,
            authored_root: rooted.authored_root,
            package_root: destination,
            plugin: rooted.plugin,
        },
        hook_surface,
    ))
}

pub(crate) fn materialize_prepared_graph(
    graph: &mut crate::resolve::ResolvedGraph,
    effective: &crate::config::EffectiveConfig,
    staging_root: &Path,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    for (source_name, node) in &mut graph.nodes {
        let prepared = &node.prepared;
        let entry = effective
            .dependencies
            .get(source_name)
            .map(|dependency| &dependency.rename);
        // An unusable `rename` in the config fails the sync where the target is built.
        let installed_name = |slug: &str| {
            name_item(
                RenamableKind::Skill,
                slug,
                entry,
                source_name,
                &graph.selection.renames,
            )
            .map_or_else(|_| slug.to_string(), |(name, ..)| name.to_string())
        };
        let clean_export = node.fetch_url.is_some();
        let (rooted, _) = materialize_prepared_rooted(
            source_name,
            node.rooted_ref.clone(),
            Arc::clone(prepared),
            &effective.project.skills,
            &installed_name,
            staging_root,
            clean_export,
            diag,
        )?;
        node.rooted_ref = rooted;
    }
    Ok(())
}

/// Copy an author's package as a consumer's sync would, and throw the copy away: what `mars check`
/// passes, an install can read.
pub(crate) fn try_materialize(
    authored_root: &Path,
    prepared: &mars_schema::prepare::Prepared,
) -> Result<(), MarsError> {
    let staging = tempfile::TempDir::new()?;
    materialize_prepared_tree(
        &SourceName::from("this package"),
        authored_root,
        &staging.path().join("package"),
        prepared,
        &IndexMap::new(),
        &str::to_owned,
        false,
        &mut DiagnosticCollector::new(),
    )
}

#[allow(clippy::too_many_arguments)]
fn materialize_prepared_tree(
    source_name: &SourceName,
    authored_root: &Path,
    destination: &Path,
    prepared: &mars_schema::prepare::Prepared,
    skill_overrides: &IndexMap<String, SkillOverlay>,
    installed_name: &dyn Fn(&str) -> String,
    clean_export: bool,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    if destination.symlink_metadata().is_ok() {
        crate::platform::fs::safe_remove(destination)?;
    }
    fs::create_dir_all(destination)?;
    let package = PackageRoot::open(authored_root, source_name.as_str())?;
    if let Some(manifest) = &prepared.manifest {
        fs::write(
            destination.join(&manifest.output_path),
            &manifest.normalized_bytes,
        )?;
    }
    for definition in &prepared.definitions {
        let mut bytes = definition.normalized_bytes.clone();
        if definition.kind == mars_schema::item::DefinitionKind::Skill {
            let logical = authored_root.join(&definition.source_path);
            // Keys are the names the user sees installed, after any rename.
            if let Some(overlay) =
                skill_source_name(&logical, authored_root, Some(source_name.as_ref()))
                    .and_then(|slug| skill_overrides.get(&installed_name(&slug)))
                && let Ok(text) = std::str::from_utf8(&bytes)
                && let Ok(frontmatter) = Frontmatter::parse(text)
            {
                let (frontmatter, changed) = apply_skill_overlay(&frontmatter, overlay);
                if changed {
                    bytes = frontmatter.render().into_bytes();
                }
            }
        }
        let output = destination.join(&definition.output_path);
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(output, bytes)?;
    }
    for payload in &prepared.payload {
        package.copy(
            &authored_root.join(&payload.source_path),
            &destination.join(&payload.output_path),
        )?;
    }
    // Translated MCP servers go where authored ones live; prepare has already left out any server
    // the package also ships under `mcp/<name>/`, so these never share a directory with one.
    for server in &prepared.mcp_servers {
        let output = destination.join(&server.output_path);
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(output, &server.normalized_bytes)?;
    }
    let filter = if clean_export {
        crate::fs::TreeIgnoreFilter::clean_export()
    } else {
        crate::fs::TreeIgnoreFilter::for_package(authored_root)
    };
    let copy_subtree = |relative: &Path, diag: &mut DiagnosticCollector| {
        let folder = authored_root.join(relative);
        if !folder.is_dir() {
            return Ok(());
        }
        let filter = WalkFilter {
            rules: &filter,
            prefix: &crate::fs::ignore::slash_relative(relative),
            scope: None,
        };
        copy_folder(
            &package,
            &folder,
            &destination.join(relative),
            &filter,
            diag,
        )
    };
    for relative in ["hooks", "mcp"] {
        copy_subtree(Path::new(relative), diag)?;
    }
    for item in crate::discover::discover_bootstrap_surfaces(
        authored_root,
        source_name.as_str(),
        clean_export,
        diag,
    )? {
        copy_subtree(&item.source_path, diag)?;
    }
    for relative in crate::discover::SOURCE_MANIFEST_PATHS {
        let source = authored_root.join(relative);
        if source.is_file() {
            package.copy(&source, &destination.join(relative))?;
        }
    }
    Ok(())
}

fn copy_folder(
    package: &PackageRoot,
    folder: &Path,
    destination: &Path,
    filter: &WalkFilter<'_>,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    fs::create_dir_all(destination)?;
    for entry in package.walk(folder, filter, diag)? {
        let output = destination.join(&entry.relative);
        match entry.kind {
            PackageEntryKind::Directory => fs::create_dir_all(output)?,
            PackageEntryKind::File => package.copy(&entry.source, &output)?,
        }
    }
    Ok(())
}

/// Stage a local `.mars-src` hook, MCP server, or bootstrap doc directory into the ephemeral
/// staging root, filtering with the project's shared `TreeIgnoreFilter`. `source_root` is the
/// folder the item was found under, which its links may not leave.
pub(crate) fn materialize_local_dir(
    project_root: &Path,
    source_root: &Path,
    item_dir: &Path,
    staging_root: &Path,
    item_key: &str,
    filter: &crate::fs::TreeIgnoreFilter,
) -> Result<PathBuf, MarsError> {
    let destination = staging_root.join("_local").join(safe_component(item_key));
    if destination.symlink_metadata().is_ok() {
        crate::platform::fs::safe_remove(&destination)?;
    }
    let prefix = item_dir
        .strip_prefix(project_root)
        .map(crate::fs::ignore::slash_relative)
        .unwrap_or_default();
    copy_folder(
        &PackageRoot::open(source_root, &source_root.display().to_string())?,
        item_dir,
        &destination,
        &WalkFilter {
            rules: filter,
            prefix: &prefix,
            scope: (!prefix.is_empty()).then_some(prefix.as_str()),
        },
        &mut DiagnosticCollector::new(),
    )?;
    Ok(destination)
}

pub(crate) fn materialize_local_prepared(
    project_root: &Path,
    item: &crate::local_source::LocalDiscoveredItem,
    skill_overrides: &IndexMap<String, SkillOverlay>,
    staging_root: &Path,
    item_key: &str,
    excluded_paths: &[PathBuf],
    filter: &crate::fs::TreeIgnoreFilter,
) -> Result<PathBuf, MarsError> {
    let crate::local_source::LocalItemContent::Prepared {
        definition,
        payload,
    } = &item.content
    else {
        return materialize_local_dir(
            project_root,
            &item.root,
            &item.disk_path(),
            staging_root,
            item_key,
            filter,
        );
    };

    let destination = staging_root.join("_local").join(safe_component(item_key));
    if destination.symlink_metadata().is_ok() {
        crate::platform::fs::safe_remove(&destination)?;
    }
    fs::create_dir_all(&destination)?;

    let mut definition_bytes = definition.normalized_bytes.clone();
    if item.discovered.id.kind == ItemKind::Skill
        && let Some(overlay) = skill_overrides.get(item.discovered.id.name.as_str())
        && let Ok(text) = std::str::from_utf8(&definition_bytes)
        && let Ok(frontmatter) = Frontmatter::parse(text)
    {
        let (frontmatter, changed) = apply_skill_overlay(&frontmatter, overlay);
        if changed {
            definition_bytes = frontmatter.render().into_bytes();
        }
    }
    let result = match item.discovered.id.kind {
        ItemKind::Agent => {
            let name = Path::new(&definition.output_path)
                .file_name()
                .expect("agent output has a filename");
            let path = destination.join(name);
            fs::write(&path, definition_bytes)?;
            path
        }
        ItemKind::Skill => {
            fs::write(destination.join("SKILL.md"), definition_bytes)?;
            let package = PackageRoot::open(&item.root, &item.root.display().to_string())?;
            for payload in payload {
                let relative = PathBuf::from(&payload.source_path);
                let relative = if item.discovered.source_path == Path::new(".") {
                    relative
                } else {
                    relative
                        .strip_prefix(&item.discovered.source_path)
                        .expect("skill payload belongs to selected skill")
                        .to_path_buf()
                };
                if excluded_paths
                    .iter()
                    .any(|excluded| relative.starts_with(excluded))
                {
                    continue;
                }
                package.copy(
                    &item.root.join(&payload.source_path),
                    &destination.join(relative),
                )?;
            }
            destination
        }
        _ => unreachable!("prepared local definitions are agents or skills"),
    };
    Ok(result)
}

fn staging_dir_for(staging_root: &Path, source_name: &SourceName) -> PathBuf {
    staging_root.join(safe_component(source_name.as_ref()))
}

pub(crate) fn detect_unreadable_hook_surface(
    package_root: &Path,
    source_name: &str,
    diag: &mut DiagnosticCollector,
) -> Result<HookSurfaceState, MarsError> {
    let hook_dirs = crate::discover::discover_hook_directories(package_root, diag)?;
    if hook_dirs.is_empty() {
        return Ok(HookSurfaceState::Readable);
    }
    let package = PackageRoot::open(package_root, source_name)?;
    let mut hook_names = std::collections::BTreeSet::new();
    for hook_dir in hook_dirs {
        let manifest = hook_dir.join("hook.toml");
        let raw = package.read_to_string(&manifest)?;
        if mars_schema::hooks::uses_removed_schema(&raw)
            && let Some(hook_name) = hook_dir.file_name().and_then(|name| name.to_str())
        {
            hook_names.insert(hook_name.to_owned());
        }
    }
    if hook_names.is_empty() {
        Ok(HookSurfaceState::Readable)
    } else {
        Ok(HookSurfaceState::Unreadable { hook_names })
    }
}
