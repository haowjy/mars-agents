//! Config mutation logic for the sync pipeline.
//!
//! Handles applying mutations to `mars.toml` and `mars.local.toml` under the sync lock.

use std::path::PathBuf;

use crate::config::{Config, LocalConfig, OverrideEntry};
use crate::diagnostic::{Diagnostic, DiagnosticCategory, DiagnosticCollector};
use crate::error::{ConfigError, MarsError};
use crate::layer::{ClaimOrder, Layer};
use crate::lock::{CANONICAL_TARGET_ROOT, RecordRef};
use crate::resolve::ResolvedGraph;
use crate::sync::target::default_dest_path;
use crate::sync::{LoadedConfig, SyncRequest, TargetedState};
use crate::types::{ContentHash, DestPath, SourceId, SourceName, SourceOrigin};
use mars_schema::dependency::{Entry, RawEntry, Source};
use mars_schema::filter::FilterConfig;
use mars_schema::item::ItemKind;
use mars_schema::names::{ItemName, RenameMap};
use mars_schema::selection::Rename;

/// Which apps `mars add` links into `mars.toml` when it runs.
#[derive(Debug, Clone, Default)]
pub enum LinkOnAdd {
    /// Link nothing (e.g. user level, or a version bump).
    #[default]
    None,
    /// `--link` named these target directories.
    Explicit(Vec<String>),
    /// No `--link`: link harness folders already in the project root when this is the project's
    /// first package and neither `targets` nor `[package]` is set. A project that already has
    /// packages keeps `targets` unset: naming one app there would stop launches from routing to
    /// the others.
    AutoDetect,
}

/// The resolved app links for an `UpsertDependencies` mutation: all directories to ensure in
/// `mars.toml`, the subset newly added there, and whether they were auto-detected from folders in
/// the project root.
#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedAddLinks {
    pub directories: Vec<String>,
    pub added: Vec<String>,
    pub found: bool,
}

