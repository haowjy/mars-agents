//! A project's `mars.lock` and what one machine makes of it. Which of its two versions the project
//! has is settled here and nowhere else in the sync: the records of version 3 are in `sync::v3`,
//! and version 4 holds [`Versions`] only.
//!
//! Version 4 is what `mars.toml` alone resolves to. A machine that can't follow a row (an
//! override, a Mars too old for the package, a locked commit that is gone) installs something else
//! and records it in `machine.lock` as a stand-in. So up to two resolutions run: the versions for
//! everyone, and, only where this machine differs, what to install here.

use mars_schema::dependency::{Entry, Source, Strictness};
use mars_schema::resolve::{Diagnostic as Note, Resolved, SourceId, Spec, row_satisfies};
use mars_schema::version::Constraint;

use crate::config::{Config, EffectiveConfig, LocalConfig};
use crate::diagnostic::DiagnosticCollector;
use crate::error::{ConfigError, LockError, MarsError};
use crate::layout::Layout;
use crate::lock::{Loaded, SharedLock, Versions, dependency_rows};
use crate::resolve::{ResolveMode, ResolveOptions, ResolvedGraph, Resolver, Unresolved};
use crate::sync::{
    ConfigMutation, LoadedConfig, PlannedState, ResolutionMode, SyncRequest, bump, path_rows,
    recovery, v3, validate_targets,
};
use crate::types::SourceName;

#[derive(Debug)]
pub(crate) enum Shared {
    Records(Box<v3::Shared>),
    /// Whether `mars.lock` is a version 4 file already. If not (no file, or a version 3 one), this
    /// sync writes the first.
    Versions {
        written: bool,
    },
}

/// The project's own graph as installed here, and the rows `mars.lock` has once the sync is done.
pub(crate) struct Project {
    pub graph: ResolvedGraph,
    pub versions: Versions,
    pub basis: Basis,
}

/// The arguments of the resolution that gives `mars.lock` its rows.
pub(crate) struct Basis {
    pub effective: EffectiveConfig,
    pub locked: Versions,
    pub options: ResolveOptions,
}

/// Whether the project's `mars.lock` holds only versions, for a command about to write. Refuses
/// before anything is written when the file is ahead of `mars.toml` or, unless `replace` says to
/// install everything again, of this machine's record.
pub(crate) fn check(
    layout: &Layout,
    config: &Config,
    read: &Loaded,
    replace: bool,
) -> Result<bool, MarsError> {
    let portable = crate::config::is_portable(layout, config);
    if read.versions_only && !portable {
        let since = mars_schema::config::PORTABLE_SINCE;
        let now = match &config.settings.min_mars_version {
            Some(floor) => format!("says `min_mars_version = \"{floor}\"`"),
            None => "has no `min_mars_version`".to_string(),
        };
        return Err(ConfigError::Invalid {
            message: format!(
                "mars.lock is version 4, which only Mars {since} and newer read, but mars.toml {now}. Put `min_mars_version = \"{since}\"` back under `[settings]` in mars.toml, so older Mars stop with a clear message"
            ),
        }
        .into());
    }
    if read.versions_only && !read.complete && !replace && has_installed(layout) {
        return Err(LockError::RecordGone {
            message: format!(
                "this machine was last synced by a Mars older than 0.56.12, which recorded what it installed only in mars.lock, and the mars.lock you pulled no longer holds that. Nothing was changed. Put back the mars.lock from before the pull, sync once, and return to the pulled one:\n  git checkout ORIG_HEAD -- mars.lock   (or the last commit where it says `version = 3`)\n  {sync}\n  git checkout HEAD -- mars.lock\n  {sync}\nOr run `{force}`, which installs everything again and saves the edited files it replaces in .mars/conflicts/; items the packages no longer have stay for you to delete",
                sync = layout.cmd("sync"),
                force = layout.cmd("sync --force"),
            ),
        }
        .into());
    }
    Ok(portable)
}

/// Whether an earlier sync installed something in the store. One that died on its first run here
/// left a journal of what it wrote, and the next takes it up.
fn has_installed(layout: &Layout) -> bool {
    !recovery::intent_path(layout).exists()
        && ["agents", "skills", "bootstrap", "hooks", "mcp"]
            .iter()
            .any(|dir| {
                std::fs::read_dir(layout.store().join(dir))
                    .is_ok_and(|mut entries| entries.next().is_some())
            })
}

