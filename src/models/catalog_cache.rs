//! Last-known-good models.dev snapshot and stale-while-revalidate lifecycle.
//!
//! One snapshot per user, in the Mars cache root, shared by every project and every Mars
//! build on the machine. It holds every provider, each provider's rows kept raw until read
//! ([`Catalog`]); a project's `catalog_providers` filters what it reads. The file name carries [`SNAPSHOT_SCHEMA`], so a build that reads another
//! format finds no file instead of rewriting the other build's.

use super::catalog::Catalog;
use super::catalog_api::fetch_models;
use crate::diagnostic::{Diagnostic, DiagnosticCategory, DiagnosticLevel};
use crate::error::MarsError;
use crate::types::managed_cmd;
use mars_schema::models::provider_filter;
use mars_schema::models::{CachedModel, provider_key_from_display};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

mod tracing {
    macro_rules! debug { ($($arg:tt)*) => { if cfg!(debug_assertions) { eprintln!($($arg)*); } }; }
    pub(super) use debug;
}

/// A project's view of the shared catalog snapshot.
#[derive(Debug, Clone, Default)]
pub struct ModelsCache {
    /// The rows the project's `catalog_providers` allows: what aliases resolve over and what
    /// is routable and listed.
    pub models: Vec<CachedModel>,
    pub fetched_at: Option<String>,
    /// Every provider's rows. A model's reasoning is read from the row of the provider its
    /// harness calls, which `catalog_providers` need not include (`opencode-go`).
    pub catalog: Catalog,
}

impl ModelsCache {
    /// The catalog is a pre-0.35 seed: it has rows but no model's reasoning.
    pub fn reasoning_data_missing(&self) -> bool {
        !self.models.is_empty() && self.models.iter().all(|model| model.reasoning.is_none())
    }
}

/// One durable, atomically replaced catalog record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Snapshot {
    #[serde(rename = "providers")]
    catalog: Catalog,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fetched_at: Option<String>,
    #[serde(default)]
    revision: u64,
    /// Set by a load that set the file aside, saying what was unreadable: "snapshot file", or
    /// the rows of the provider that did not decode.
    #[serde(skip)]
    unreadable: Option<String>,
}

/// What builds before the shared snapshot wrote into each project's `.mars/`: one flat list.
#[derive(Deserialize)]
struct LegacySnapshot {
    models: Vec<CachedModel>,
}