/// Resolve [`LinkOnAdd`] against the locked project config, local config, and layout.
pub(crate) fn resolve_add_links(
    link: &LinkOnAdd,
    config: &Config,
    local: &LocalConfig,
    layout: &crate::layout::Layout,
) -> ResolvedAddLinks {
    match link {
        LinkOnAdd::None => ResolvedAddLinks::default(),
        LinkOnAdd::Explicit(directories) => {
            let added = directories
                .iter()
                .filter(|directory| link_changes(config, local, directory, false).0)
                .cloned()
                .collect();
            ResolvedAddLinks {
                directories: directories.clone(),
                added,
                found: false,
            }
        }
        LinkOnAdd::AutoDetect => {
            if layout.kind() == crate::layout::RootKind::User
                || config.package.is_some()
                || !config.dependencies.is_empty()
                || !config.local_dependencies.is_empty()
                || config.settings.targets.is_some()
                || local.settings.targets.is_some()
            {
                return ResolvedAddLinks::default();
            }
            let directories: Vec<String> = mars_schema::harness::ALL
                .iter()
                .map(|id| crate::target::for_harness(*id).name().to_string())
                .filter(|directory| layout.target(directory).is_dir())
                .collect();
            let found = !directories.is_empty();
            ResolvedAddLinks {
                added: directories.clone(),
                directories,
                found,
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum ConfigMutation {
    /// Add or update dependencies in mars.toml, and link apps into its `settings.targets` as
    /// `LinkTargets` does, so one sync installs them there.
    UpsertDependencies {
        entries: Vec<(SourceName, Entry)>,
        link: LinkOnAdd,
    },
    /// Remove a dependency from mars.toml.
    RemoveDependency { name: SourceName },
    /// Add or update an override in mars.local.toml.
    SetOverride {
        source_name: SourceName,
        local_path: PathBuf,
    },
    /// Name targets in `settings.targets` of mars.toml, or of mars.local.toml when `local`, so
    /// the sync that follows installs into them.
    LinkTargets { targets: Vec<String>, local: bool },
    /// Rename the item the lock records at `from`, so it installs at `to`. The mapping names the
    /// item by its path in the package, which only the resolved graph knows: [`set_rename`]
    /// writes it, and [`check_rename`] refuses unless it is that item.
    SetRename {
        source_name: SourceName,
        kind: ItemKind,
        /// The item's recorded source checksum; `None` when another layer's item is installed in
        /// its place, which leaves no record of it here.
        content: Option<ContentHash>,
        from: DestPath,
        to: DestPath,
    },
}

#[derive(Debug, Clone)]
pub struct DependencyUpsertChange {
    pub name: SourceName,
    pub already_exists: bool,
    pub old_version: Option<String>,
    pub new_version: Option<String>,
    pub old_filter: Option<FilterConfig>,
    pub new_filter: FilterConfig,
}

/// The error for a dependency name `place` (`mars.toml`, the resolved graph) does not have. A dependency added with a subpath or
/// `--plugin` is named `<repository>/<path or plugin>`, so the bare repository name finds nothing:
/// the names that start with it are listed.
pub(crate) fn dependency_not_found<'a>(
    names: impl Iterator<Item = &'a SourceName>,
    name: &SourceName,
    place: &str,
) -> MarsError {
    let prefix = format!("{name}/");
    let similar: Vec<String> = names
        .map(ToString::to_string)
        .filter(|candidate| candidate.starts_with(&prefix))
        .map(|candidate| format!("`{candidate}`"))
        .collect();
    let hint = if similar.is_empty() {
        String::new()
    } else {
        format!("; did you mean {}?", similar.join(", "))
    };
    MarsError::Source {
        source_name: name.to_string(),
        message: format!("dependency `{name}` not found in {place}{hint}"),
    }
}

pub(crate) fn apply_mutation(
    config: &mut Config,
    mutation: &ConfigMutation,
    add_links: &[String],
) -> Result<Vec<DependencyUpsertChange>, MarsError> {
    match mutation {
        ConfigMutation::UpsertDependencies { entries, .. } => {
            let mut changes = Vec::with_capacity(entries.len());
            for (name, entry) in entries {
                changes.push(apply_dependency_upsert(config, name, entry));
            }
            link_in_project(config, add_links);
            Ok(changes)
        }
        ConfigMutation::RemoveDependency { name } => {
            if !config.dependencies.contains_key(name) {
                return Err(dependency_not_found(
                    config.dependencies.keys(),
                    name,
                    "mars.toml",
                ));
            }
            config.dependencies.shift_remove(name);
            Ok(Vec::new())
        }
        ConfigMutation::SetOverride { .. } => Ok(Vec::new()),
        ConfigMutation::LinkTargets {
            targets,
            local: false,
        } => {
            link_in_project(config, targets);
            Ok(Vec::new())
        }
        ConfigMutation::LinkTargets { local: true, .. } => Ok(Vec::new()),
        // Written once the graph is known: [`set_rename`].
        ConfigMutation::SetRename { .. } => Ok(Vec::new()),
    }
}

/// Add `linked` to `mars.toml`'s `targets`, keeping every target it names.
fn link_in_project(config: &mut Config, linked: &[String]) {
    if linked.is_empty() {
        return;
    }
    let mut targets = crate::config::targets::managed_targets(&config.settings);
    for target in linked {
        if !targets.contains(target) {
            targets.push(target.clone());
        }
    }
    // The key is retired; leaving it beside the `targets` just written would only warn.
    config.settings.managed_root = None;
    config.settings.targets = Some(targets);
}

/// Warn that the packages `mars add` just took reach no app: the project links none, so they are
/// only in `.mars/`. Held on their records, so it is news only to the sync that adds or moves them.
pub(crate) fn hold_no_app(entries: &[(SourceName, Entry)], diag: &mut DiagnosticCollector) {
    use crate::harness::host::{ExecutableResolver, ExecutableState, PathExecutableResolver};
    let installed: Vec<&str> = mars_schema::harness::ALL
        .iter()
        .map(|id| id.as_str())
        .filter(|app| {
            matches!(
                PathExecutableResolver.resolve(app),
                ExecutableState::Found { .. }
            )
        })
        .collect();
    let link = |app: &str| crate::layout::root_cmd(&format!("link {app}"));
    let fix = match &installed[..] {
        [] => {
            let known: Vec<&str> = mars_schema::harness::ALL
                .iter()
                .map(|id| id.as_str())
                .collect();
            format!(
                "run `{}` with the app you use: {}",
                link("<app>"),
                known.join(", ")
            )
        }
        [only] => format!("run `{}`", link(only)),
        several => format!(
            "run `{}`, keeping only the apps you use",
            link(&several.join(" "))
        ),
    };
    let names: Vec<String> = entries
        .iter()
        .map(|(name, _)| format!("`{name}`"))
        .collect();
    let (verb, pronoun) = if entries.len() == 1 {
        ("it is", "it")
    } else {
        ("they are", "them")
    };
    let message = format!(
        "no app has {} yet: the project links none, so {verb} only in {}. To use {pronoun}, {fix}",
        names.join(", "),
        crate::layout::store_label(),
    );
    let records = (entries.iter())
        .flat_map(|(name, _)| {
            [
                RecordRef::Dependency(name.to_string()),
                RecordRef::Source(name.to_string()),
            ]
        })
        .collect();
    diag.hold_any(
        records,
        Diagnostic {
            category: Some(DiagnosticCategory::Advisory),
            ..Diagnostic::warning("no-app-linked", message)
        },
    );
}

/// Write a [`ConfigMutation::SetRename`] into `mars.toml`'s entry, naming the item its package
/// installs at `from` today by its path in the package. The graph then names the item so too.
pub(crate) fn set_rename(
    loaded: &mut LoadedConfig,
    graph: &mut ResolvedGraph,
    request: &SyncRequest,
) -> Result<(), MarsError> {
    let Some(ConfigMutation::SetRename {
        source_name,
        kind,
        from,
        to,
        ..
    }) = &request.mutation
    else {
        return Ok(());
    };
    let kind = *kind;
    let shipped = || {
        graph.selection.items.iter().filter(|item| {
            item.package.as_deref() == Some(source_name.as_str()) && item.kind == kind
        })
    };
    // Two of the package's items can have one name when a package gave it: the first in claim
    // order is installed.
    let order = ClaimOrder::new(graph, &loaded.effective.dependencies, source_name.as_str());
    let found = shipped()
        .filter(|item| item.installed_name() == from.item_name(kind))
        .min_by_key(|item| {
            let by = item
                .renamed
                .as_ref()
                .and_then(|rename| rename.by.as_deref());
            by.map(|by| order.rank(by))
        })
        .map(|item| item.slug.clone());
    let Some(entry) = loaded.config.dependencies.get_mut(source_name) else {
        return Err(match found {
            Some(slug) => no_entry_to_rename_in(source_name, kind, &slug, to, graph),
            None => {
                dependency_not_found(loaded.config.dependencies.keys(), source_name, "mars.toml")
            }
        });
    };
    let slug = found.ok_or_else(|| stale_rename(from))?;
    let name = to.item_name(kind);
    if shipped().any(|item| item.slug != slug && item.installed_name() == name) {
        return Err(taken(from, to, &holds(source_name)));
    }
    let renames = entry.filter.rename.get_or_insert_with(RenameMap::new);
    // The path wins over a bare name in the table, which keeps renaming the other kinds' items.
    renames.insert(
        ItemName::from(default_dest_path(kind, &slug).as_str()),
        ItemName::from(to.as_str()),
    );
    loaded.effective.dependencies[source_name].rename = renames.clone();
    graph.selection.set_rename(Rename {
        by: None,
        package: source_name.to_string(),
        kind,
        slug,
        value: to.to_string(),
        name: Ok(name),
    });
    Ok(())
}

/// The error for renaming an item whose package only another package depends on, with the entry to
/// add: the nearest package's own for it, picking just this item.
fn no_entry_to_rename_in(
    source_name: &SourceName,
    kind: ItemKind,
    slug: &str,
    to: &DestPath,
    graph: &ResolvedGraph,
) -> MarsError {
    let declared = graph.nodes.values().find_map(|node| {
        let manifest = node.prepared.manifest.as_ref()?;
        let dependencies = &manifest.reading.dependencies.dependencies;
        dependencies.get(source_name.as_str()).cloned()
    });
    let entry = declared.map(|mut entry| {
        if let Some(SourceId::Path { canonical, .. }) =
            graph.nodes.get(source_name).map(|node| &node.source_id)
        {
            entry.source = Source::Path {
                path: canonical.clone(),
            };
        }
        let only = Some(vec![ItemName::from(slug)]);
        let mut rename = RenameMap::new();
        rename.insert(
            ItemName::from(default_dest_path(kind, slug).as_str()),
            ItemName::from(to.as_str()),
        );
        entry.filter = FilterConfig {
            rename: Some(rename),
            ..FilterConfig::default()
        };
        match kind {
            ItemKind::Agent => entry.filter.agents = only,
            // A package's docs come with any part of it, so picking nothing else leaves only them.
            ItemKind::BootstrapDoc => entry.filter.skills = Some(Vec::new()),
            _ => entry.filter.skills = only,
        }
        let table = std::collections::BTreeMap::from([(
            "dependencies",
            std::collections::BTreeMap::from([(source_name.as_str(), entry)]),
        )]);
        toml::to_string(&table).unwrap_or_default()
    });
    MarsError::InvalidRequest {
        message: format!(
            "only another package depends on `{source_name}`, so {} has no entry to write this rename in. Add one, which takes nothing else from `{source_name}`, and run `{}`:\n\n{}",
            crate::layout::CONFIG_FILE,
            crate::layout::root_cmd("sync"),
            entry.unwrap_or_default().trim_end(),
        ),
    }
}

/// Refuse a rename unless the renamed item is the one the lock records at `from`, still the one to
/// install there, and is now what installs at `to` with no other item after that name. Runs before
/// `mars.toml` is written.
pub(crate) fn check_rename(
    request: &SyncRequest,
    targeted: &TargetedState,
) -> Result<(), MarsError> {
    let Some(ConfigMutation::SetRename {
        source_name,
        kind,
        content,
        from,
        to,
    }) = &request.mutation
    else {
        return Ok(());
    };
    let target = &targeted.target;
    let winner = target.items.get(to);
    let name = to.item_name(*kind);
    let left_out = target.yielded_items().iter().filter(|other| {
        other.target == CANONICAL_TARGET_ROOT && other.kind == *kind && other.name == name
    });
    let other = winner
        .map(|item| &item.source_name)
        .into_iter()
        .chain(left_out.map(|other| &other.source))
        .find(|source| *source != source_name);
    if let Some(source) = other {
        return Err(taken(from, to, &holds(source)));
    }
    if winner.is_none() {
        return Err(taken(from, to, "a file Mars does not manage is there"));
    }

    // What is left at `from` was behind the item, or was already over it.
    let resolved = &targeted.resolved;
    let own = SourceOrigin::LocalPackage.to_string();
    let order = ClaimOrder::new(
        &resolved.graph,
        &resolved.loaded.effective.dependencies,
        &own,
    );
    let locked = resolved.loaded.old_lock.installed.find_canonical(from);
    let overtaken = target.with_displaced().any(|item| {
        item.dest_path == *from
            && order.rank(&item.source_name) < order.rank(source_name)
            && locked
                .as_ref()
                .is_none_or(|locked| locked.source != item.source_name)
    });
    if overtaken
        || winner.is_none_or(|item| {
            content
                .as_ref()
                .is_some_and(|content| item.source_hash != *content)
        })
    {
        return Err(stale_rename(from));
    }
    Ok(())
}

fn holds(source: &SourceName) -> String {
    let source = match Layer::of(source) {
        Layer::Own => crate::layout::root_noun().to_string(),
        _ => crate::layer::source_label(source),
    };
    format!("{source} has an item of that name")
}

fn taken(from: &DestPath, to: &DestPath, why: &str) -> MarsError {
    MarsError::InvalidRequest {
        message: format!("`{from}` can't be renamed to `{to}`: {why}. Choose another name"),
    }
}

fn stale_rename(from: &DestPath) -> MarsError {
    MarsError::InvalidRequest {
        message: format!(
            "`{from}` can't be renamed: what installs there has changed since the last sync. Run `{}`, then choose again from `{}`",
            crate::layout::root_cmd("sync"),
            crate::layout::root_cmd("list"),
        ),
    }
}

/// The first Mars where a local `targets` list adds to the project's. Mars 0.38.0 reads it as
/// the whole list and, under its advised `--force`, rewrites the shared lock to match. A build
/// before it is a development build of it, which must not stop itself.
fn adding_targets_floor() -> semver::Version {
    let running =
        semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("crate version is semver");
    running.min(semver::Version::new(0, 39, 0))
}

/// Which files linking `target` changes: `(mars.toml, mars.local.toml)`. The project file is the
/// target's home unless `--local` asked for this machine only; a target `mars.toml` already
/// names stays there, and a copy in `mars.local.toml` goes.
pub(crate) fn link_changes(
    config: &Config,
    local: &LocalConfig,
    target: &str,
    local_only: bool,
) -> (bool, bool) {
    use crate::config::targets::{names_target, project_targets};
    if local_only {
        let add = !project_targets(config).contains(target)
            && !names_target(local.settings.targets.as_deref(), target);
        (false, add)
    } else {
        (
            !project_targets(config).contains(target),
            names_target(local.settings.targets.as_deref(), target),
        )
    }
}

pub(crate) fn apply_local_mutation(
    local: &mut LocalConfig,
    config: &Config,
    user: &crate::config::UserConfig,
    project_root: &std::path::Path,
    mutation: &ConfigMutation,
    add_links: &[String],
) -> Result<(), MarsError> {
    match mutation {
        ConfigMutation::SetOverride {
            source_name,
            local_path,
        } => {
            local.overrides.insert(
                source_name.clone(),
                OverrideEntry {
                    path: local_path.clone(),
                },
            );
        }
        // A target `mars.toml` names now has no copy in `mars.local.toml`.
        ConfigMutation::LinkTargets {
            targets: link,
            local: false,
        } => {
            for target in link {
                crate::config::targets::unset_target(&mut local.settings.targets, target);
            }
        }
        ConfigMutation::UpsertDependencies { .. } => {
            for target in add_links {
                crate::config::targets::unset_target(&mut local.settings.targets, target);
            }
        }
        ConfigMutation::LinkTargets {
            targets,
            local: true,
        } => {
            let added: Vec<String> = targets
                .iter()
                .filter(|target| link_changes(config, local, target, true).1)
                .cloned()
                .collect();
            if !added.is_empty() {
                let floor = adding_targets_floor();
                let (effective, _) = crate::config::merge_with_root(
                    config.clone(),
                    local.clone(),
                    user,
                    project_root,
                )?;
                if !mars_schema::package::requirement_has_floor(
                    effective.project.settings.min_mars_version.as_deref(),
                    &floor,
                ) {
                    local.settings.min_mars_version = Some(floor.to_string());
                }
                local
                    .settings
                    .targets
                    .get_or_insert_with(Vec::new)
                    .extend(added);
            }
        }
        ConfigMutation::RemoveDependency { .. } | ConfigMutation::SetRename { .. } => {}
    }
    Ok(())
}

fn apply_dependency_upsert(
    config: &mut Config,
    name: &SourceName,
    entry: &Entry,
) -> DependencyUpsertChange {
    if let Some(existing) = config.dependencies.get_mut(name) {
        let old_version = existing.version.clone();
        let old_filter = existing.filter.clone();

        let location = RawEntry::from(entry);
        // A bare `github.com/org/repo` the user wrote stays as written: the entry carries it
        // spelled with `https://`, the same repository.
        let authored_same = existing.url.as_deref().is_some_and(|url| {
            Some(mars_schema::git_url::with_default_scheme(url)) == location.url
        });
        if !authored_same {
            existing.url = location.url;
        }
        existing.path = location.path;
        existing.version = entry.version.clone();
        existing.plugin = entry.plugin.clone();
        // Atomic filter replacement: when any filter field is set on the
        // incoming entry, replace the entire filter config (minus rename).
        // This prevents mixed-mode states like agents + only_skills.
        // When no filter flags are provided (e.g., version bump), preserve existing.
        if entry.filter.has_any_filter() {
            let rename = existing.filter.rename.take();
            existing.filter = entry.filter.clone();
            // Preserve rename — those are set via `mars rename`, not `mars add`
            existing.filter.rename = rename;
        }
        // Never overwrite rename rules from add — those are set via `mars rename`

        DependencyUpsertChange {
            name: name.clone(),
            already_exists: true,
            old_version,
            new_version: existing.version.clone(),
            old_filter: Some(old_filter),
            new_filter: existing.filter.clone(),
        }
    } else {
        config
            .dependencies
            .insert(name.clone(), RawEntry::from(entry));
        DependencyUpsertChange {
            name: name.clone(),
            already_exists: false,
            old_version: None,
            new_version: entry.version.clone(),
            old_filter: None,
            new_filter: entry.filter.clone(),
        }
    }
}

pub(crate) fn is_config_not_found(error: &MarsError) -> bool {
    matches!(error, MarsError::Config(ConfigError::NotFound { .. }))
}