/// Resolve the project's own dependencies. A `--bump` is in `loaded.config` afterwards.
pub(crate) fn resolve(
    loaded: &mut LoadedConfig,
    resolver: &mut Resolver<'_>,
    options: &ResolveOptions,
    request: &SyncRequest,
    root: &std::path::Path,
    diag: &mut DiagnosticCollector,
) -> Result<Project, MarsError> {
    if let Shared::Versions { written } = loaded.shared {
        return Run {
            locked: path_rows::located(&loaded.old_lock.versions, root),
            loaded,
            resolver,
            options,
            request,
            root,
            diag,
        }
        .project(written);
    }
    let basis = Basis {
        effective: loaded.effective.clone(),
        locked: loaded.old_lock.versions.clone(),
        options: options.clone(),
    };
    let graph = resolver.resolve(&basis.effective, Some(&basis.locked), options, None, diag)?;
    let versions = dependency_rows(&graph, &Default::default());
    settle(loaded, &versions, request)?;
    Ok(Project {
        graph,
        versions,
        basis,
    })
}

impl Shared {
    pub(crate) fn check_frozen(&self, planned: &PlannedState) -> Result<(), MarsError> {
        match self {
            Self::Records(records) => records.check_frozen(planned),
            // Its rows were compared when they were resolved.
            Self::Versions { .. } => Ok(()),
        }
    }

    /// What the sync does to `mars.lock`, whose rows would be `versions`.
    pub(crate) fn to_write(
        &self,
        loaded: &LoadedConfig,
        versions: &Versions,
        request: &SyncRequest,
        records: impl FnOnce(&v3::Shared) -> Result<crate::lock::InstalledRecords, MarsError>,
    ) -> Result<SharedLock, MarsError> {
        Ok(match self {
            Self::Records(shared) => SharedLock::Records(Box::new(records(shared)?)),
            // Equal rows are left as the file spells them: whitespace and order are no news.
            Self::Versions { written }
                if request.options.frozen
                    || (*written && loaded.old_lock.versions == *versions) =>
            {
                SharedLock::Keep
            }
            Self::Versions { .. } => SharedLock::Versions,
        })
    }
}

/// What the rows decide once they are known: whether the names an upgrade gave exist, and the
/// `version` it bumps in `mars.toml`.
fn settle(
    loaded: &mut LoadedConfig,
    versions: &Versions,
    request: &SyncRequest,
) -> Result<(), MarsError> {
    validate_targets(&request.resolution, versions)?;
    bump(loaded, versions, &request.resolution)
}

/// One sync's resolution for a version 4 `mars.lock`.
struct Run<'r, 'a> {
    loaded: &'r mut LoadedConfig,
    resolver: &'r mut Resolver<'a>,
    /// As the command asked, with this machine's overrides.
    options: &'r ResolveOptions,
    request: &'r SyncRequest,
    root: &'r std::path::Path,
    /// The rows of `mars.lock`, each path as this machine finds it.
    locked: Versions,
    diag: &'r mut DiagnosticCollector,
}

