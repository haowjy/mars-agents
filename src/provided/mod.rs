//! Host-provided bundles (`--provided-root`) and one-time cleanup of legacy `mars provide` state.
//!
//! Hosts pass their bundle directory to `mars sync --provided-root <host>@<version>=<dir>` (the
//! host layer, `sync::layers`) and to lookups (`build launch-bundle`, `agents`, `skills`) as
//! `--provided-root <dir>`. Nothing here installs into `.mars/skills/` outside sync.

mod source;
mod spec;

use std::collections::BTreeMap;
use std::path::Path;

use mars_schema::provider::provider_of;
use serde::Deserialize;

use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::layout::Layout;
use crate::lock::{CANONICAL_TARGET_ROOT, InstalledRecords, LockIndex};
use crate::types::DestPath;

pub(crate) use source::{display_path, source_name};
pub(crate) use spec::{ProvideSpec, excluded_items};

const LEGACY_PROVIDED_LOCK_VERSION: i64 = 1;

/// What the lock records on a `_provided-<host>` row beyond where the bundle is.
#[derive(Debug, Clone, Default)]
pub(crate) struct HostRecord {
    pub version: String,
    pub exclude: Vec<mars_schema::names::ItemName>,
}

/// Whether `name` can be a bundle's entry: not `_`/`.` plumbing (`__pycache__/`), and one path
/// component.
pub(crate) fn is_entry_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('_')
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
}

#[derive(Deserialize)]
struct LegacyProvidedLock {
    version: Option<i64>,
    #[serde(default)]
    providers: BTreeMap<String, LegacyProviderRecord>,
}

#[derive(Deserialize)]
struct LegacyProviderRecord {
    #[serde(default)]
    skills: Vec<String>,
}

/// Remove leftover skill copies, staged hooks/MCP directories, and `.mars/provided.lock` written
/// by `mars provide` in older builds.
///
/// Called by `mars sync` under the sync lock after resolution succeeds and before target building,
/// so a skill replaced by `--provided-root` or a package does not collide with the stale copy and
/// an upgraded project keeps no leftover files. A skill directory already claimed by `old_lock`
/// is left to the lock; a corrupt or unknown-version `provided.lock` is left untouched with a
/// warning.
pub(crate) fn cleanup_legacy_provided(
    layout: &Layout,
    old_lock: &InstalledRecords,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    let Some(lock_path) = layout.provided_lock() else {
        return Ok(());
    };
    let staging_dir = layout.store().join("provided");
    let has_lock = lock_path.symlink_metadata().is_ok();
    let has_staging = staging_dir.symlink_metadata().is_ok();
    if !has_lock && !has_staging {
        return Ok(());
    }

    if has_lock {
        let content = match std::fs::read_to_string(&lock_path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(source) => {
                return Err(MarsError::Io {
                    operation: "read legacy provided lock".to_string(),
                    path: lock_path,
                    source,
                });
            }
        };
        if !content.is_empty() {
            let wire: LegacyProvidedLock = match toml::from_str(&content) {
                Ok(wire) => wire,
                Err(error) => {
                    diag.warn_advisory(
                        "provided-lock-unusable",
                        format!(
                            "{} is unusable (failed to parse it: {error}); leaving legacy provided files untouched",
                            lock_path.display()
                        ),
                    );
                    return Ok(());
                }
            };
            if wire.version != Some(LEGACY_PROVIDED_LOCK_VERSION) {
                diag.warn_advisory(
                    "provided-lock-unusable",
                    format!(
                        "{} uses unsupported provided lock version {:?}; leaving legacy provided files untouched",
                        lock_path.display(),
                        wire.version
                    ),
                );
                return Ok(());
            }
            for (provider, record) in &wire.providers {
                if let Some(name) = record.skills.iter().find(|name| !is_skill_dir_name(name)) {
                    diag.warn_advisory(
                        "provided-lock-unusable",
                        format!(
                            "{} records `{name}` under provider `{provider}`, which is not a skill directory name; leaving legacy provided files untouched",
                            lock_path.display()
                        ),
                    );
                    return Ok(());
                }
                if let Some(name) = record
                    .skills
                    .iter()
                    .find(|name| provider_of(name) != Some(provider.as_str()))
                {
                    diag.warn_advisory(
                        "provided-lock-unusable",
                        format!(
                            "{} records `{name}` under provider `{provider}`, which is not one of its own `<skill>__{provider}` names; leaving legacy provided files untouched",
                            lock_path.display()
                        ),
                    );
                    return Ok(());
                }
            }

            let claims = LockIndex::new(old_lock);
            let skills_dir = layout.store().join("skills");
            for record in wire.providers.values() {
                for name in &record.skills {
                    let dest = DestPath::from(format!("skills/{name}"));
                    if !claims.contains_installed_output(CANONICAL_TARGET_ROOT, &dest) {
                        crate::platform::fs::safe_remove(&skills_dir.join(name))?;
                    }
                }
            }
        }
        match std::fs::remove_file(&lock_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(MarsError::Io {
                    operation: "remove legacy provided lock".to_string(),
                    path: lock_path,
                    source,
                });
            }
        }
    }

    if has_staging {
        crate::platform::fs::safe_remove(&staging_dir)?;
    }

    Ok(())
}

/// A recorded name resolves to one path component under `.mars/skills/`; a record from another
/// build must not be able to point a removal anywhere else.
fn is_skill_dir_name(name: &str) -> bool {
    use std::path::Component;
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}
