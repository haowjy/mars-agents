//! The layers a project's sync brings in beside its own dependencies (`crate::layer`): the user
//! level and a host's bundle. Each is loaded here as its own unprefixed configuration so
//! `sync::resolve_graph` resolves and selects each layer in its own graph and joins them after
//! selection under the layer's prefix (`_user-`, `_provided-`). Everything after resolution
//! (the compiler, per-target lowering, `mars why`, removal) then treats them as any dependency,
//! with the layer table's rules for claims, targets and the machine-local split.
//!
//! The user level replays its own `mars.lock` in frozen mode from the shared source cache and
//! never resolves again: its own items enter its graph as `_user-self`, a path dependency on its
//! `.mars-src/`. A user level whose lock does not load, or that was never synced, contributes
//! nothing, with a warning.
//!
//! A host enters as its own bundle directory (`_provided-<host>` after joining). Its agents are
//! offered to every managed target; its skills, hooks and MCP servers go only to targets that
//! take a host's content (`layer::offered_to`). The bundle comes from `--provided-root`, else from
//! the lock row an earlier sync recorded while that directory exists. A bundle is installed
//! without the items the host excluded (`--exclude-provided`); the lock row records them, so a
//! plain sync keeps them out, and `--provided-root` without any brings them back.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use mars_schema::dependency::Entry;
use mars_schema::filter::FilterMode;
use mars_schema::names::ItemName;

use crate::config::{EffectiveConfig, EffectiveDependency, EntrySource, SourceSpec};
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::layer::{HOST_PREFIX, USER_SELF};
use crate::layout::Layout;
use crate::lock::LockFile;
use crate::provided::HostRecord;
use crate::types::SourceName;

/// A host's bundle named on the command line: `<host>@<version>=<directory>`.
#[derive(Debug, Clone)]
pub struct HostRoot {
    pub provider: String,
    /// Opaque: recorded so a host upgrade is news, never compared.
    pub version: String,
    pub dir: PathBuf,
    /// The bundle's items left out here, as `crate::provided::excluded_items` lists them.
    pub exclude: Vec<ItemName>,
}

/// A host's bundle as this sync installs it.
struct HostBundle {
    dir: PathBuf,
    record: HostRecord,
}

/// One layer (`_user-` or `_provided-`) loaded for a project sync: resolved and selected in its
/// own graph, then joined into the project's graph under [`Self::prefix`].
pub(crate) struct LayerGraph {
    pub prefix: &'static str,
    pub mode: crate::resolve::ResolveMode,
    pub effective: EffectiveConfig,
    pub lock: Option<LockFile>,
    pub source_overrides: IndexMap<SourceName, PathBuf>,
}

impl LayerGraph {
    /// Frame a layer resolution error so it names the layer and, for the user level, gives the
    /// command that fixes it without mentioning `--frozen` (which is internal to the replay).
    pub(crate) fn frame_error(&self, err: MarsError) -> MarsError {
        let message = if self.prefix == crate::layer::USER_PREFIX {
            let sync = crate::layout::RootKind::User.cmd("sync");
            let upgrade = crate::layout::RootKind::User.cmd("upgrade");
            match &err {
                MarsError::FrozenViolation { message } => {
                    let detail = message.strip_prefix("--frozen ").unwrap_or(message);
                    if detail.contains("is incompatible:") {
                        format!("user level: {detail}; run `{sync}` or `{upgrade}`")
                    } else {
                        format!("user level: {detail}; run `{sync}`")
                    }
                }
                MarsError::CommitUnreachable { commit, url } => format!(
                    "user level: locked commit {commit} is no longer reachable in {url}; run `{sync}` or `{upgrade}`"
                ),
                MarsError::Source {
                    source_name,
                    message,
                } => format!("user level: {source_name}: {message}; run `{sync}`"),
                _ => format!("user level: {err}; run `{sync}`"),
            }
        } else if let Some(provider) = self.effective.dependencies.keys().next() {
            format!("host `{provider}`: {err}")
        } else {
            format!("host bundle: {err}")
        };
        MarsError::Layer {
            message,
            source: Box::new(err),
        }
    }
}