impl Run<'_, '_> {
    fn project(mut self, written: bool) -> Result<Project, MarsError> {
        let frozen = self.request.options.frozen;
        if frozen && !written {
            return Err(MarsError::FrozenViolation {
                message: format!(
                    "mars.toml asks for a mars.lock that holds only versions, and there is none yet; run `{}` without --frozen and commit mars.lock",
                    crate::layout::root_cmd("sync")
                ),
            });
        }
        // Only these may change a row that `mars.toml` is satisfied with, or drop one.
        let publishes = !written
            || matches!(self.request.resolution, ResolutionMode::Maximize { .. })
            || matches!(
                self.request.mutation,
                Some(
                    ConfigMutation::UpsertDependencies { .. }
                        | ConfigMutation::RemoveDependency { .. }
                )
            );
        let basis = Basis {
            effective: self.effective(&LocalConfig {
                overrides: Default::default(),
                ..self.loaded.local.clone()
            })?,
            locked: self.locked.clone(),
            options: ResolveOptions {
                source_overrides: Default::default(),
                for_everyone: true,
                ..self.options.clone()
            },
        };
        let overridden = !self.options.source_overrides.is_empty();
        let (effective, locked) = (&basis.effective, Some(&basis.locked));
        // A plain sync can do without the rows: an override is there to use another copy. What it
        // installs it needs all the same, so that is asked for first, and the lookups left for the
        // rows are only those of what the overrides replace.
        let mut here = None;
        let resolved = if overridden && !publishes && !frozen {
            here = Some(self.versions_here(&basis.locked, false)?);
            (self.resolver).try_versions(effective, locked, &basis.options)
        } else {
            (self.resolver).versions(effective, locked, &basis.options)
        };
        let everyone = match resolved {
            Ok(resolved) => resolved,
            Err(failed) => {
                let gone = self.gone(&failed.error);
                if publishes || frozen || (gone.is_none() && !overridden) {
                    return Err(self.unresolved(failed, gone, overridden));
                }
                self.warn_behind(&failed.error, gone)?;
                let here = match here {
                    Some(here) => here,
                    None => self.versions_here(&basis.locked, false)?,
                };
                return Ok(Project {
                    graph: self.install_here(here, None)?,
                    versions: self.loaded.old_lock.versions.clone(),
                    basis,
                });
            }
        };
        let versions = path_rows::versions(&self.loaded.config, &everyone)?;
        if frozen {
            let changed = changed(&self.loaded.old_lock.versions, &versions);
            if !changed.is_empty() {
                return Err(MarsError::FrozenViolation {
                    message: format!(
                        "mars.lock would change for {}, but --frozen is set",
                        quoted(&changed)
                    ),
                });
            }
        }
        settle(self.loaded, &versions, self.request)?;
        let differs = !everyone.kept.is_empty()
            || (self.options.source_overrides.keys())
                .any(|name| everyone.nodes.contains_key(name.as_str()));
        let graph = if differs {
            let locked = path_rows::located(&versions, self.root);
            let here = self.versions_here(&locked, everyone.kept.is_empty())?;
            self.install_here(here, Some(everyone))?
        } else {
            self.resolver
                .finish(&basis.effective, self.options, everyone, None, self.diag)?
        };
        Ok(Project {
            graph,
            versions,
            basis,
        })
    }

    /// The error of a command that can't do without the rows.
    fn unresolved(
        &mut self,
        failed: Unresolved,
        gone: Option<SourceName>,
        overridden: bool,
    ) -> MarsError {
        let error = failed.report(None, self.diag);
        if let Some(name) = gone {
            let upgrade = crate::layout::root_cmd(&format!("upgrade {name}"));
            if self.request.options.frozen {
                return MarsError::FrozenViolation {
                    message: format!(
                        "mars.lock has `{name}` at a commit that is gone; run `{upgrade}` to move it for everyone"
                    ),
                };
            }
            return MarsError::Layer {
                message: format!(
                    "nothing was written: mars.lock has `{name}` at a commit that is gone, so it has to move for everyone; run `{upgrade}` first. {error}"
                ),
                source: Box::new(error),
            };
        }
        if !overridden || matches!(error, MarsError::FrozenViolation { .. }) {
            return error;
        }
        MarsError::Layer {
            message: format!(
                "nothing was written: mars.lock holds what mars.toml asks for without the `[overrides]` in mars.local.toml, and that could not be resolved. {error}"
            ),
            source: Box::new(error),
        }
    }

    /// Says that a plain sync left `mars.lock` alone, when it can be seen to need a change.
    fn warn_behind(
        &mut self,
        error: &MarsError,
        gone: Option<SourceName>,
    ) -> Result<(), MarsError> {
        let message = if let Some(name) = gone {
            format!(
                "mars.lock has `{name}` at a commit that is gone. This sync left mars.lock alone; run `{}` to move it for everyone",
                crate::layout::root_cmd(&format!("upgrade {name}"))
            )
        } else {
            let behind = self.behind()?;
            if behind.is_empty() {
                return Ok(());
            }
            let error = error.to_string();
            format!(
                "mars.lock is behind mars.toml for {}. This sync left mars.lock alone, because without the `[overrides]` in mars.local.toml the dependencies could not be resolved; run `{}` again when they can be. {}",
                quoted(&behind),
                crate::layout::root_cmd("sync"),
                error.lines().next().unwrap_or_default()
            )
        };
        self.diag.warn("lock-behind", message);
        Ok(())
    }