/// Bump when an older build could not read the file. The file name is the version, so the old
/// and new builds each keep their own.
const SNAPSHOT_SCHEMA: u32 = 2;
/// What builds before the shared snapshot wrote into each project's `.mars/`. Never written
/// now; read only to seed a machine that has no snapshot yet.
const LEGACY_PROJECT_CACHE_FILE: &str = "models-cache.json";
const CACHE_LOCK_FILE: &str = ".models-cache.lock";
const FETCH_FAIL_MARKER_FILE: &str = ".models-cache.last-fail";
/// Legacy claim file written by builds before `.models-cache.lock` replaced the 120s JSON lease.
const LEGACY_REFRESH_CLAIM_FILE: &str = ".models-cache.refresh-claim";
const ORPHAN_TEMP_MAX_AGE_SECS: u64 = 120;
pub(crate) const FETCH_FAIL_COOLDOWN_SECS: u64 = 300;
const FETCH_FAIL_COOLDOWN_REASON: &str = "recent fetch attempt failed; backing off (cooldown)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshMode {
    /// Return stale usable data immediately and refresh in a detached worker.
    Background,
    /// Refresh stale data in this process (used by the internal worker).
    Synchronous,
    Force,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BackgroundRefresh {
    Spawned,
    AlreadyInProgress,
    Cooldown,
    SpawnFailed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RefreshOutcome {
    AlreadyFresh,
    PeerRefreshed,
    Refreshed {
        models_count: usize,
        /// What was unreadable in the snapshot this one replaces.
        #[serde(skip_serializing_if = "Option::is_none")]
        replaced_unreadable: Option<String>,
    },
    Stale {
        refresh: BackgroundRefresh,
        last_failure: Option<String>,
    },
    StaleFallback {
        reason: String,
    },
    Offline,
}

/// What a refresh outcome tells the user, or `None` when it needs no word. A stale cache with
/// a refresh on its way loses nothing, so it is `Info`; a refresh that failed, was held off
/// after a failure or could not start leaves the user on stale data, so it is a `Warning`.
pub fn refresh_diagnostic(outcome: &RefreshOutcome) -> Option<Diagnostic> {
    let retry = managed_cmd("mars models refresh");
    // None of these says the sync fell short of the state it wanted.
    let diagnostic = |level, message: String| Diagnostic {
        category: Some(DiagnosticCategory::Advisory),
        ..Diagnostic::new(level, "models-cache-refresh", message)
    };
    match outcome {
        RefreshOutcome::Stale {
            refresh,
            last_failure,
        } => {
            let status = match refresh {
                BackgroundRefresh::Spawned => "background refresh started".to_string(),
                BackgroundRefresh::AlreadyInProgress => {
                    "background refresh already in progress".to_string()
                }
                BackgroundRefresh::Cooldown => {
                    "background refresh suppressed by cooldown".to_string()
                }
                BackgroundRefresh::SpawnFailed { reason } => {
                    format!("background refresh failed to spawn: {reason}")
                }
            };
            let previous = last_failure
                .as_ref()
                .map(|reason| format!("; previous refresh failed: {reason}"))
                .unwrap_or_default();
            let on_its_way = matches!(
                refresh,
                BackgroundRefresh::Spawned | BackgroundRefresh::AlreadyInProgress
            ) && last_failure.is_none();
            Some(diagnostic(
                if on_its_way {
                    DiagnosticLevel::Info
                } else {
                    DiagnosticLevel::Warning
                },
                format!("using stale models cache; {status}{previous} (`{retry}` retries now)"),
            ))
        }
        RefreshOutcome::StaleFallback { reason } => Some(diagnostic(
            DiagnosticLevel::Warning,
            format!(
                "models cache refresh failed: {reason}; using stale cache (`{retry}` retries now)"
            ),
        )),
        RefreshOutcome::Refreshed {
            replaced_unreadable: Some(what),
            ..
        } => Some(diagnostic(
            DiagnosticLevel::Warning,
            format!("models cache had an unreadable {what}; refetched it"),
        )),
        _ => None,
    }
}

pub fn now_unix_secs_value() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn now_unix_secs() -> String {
    now_unix_secs_value().to_string()
}

fn snapshot_file_name() -> String {
    format!("models-catalog-v{SNAPSHOT_SCHEMA}.json")
}

pub fn is_mars_offline() -> bool {
    match std::env::var("MARS_OFFLINE") {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        ),
        Err(_) => false,
    }
}
fn is_fresh(cache: &Snapshot, ttl_hours: u32) -> bool {
    if ttl_hours == 0 {
        return false;
    }
    if cache.catalog.is_empty() {
        return false;
    }

    let Some(fetched_str) = &cache.fetched_at else {
        return false;
    };
    let Ok(fetched) = fetched_str.parse::<u64>() else {
        return false;
    };

    let now = now_unix_secs_value();
    if fetched > now {
        return false;
    }

    (now - fetched) < (ttl_hours as u64) * 3600
}

fn is_usable(cache: &Snapshot) -> bool {
    !cache.catalog.is_empty()
}

#[derive(Serialize, Deserialize)]
struct FetchFailure {
    at: u64,
    reason: String,
}