#[derive(Default)]
pub(crate) struct Layers {
    pub graphs: Vec<LayerGraph>,
    /// What the lock records for each host read from a bundle directory, by host.
    pub hosts: BTreeMap<String, HostRecord>,
}

/// The skills a host makes available here, whatever the managed targets take: what each bundle
/// the sync knows ships. A skill a target does not take is supplied by the host where it runs the
/// agent. The skill-ref judge reads this as "provided here"; nothing is installed from it
/// (`layer::offered_to` decides what is written).
#[derive(Debug, Default)]
pub(crate) struct HostSkills(HashSet<String>);

impl HostSkills {
    pub(crate) fn new(layout: &Layout, lock: &LockFile, host: Option<&HostRoot>) -> Self {
        let names: HashSet<String> = host_bundles(layout, lock, host)
            .values()
            .flat_map(|bundle| {
                bundle_skills(&bundle.dir).into_iter().filter(|name| {
                    !mars_schema::selection::excludes(
                        &bundle.record.exclude,
                        name,
                        &format!("skills/{name}"),
                    )
                })
            })
            .collect();
        Self(names)
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.0.contains(name)
    }
}

/// The names of the skills a bundle ships: each `skills/<name>/SKILL.md`. A bundle that cannot
/// be read ships none here; reading it to install reports why.
fn bundle_skills(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir.join("skills")) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("SKILL.md").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

pub(crate) fn load(
    layout: &Layout,
    old_lock: &LockFile,
    host: Option<&HostRoot>,
    diag: &mut DiagnosticCollector,
) -> Result<Layers, MarsError> {
    let mut layers = Layers::default();
    // The user level is the layer, not something it pulls in.
    if layout.kind() == crate::layout::RootKind::Project {
        user_layer(&mut layers, diag)?;
        host_layer(&mut layers, layout, host_bundles(layout, old_lock, host));
    }
    Ok(layers)
}

fn path_dependency(dir: &Path, base: &Path) -> EffectiveDependency {
    let dependency = Entry::at_path(dir.to_path_buf());
    let EntrySource {
        declared_source_id,
        source_id,
        spec,
    } = crate::config::entry_source(&dependency, base, None);
    EffectiveDependency {
        declared_source_id,
        source_id,
        spec,
        subpath: None,
        filter: dependency.filter.to_mode(),
        rename: Default::default(),
        dialect: None,
        items_only: true,
    }
}