    /// The versions to install here, which follow `locked` wherever this machine can, and under
    /// `--frozen` everywhere but in the overridden packages. `runs`: this engine can run every row.
    fn versions_here(&mut self, locked: &Versions, runs: bool) -> Result<Resolved, MarsError> {
        let frozen = self.request.options.frozen;
        let effective = self.effective(&self.loaded.local)?;
        let options = ResolveOptions {
            mode: if frozen {
                ResolveMode::Frozen
            } else {
                ResolveMode::Sync
            },
            stand_ins: self.loaded.old_lock.installed.stand_ins.clone(),
            ..self.options.clone()
        };
        // Every row replayed without the overrides, so what stops this one is theirs, except a row
        // this engine can't run.
        let theirs = |message: String| MarsError::FrozenViolation {
            message: format!(
                "the `[overrides]` in mars.local.toml change more than the packages they name: {message}"
            ),
        };
        let resolved = match self.resolver.versions(&effective, Some(locked), &options) {
            Ok(resolved) => resolved,
            Err(failed) => {
                return Err(match failed.report(None, self.diag) {
                    MarsError::FrozenViolation { message } if runs => theirs(message),
                    error => error,
                });
            }
        };
        if frozen {
            // The resolver holds a git package to its row, and a path to none.
            let moved = resolved.nodes.iter().find(|(name, node)| {
                !options.source_overrides.contains_key(name.as_str())
                    && locked.get(name.as_str()) != Some(&path_rows::row(node))
            });
            if let Some((name, _)) = moved {
                return Err(theirs(format!(
                    "`{name}` would not come from its row in mars.lock, but --frozen is set"
                )));
            }
        }
        Ok(resolved)
    }

    /// The graph of `resolved`, from [`Self::versions_here`]. What `everyone`'s resolution found is
    /// said too, once.
    fn install_here(
        &mut self,
        mut resolved: Resolved,
        everyone: Option<Resolved>,
    ) -> Result<ResolvedGraph, MarsError> {
        let effective = self.effective(&self.loaded.local)?;
        if let Some(everyone) = everyone {
            let mut notes: Vec<Note> = everyone.diagnostics;
            notes.retain(|note| matches!(note, Note::Note { .. }));
            resolved.diagnostics.retain(|note| !notes.contains(note));
            notes.append(&mut resolved.diagnostics);
            resolved.diagnostics = notes;
            for fallback in everyone.engine_fallbacks {
                if (resolved.engine_fallbacks.iter()).all(|here| here.source != fallback.source) {
                    resolved.engine_fallbacks.push(fallback);
                }
            }
        }
        self.resolver
            .finish(&effective, self.options, resolved, None, self.diag)
    }

    /// The effective configuration of `mars.toml` as it is now, a bump included.
    fn effective(&self, local: &LocalConfig) -> Result<EffectiveConfig, MarsError> {
        let user = crate::config::load_user_config()?;
        let config = self.loaded.config.clone();
        // Its diagnostics were said when the configuration was loaded.
        Ok(crate::config::merge_with_root(config, local.clone(), &user, self.root)?.0)
    }

    /// The package whose locked commit `error` says is gone.
    fn gone(&self, error: &MarsError) -> Option<SourceName> {
        let MarsError::CommitUnreachable { commit, .. } = error else {
            return None;
        };
        let at = |row: &crate::lock::LockedDependency| {
            let content = row.content.as_ref();
            row.commit.as_ref() == Some(commit)
                || content.is_some_and(|content| content.commit.as_ref() == Some(commit))
        };
        let (name, _) = self.locked.iter().find(|(_, row)| at(row))?;
        Some(name.clone())
    }

    /// The dependencies `mars.toml` declares that no row of `mars.lock` satisfies. Paths compare as
    /// written, since a folder that is missing here says nothing about the row.
    fn behind(&self) -> Result<Vec<String>, MarsError> {
        let config = &self.loaded.config;
        let mut behind = Vec::new();
        for (name, entry) in config.dependencies.iter().chain(&config.local_dependencies) {
            let (entry, _) = Entry::read(name.as_ref(), entry.clone(), Strictness::Consumer)
                .map_err(ConfigError::from)?;
            let mut id =
                (&crate::config::entry_source(&entry, self.root, None).declared_source_id).into();
            if let (SourceId::Path { canonical, .. }, Source::Path { path }) =
                (&mut id, &entry.source)
            {
                *canonical = path_rows::place("", &path.to_string_lossy());
            }
            let constraint: Constraint = Spec::of(&entry).constraint();
            if !(self.loaded.old_lock.versions.get(name))
                .is_some_and(|row| row_satisfies(row, &id, &constraint))
            {
                behind.push(name.to_string());
            }
        }
        Ok(behind)
    }
}

/// The packages whose row `new` adds, drops or changes.
fn changed(old: &Versions, new: &Versions) -> Vec<String> {
    let dropped = old.keys().filter(|name| !new.contains_key(*name));
    let other = new
        .iter()
        .filter(|(name, row)| old.get(*name) != Some(row))
        .map(|(name, _)| name);
    dropped.chain(other).map(ToString::to_string).collect()
}

fn quoted(names: &[String]) -> String {
    let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
    names.join(", ")
}