fn read_fetch_fail_marker(dir: &Path) -> Option<FetchFailure> {
    let marker = dir.join(FETCH_FAIL_MARKER_FILE);
    let raw = std::fs::read_to_string(marker).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_fetch_fail_marker(dir: &Path, reason: &str) {
    let marker = dir.join(FETCH_FAIL_MARKER_FILE);
    let failure = FetchFailure {
        at: now_unix_secs_value(),
        reason: reason.to_string(),
    };
    let content = serde_json::to_vec(&failure).expect("fetch failure is serializable");
    if let Err(err) = crate::fs::atomic_write(&marker, &content) {
        tracing::debug!("failed to write models fetch failure marker: {err}");
    }
}

fn clear_fetch_fail_marker(dir: &Path) {
    let marker = dir.join(FETCH_FAIL_MARKER_FILE);
    if let Err(err) = std::fs::remove_file(marker)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::debug!("failed to clear models fetch failure marker: {err}");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockMode {
    Blocking,
    Try,
}

struct CatalogCache {
    /// The shared cache directory: snapshot, lock and failure marker.
    dir: PathBuf,
    /// The project's `.mars/`, read only to seed a machine with no snapshot.
    seed_dir: Option<PathBuf>,
    ttl_hours: u32,
    /// Providers a load must be able to decode: the project's, and the two Claude and Codex
    /// read a model's reasoning from, which `catalog_providers` need not include.
    needed: Vec<String>,
}

/// The snapshot, refreshed per `mode`, filtered to the project's `providers`.
/// `project_mars_dir` is the project's `.mars/`: its pre-snapshot catalog seeds a machine that
/// has none.
pub fn ensure_fresh_with_catalog_providers(
    project_mars_dir: &Path,
    ttl_hours: u32,
    mode: RefreshMode,
    providers: &[String],
) -> Result<(ModelsCache, RefreshOutcome), MarsError> {
    let (cache, outcome) =
        CatalogCache::new(Some(project_mars_dir), ttl_hours, providers)?.ensure(mode)?;
    Ok((view(cache, providers), outcome))
}

/// Entry point for the hidden worker command. Never selects Background, so it cannot recurse.
pub fn run_background_refresh(ttl_hours: u32, expected_revision: u64) -> Result<(), MarsError> {
    CatalogCache::new(None, ttl_hours, &[])?.run_worker(expected_revision)
}

/// The snapshot as it is on disk, filtered to `providers`, with no refresh.
pub fn read_cache(project_mars_dir: &Path, providers: &[String]) -> Result<ModelsCache, MarsError> {
    let snapshot = CatalogCache::new(Some(project_mars_dir), 0, providers)?.load()?;
    Ok(view(snapshot, providers))
}

/// Decodes only the providers the project allows; the rest stay raw in `catalog`.
fn view(snapshot: Snapshot, providers: &[String]) -> ModelsCache {
    ModelsCache {
        models: snapshot.catalog.rows_where(provider_filter(providers)),
        fetched_at: snapshot.fetched_at,
        catalog: snapshot.catalog,
    }
}

impl CatalogCache {
    fn new(
        seed_dir: Option<&Path>,
        ttl_hours: u32,
        providers: &[String],
    ) -> Result<Self, MarsError> {
        let mut needed = providers.to_vec();
        needed.extend(["anthropic".to_string(), "openai".to_string()]);
        Ok(Self {
            needed,
            dir: crate::platform::cache::global_cache_root()?,
            seed_dir: seed_dir.map(Path::to_path_buf),
            ttl_hours,
        })
    }

    fn snapshot_path(&self) -> PathBuf {
        self.dir.join(snapshot_file_name())
    }

    /// The shared snapshot; a missing or unreadable one falls back to the seed, then to empty.
    fn load(&self) -> Result<Snapshot, MarsError> {
        match read_snapshot(&self.snapshot_path()) {
            Ok(Some(snapshot)) => {
                let needed = provider_filter(&self.needed);
                match snapshot.catalog.undecodable(needed) {
                    None => Ok(snapshot),
                    Some(provider) => {
                        tracing::debug!("models cache rows for {provider} do not decode");
                        Ok(Snapshot {
                            unreadable: Some(format!("rows for `{provider}`")),
                            ..self.seed()
                        })
                    }
                }
            }
            Ok(None) => Ok(self.seed()),
            Err(err) => {
                tracing::debug!("models cache read failed, treating as empty: {err}");
                Ok(Snapshot {
                    unreadable: Some("snapshot file".to_string()),
                    ..self.seed()
                })
            }
        }
    }

    fn load_or_empty(&self) -> Snapshot {
        self.load().unwrap_or_else(|_| Snapshot::default())
    }

    /// The project's pre-snapshot catalog, stale by construction so it is refreshed but serves
    /// an offline first run.
    fn seed(&self) -> Snapshot {
        let Some(seed_dir) = &self.seed_dir else {
            return Snapshot::default();
        };
        read_legacy_snapshot(&seed_dir.join(LEGACY_PROJECT_CACHE_FILE))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    fn ensure(&self, mode: RefreshMode) -> Result<(Snapshot, RefreshOutcome), MarsError> {
        let dir = self.dir.as_path();
        let ttl_hours = self.ttl_hours;
        if mode == RefreshMode::Background && !is_mars_offline() {
            std::fs::create_dir_all(dir)?;
            let snapshot = self.load_or_empty();
            let observed_revision = snapshot.revision;
            if is_usable(&snapshot) {
                if is_fresh(&snapshot, ttl_hours) {
                    return Ok((snapshot, RefreshOutcome::AlreadyFresh));
                }
                return Ok(
                    self.schedule_background_refresh(observed_revision, snapshot, || {
                        self.spawn_background_refresh(observed_revision)
                    }),
                );
            }
        }
        self.refresh_with_fetcher(mode, None, LockMode::Blocking, fetch_models)
    }

    fn schedule_background_refresh(
        &self,
        observed_revision: u64,
        prior: Snapshot,
        spawn: impl FnOnce() -> std::io::Result<()>,
    ) -> (Snapshot, RefreshOutcome) {
        let dir = self.dir.as_path();
        let ttl_hours = self.ttl_hours;
        let lock_path = dir.join(CACHE_LOCK_FILE);
        let lock = match crate::fs::FileLock::try_acquire(&lock_path) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                let cache = self.load_or_empty();
                let outcome = if is_fresh(&cache, ttl_hours) {
                    RefreshOutcome::AlreadyFresh
                } else {
                    RefreshOutcome::Stale {
                        refresh: BackgroundRefresh::AlreadyInProgress,
                        last_failure: read_fetch_fail_marker(dir).map(|failure| failure.reason),
                    }
                };
                return (cache, outcome);
            }
            Err(error) => {
                return (
                    prior,
                    RefreshOutcome::Stale {
                        refresh: BackgroundRefresh::SpawnFailed {
                            reason: error.to_string(),
                        },
                        last_failure: read_fetch_fail_marker(dir).map(|failure| failure.reason),
                    },
                );
            }
        };

        // Recheck under the lock to close the read-to-lock race.
        let cache = self.load_or_empty();
        let failure = read_fetch_fail_marker(dir);
        let last_failure = failure.as_ref().map(|failure| failure.reason.clone());
        let now = now_unix_secs_value();
        if failure
            .as_ref()
            .is_some_and(|failure| now.saturating_sub(failure.at) < FETCH_FAIL_COOLDOWN_SECS)
        {
            return (
                cache,
                RefreshOutcome::Stale {
                    refresh: BackgroundRefresh::Cooldown,
                    last_failure,
                },
            );
        }
        if cache.revision != observed_revision && is_usable(&cache) {
            return (cache, RefreshOutcome::PeerRefreshed);
        }
        if is_fresh(&cache, ttl_hours) {
            return (cache, RefreshOutcome::AlreadyFresh);
        }

        // Release before spawning so the detached worker can take the same lock with
        // try_acquire without colliding with its own parent. If two parents race here,
        // the second worker exits immediately on try_acquire or revision mismatch.
        drop(lock);
        let refresh = match spawn() {
            Ok(()) => BackgroundRefresh::Spawned,
            Err(error) => BackgroundRefresh::SpawnFailed {
                reason: error.to_string(),
            },
        };
        (
            cache,
            RefreshOutcome::Stale {
                refresh,
                last_failure,
            },
        )
    }

    fn spawn_background_refresh(&self, expected_revision: u64) -> std::io::Result<()> {
        let ttl_hours = self.ttl_hours;
        let program = std::env::current_exe()?;
        let args = [
            OsString::from("models"),
            OsString::from("__refresh-catalog"),
            OsString::from("--refresh-after-hours"),
            OsString::from(ttl_hours.to_string()),
            OsString::from("--expected-revision"),
            OsString::from(expected_revision.to_string()),
        ];
        crate::platform::process::spawn_detached(program.as_os_str(), &args)
    }

    fn run_worker(&self, expected_revision: u64) -> Result<(), MarsError> {
        self.refresh_with_fetcher(
            RefreshMode::Synchronous,
            Some(expected_revision),
            LockMode::Try,
            fetch_models,
        )?;
        Ok(())
    }

    fn refresh_with_fetcher<F>(
        &self,
        mode: RefreshMode,
        expected_revision: Option<u64>,
        lock_mode: LockMode,
        fetcher: F,
    ) -> Result<(Snapshot, RefreshOutcome), MarsError>
    where
        F: FnOnce() -> Result<Vec<CachedModel>, MarsError>,
    {
        let dir = self.dir.as_path();
        let ttl_hours = self.ttl_hours;
        std::fs::create_dir_all(dir)?;

        let effective_mode = if is_mars_offline() {
            RefreshMode::Offline
        } else {
            mode
        };

        let prior = self.load_or_empty();

        if matches!(
            effective_mode,
            RefreshMode::Background | RefreshMode::Synchronous
        ) && is_fresh(&prior, ttl_hours)
        {
            return Ok((prior, RefreshOutcome::AlreadyFresh));
        }

        if effective_mode == RefreshMode::Offline {
            if is_usable(&prior) {
                return Ok((prior, RefreshOutcome::Offline));
            }
            return Err(unavailable(&prior, offline_unavailable_reason(mode)));
        }

        let lock_path = dir.join(CACHE_LOCK_FILE);
        let _guard = match lock_mode {
            LockMode::Blocking => crate::fs::FileLock::acquire(&lock_path)?,
            LockMode::Try => match crate::fs::FileLock::try_acquire(&lock_path)? {
                Some(guard) => guard,
                None => {
                    return Ok((
                        prior,
                        RefreshOutcome::Stale {
                            refresh: BackgroundRefresh::AlreadyInProgress,
                            last_failure: read_fetch_fail_marker(dir).map(|failure| failure.reason),
                        },
                    ));
                }
            },
        };

        remove_orphaned_temp_files(dir);
        remove_legacy_claim_file(dir);

        let snapshot = self.load_or_empty();
        let under_lock = snapshot.clone();
        if expected_revision.is_some_and(|expected| snapshot.revision != expected) {
            return Ok((under_lock, RefreshOutcome::AlreadyFresh));
        }
        if matches!(
            effective_mode,
            RefreshMode::Background | RefreshMode::Synchronous
        ) && is_fresh(&under_lock, ttl_hours)
        {
            return Ok((under_lock, RefreshOutcome::AlreadyFresh));
        }

        if mode != RefreshMode::Force && is_usable(&under_lock) {
            let now = now_unix_secs_value();
            if let Some(last_fail) = read_fetch_fail_marker(dir)
                && now.saturating_sub(last_fail.at) < FETCH_FAIL_COOLDOWN_SECS
            {
                return Ok((
                    under_lock,
                    RefreshOutcome::StaleFallback {
                        reason: FETCH_FAIL_COOLDOWN_REASON.to_string(),
                    },
                ));
            }
        }

        match fetcher() {
            Ok(models) if !models.is_empty() => {
                let models_count = models.len();
                let revision = snapshot.revision.checked_add(1).ok_or_else(|| {
                    MarsError::Config(crate::error::ConfigError::Invalid {
                        message: "catalog snapshot revision exhausted".to_string(),
                    })
                })?;
                let snapshot = Snapshot {
                    catalog: Catalog::from_rows(models),
                    fetched_at: Some(now_unix_secs()),
                    revision,
                    unreadable: None,
                };
                write_snapshot(dir, &snapshot)?;
                clear_fetch_fail_marker(dir);
                Ok((
                    snapshot,
                    RefreshOutcome::Refreshed {
                        models_count,
                        replaced_unreadable: under_lock.unreadable,
                    },
                ))
            }
            Ok(_) => fallback_to_stale_or_error(
                dir,
                under_lock,
                "API returned empty catalog".to_string(),
                "API returned an empty catalog and no prior cache exists".to_string(),
            ),
            Err(err) => fallback_to_stale_or_error(
                dir,
                under_lock,
                format!("fetch failed: {err}"),
                format!("automatic refresh failed: {err}"),
            ),
        }
    }
}

/// Records the failure so the cooldown holds whether or not stale data is there to serve.
fn fallback_to_stale_or_error(
    dir: &Path,
    under_lock: Snapshot,
    stale_reason: String,
    unavailable_reason: String,
) -> Result<(Snapshot, RefreshOutcome), MarsError> {
    write_fetch_fail_marker(dir, &stale_reason);
    if is_usable(&under_lock) {
        Ok((
            under_lock,
            RefreshOutcome::StaleFallback {
                reason: stale_reason,
            },
        ))
    } else {
        Err(unavailable(&under_lock, unavailable_reason))
    }
}

/// No usable catalog: say so, and when a file was there but unreadable, say that rather than
/// let it read as an empty cache.
fn unavailable(prior: &Snapshot, reason: String) -> MarsError {
    let reason = match &prior.unreadable {
        Some(what) => format!("the cached {what} is unreadable; {reason}"),
        None => reason,
    };
    MarsError::ModelCacheUnavailable { reason }
}

fn offline_unavailable_reason(requested_mode: RefreshMode) -> String {
    match requested_mode {
        RefreshMode::Offline => {
            "--no-refresh-models was passed and no cached catalog is available".to_string()
        }
        RefreshMode::Background | RefreshMode::Synchronous | RefreshMode::Force => {
            "MARS_OFFLINE is set and no cached catalog is available".to_string()
        }
    }
}

/// `None` when there is no file at `path`.
fn read_snapshot(path: &Path) -> Result<Option<Snapshot>, MarsError> {
    read_json(path)
}

/// The pre-snapshot per-project catalog, rows without a provider key given one. It carries no
/// reasoning data and is never fresh.
fn read_legacy_snapshot(path: &Path) -> Result<Option<Snapshot>, MarsError> {
    Ok(read_json::<LegacySnapshot>(path)?.map(|legacy| {
        let rows = legacy
            .models
            .into_iter()
            .map(|mut model| {
                if model.provider_key.is_empty() {
                    model.provider_key = provider_key_from_display(&model.provider);
                }
                model
            })
            .collect();
        Snapshot {
            catalog: Catalog::from_rows(rows),
            ..Snapshot::default()
        }
    }))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, MarsError> {
    match std::fs::read_to_string(path) {
        Ok(content) => serde_json::from_str::<T>(&content).map(Some).map_err(|e| {
            crate::error::ConfigError::Invalid {
                message: format!("failed to parse models cache: {e}"),
            }
            .into()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(MarsError::Io {
            operation: "read models cache".to_string(),
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn write_snapshot(dir: &Path, snapshot: &Snapshot) -> Result<(), MarsError> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(snapshot_file_name());
    let content = serde_json::to_vec(snapshot).map_err(|e| crate::error::ConfigError::Invalid {
        message: format!("failed to serialize models cache: {e}"),
    })?;
    crate::fs::atomic_write(&path, &content)?;
    Ok(())
}

/// `atomic_write` leaves its temp file behind when its process is killed mid-write, and a
/// snapshot is megabytes. A temp file older than [`ORPHAN_TEMP_MAX_AGE_SECS`] belongs to a
/// writer that is gone: a live `atomic_write` finishes in milliseconds.
fn remove_orphaned_temp_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let orphaned = entry.file_name().to_string_lossy().starts_with(".tmp")
            && entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age.as_secs() >= ORPHAN_TEMP_MAX_AGE_SECS);
        if orphaned && let Err(err) = std::fs::remove_file(entry.path()) {
            tracing::debug!("failed to remove orphaned cache temp file: {err}");
        }
    }
}

/// Best-effort cleanup of the legacy JSON claim file written by older Mars builds.
fn remove_legacy_claim_file(dir: &Path) {
    if let Err(err) = std::fs::remove_file(dir.join(LEGACY_REFRESH_CLAIM_FILE))
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::debug!("failed to remove legacy catalog refresh claim: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    fn sample_model(id: &str) -> CachedModel {
        CachedModel {
            id: id.to_string(),
            provider: "Anthropic".to_string(),
            provider_key: "anthropic".to_string(),
            ..CachedModel::default()
        }
    }

    fn test_cache(dir: &Path) -> CatalogCache {
        CatalogCache {
            dir: dir.to_path_buf(),
            seed_dir: None,
            ttl_hours: 24,
            needed: vec!["anthropic".to_string(), "openai".to_string()],
        }
    }

    fn stale_snapshot(revision: u64) -> Snapshot {
        Snapshot {
            catalog: Catalog::from_rows(vec![sample_model("claude-old")]),
            fetched_at: Some(now_unix_secs_value().saturating_sub(48 * 3600).to_string()),
            revision,
            unreadable: None,
        }
    }

    #[test]
    fn background_refresh_skips_when_os_lock_is_held() {
        let temp = tempfile::tempdir().unwrap();
        let cache = test_cache(temp.path());
        let stale = stale_snapshot(1);
        write_snapshot(temp.path(), &stale).unwrap();

        let _held = crate::fs::FileLock::acquire(&temp.path().join(CACHE_LOCK_FILE)).unwrap();

        let mut spawned = false;
        let (_snapshot, outcome) = cache.schedule_background_refresh(1, stale, || {
            spawned = true;
            Ok(())
        });

        assert!(!spawned, "must not spawn when lock is held");
        assert_eq!(
            outcome,
            RefreshOutcome::Stale {
                refresh: BackgroundRefresh::AlreadyInProgress,
                last_failure: None,
            }
        );
        assert!(!temp.path().join(LEGACY_REFRESH_CLAIM_FILE).exists());
    }

    #[test]
    fn worker_skips_when_os_lock_is_held() {
        let temp = tempfile::tempdir().unwrap();
        let cache = test_cache(temp.path());
        write_snapshot(temp.path(), &stale_snapshot(1)).unwrap();

        let _held = crate::fs::FileLock::acquire(&temp.path().join(CACHE_LOCK_FILE)).unwrap();

        let mut fetched = false;
        let (_snapshot, outcome) = cache
            .refresh_with_fetcher(RefreshMode::Synchronous, Some(1), LockMode::Try, || {
                fetched = true;
                Ok(vec![sample_model("claude-new")])
            })
            .unwrap();

        assert!(!fetched, "worker must not fetch when lock is held");
        assert_eq!(
            outcome,
            RefreshOutcome::Stale {
                refresh: BackgroundRefresh::AlreadyInProgress,
                last_failure: None,
            }
        );
    }

    #[test]
    fn foreground_refresh_blocks_until_lock_released_and_reuses_fresh_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        write_snapshot(&dir, &stale_snapshot(1)).unwrap();

        let held = crate::fs::FileLock::acquire(&dir.join(CACHE_LOCK_FILE)).unwrap();
        let fetched = Arc::new(AtomicBool::new(false));
        let (done_tx, done_rx) = mpsc::channel();

        let worker_dir = dir.clone();
        let worker_fetched = Arc::clone(&fetched);
        let handle = std::thread::spawn(move || {
            let cache = test_cache(&worker_dir);
            let result = cache.refresh_with_fetcher(
                RefreshMode::Synchronous,
                None,
                LockMode::Blocking,
                || {
                    worker_fetched.store(true, Ordering::SeqCst);
                    Ok(vec![sample_model("claude-refetched")])
                },
            );
            done_tx.send(result).unwrap();
        });

        // Foreground refresh must remain blocked while the lock is held.
        assert!(
            done_rx.recv_timeout(Duration::from_millis(80)).is_err(),
            "foreground refresh returned before the lock was released"
        );

        // Publish a fresh snapshot before releasing the lock.
        let fresh = Snapshot {
            catalog: Catalog::from_rows(vec![sample_model("claude-fresh")]),
            fetched_at: Some(now_unix_secs()),
            revision: 2,
            unreadable: None,
        };
        write_snapshot(&dir, &fresh).unwrap();
        drop(held);

        let (snapshot, outcome) = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("foreground refresh did not resume after lock release")
            .unwrap();
        handle.join().unwrap();

        assert_eq!(outcome, RefreshOutcome::AlreadyFresh);
        assert_eq!(snapshot.revision, 2);
        assert!(
            !fetched.load(Ordering::SeqCst),
            "foreground refresh must reuse freshly written snapshot without refetching"
        );
    }

    #[test]
    fn refresh_removes_legacy_claim_file() {
        let temp = tempfile::tempdir().unwrap();
        let cache = test_cache(temp.path());
        let legacy_claim = temp.path().join(LEGACY_REFRESH_CLAIM_FILE);
        std::fs::write(&legacy_claim, r#"{"token":"old","at":0}"#).unwrap();

        let (_snapshot, outcome) = cache
            .refresh_with_fetcher(RefreshMode::Synchronous, None, LockMode::Blocking, || {
                Ok(vec![sample_model("claude-new")])
            })
            .unwrap();

        assert!(matches!(outcome, RefreshOutcome::Refreshed { .. }));
        assert!(!legacy_claim.exists());
    }
}