fn user_layer(layers: &mut Layers, diag: &mut DiagnosticCollector) -> Result<(), MarsError> {
    // A user level that cannot be located is reported once, by the user config's load.
    let Some(user) = Layout::user_level() else {
        return Ok(());
    };
    // Advisory: the user level is a separate root, so these repeat on every sync until it is
    // fixed there, and the project itself reached the state it asked for.
    let skipped = |diag: &mut DiagnosticCollector, why: String| {
        diag.warn_advisory(
            "user-level-skipped",
            format!("the user level's agents, skills, hooks and MCP servers are not installed here: {why}"),
        );
    };
    // Its folder's files are the home project's, whatever user files sit beside them; the run
    // ends with the steps to move it.
    if crate::home_project::HomeProject::in_user_folder().is_some() {
        crate::home_project::raise_notice();
        return Ok(());
    }
    if !user.manifest().is_file() && !user.local_source().is_dir() {
        return Ok(());
    }
    if !user.lock().is_file() {
        skipped(
            diag,
            format!("it has not been synced; run `{}`", user.cmd("sync")),
        );
        return Ok(());
    }
    let loaded = crate::lock::load(&user).and_then(|lock| {
        let config = crate::config::load(&user)?;
        let local = crate::config::load_local(&user)?;
        let settings = crate::config::load_user_config()?;
        let source_overrides = local.source_overrides(user.root());
        let (effective, _) = crate::config::merge_with_root(config, local, &settings, user.root())?;
        Ok((lock, effective, source_overrides))
    });
    let (mut lock, mut effective, source_overrides) = match loaded {
        Ok(loaded) => loaded,
        Err(err) => {
            skipped(diag, err.to_string());
            return Ok(());
        }
    };

    let mut dependencies = IndexMap::new();
    for (name, mut dependency) in effective.dependencies {
        if let SourceSpec::Git(git) = &mut dependency.spec {
            let pin = lock.dependencies.get(&name).filter(|pin| {
                pin.url.as_deref().is_some_and(|url| {
                    mars_schema::git_url::canonicalize_git_url(url)
                        == mars_schema::git_url::canonicalize_git_url(git.url.as_ref())
                })
            });
            let Some(pin) = pin else {
                diag.warn_advisory(
                    "user-level-unsynced",
                    format!(
                        "user dependency `{name}` is not installed here: the user level's mars.toml changed it since its last sync; run `{}`",
                        user.cmd("sync")
                    ),
                );
                continue;
            };
            // The version the user level resolved, so the replay meets its own constraint.
            if pin.version.is_some() {
                git.version.clone_from(&pin.version);
            }
        }
        dependencies.insert(name, dependency);
    }
    if user.local_source().is_dir() {
        dependencies.insert(
            SourceName::from(USER_SELF),
            path_dependency(&user.local_source(), user.root()),
        );
    }
    if !dependencies.is_empty() {
        let own = SourceName::from(crate::types::SourceOrigin::LocalPackage.to_string());
        lock.dependencies.shift_remove(&own);
        effective.dependencies = dependencies;
        layers.graphs.push(LayerGraph {
            prefix: crate::layer::USER_PREFIX,
            mode: crate::resolve::ResolveMode::Frozen,
            effective,
            lock: Some(lock),
            source_overrides,
        });
    }
    Ok(())
}

/// The bundle of each host this sync knows, by provider: `--provided-root` with its exclusions,
/// else the lock row an earlier sync recorded while that directory exists. A row pointing into
/// `.mars/provided/`, which an older `mars provide` staged, is not a bundle: the first sync after
/// the upgrade reads it before `provided::cleanup_legacy_provided` removes that staging.
fn host_bundles(
    layout: &Layout,
    old_lock: &LockFile,
    host: Option<&HostRoot>,
) -> BTreeMap<String, HostBundle> {
    let staging = layout.store().join("provided");
    let mut bundles = BTreeMap::new();
    for (name, row) in &old_lock.dependencies {
        let (Some(provider), Some(path), Some(version)) = (
            name.as_str().strip_prefix(HOST_PREFIX),
            row.path.as_deref(),
            row.version.as_deref(),
        ) else {
            continue;
        };
        let dir = layout.root().join(path);
        if !dir.starts_with(&staging) && dir.is_dir() {
            let record = HostRecord {
                version: version.to_string(),
                exclude: row.exclude.clone(),
            };
            bundles.insert(provider.to_string(), HostBundle { dir, record });
        }
    }
    if let Some(host) = host {
        let dir = std::path::absolute(&host.dir).unwrap_or_else(|_| host.dir.clone());
        let dir = dunce::canonicalize(&dir).unwrap_or(dir);
        let record = HostRecord {
            version: host.version.clone(),
            exclude: host.exclude.clone(),
        };
        bundles.insert(host.provider.clone(), HostBundle { dir, record });
    }
    bundles
}

fn host_layer(layers: &mut Layers, layout: &Layout, bundles: BTreeMap<String, HostBundle>) {
    for (provider, HostBundle { dir, record }) in bundles {
        let mut dependency = path_dependency(&dir, layout.root());
        if !record.exclude.is_empty() {
            dependency.filter = FilterMode::Exclude(record.exclude.clone());
        }
        let mut dependencies = IndexMap::new();
        dependencies.insert(SourceName::from(provider.as_str()), dependency);
        layers.graphs.push(LayerGraph {
            prefix: HOST_PREFIX,
            mode: crate::resolve::ResolveMode::Sync,
            effective: EffectiveConfig {
                dependencies,
                project: Default::default(),
            },
            lock: None,
            source_overrides: IndexMap::new(),
        });
        layers.hosts.insert(provider, record);
    }
}
