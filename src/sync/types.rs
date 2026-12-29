//! Shared types for the sync pipeline.

/// Options controlling sync behavior.
#[derive(Debug, Clone, Default)]
pub struct SyncOptions {
    /// Force overwrite local modifications and unmanaged collisions.
    pub force: bool,
    /// Run every step without writing to the project.
    pub dry_run: bool,
    /// Error if lock file would change (CI mode).
    pub frozen: bool,
    /// Force synchronous models cache + probe refresh.
    pub refresh_models: bool,
    /// Skip automatic models cache refresh.
    pub no_refresh_models: bool,
    /// Skip package `requires-mars` compatibility checks.
    pub ignore_requires_mars: bool,
    /// Skip package `requires-meridian` compatibility checks.
    pub ignore_requires_meridian: bool,
    /// `sync --diff`: a dry run that also reports what a real sync would overwrite or repair
    /// (a hand-edited config entry or native agent). Every other dry run leaves those to `--diff`.
    pub preview_warnings: bool,
    /// `sync --provided-root`: a host's bundle, read as the host layer.
    pub host: Option<crate::sync::layers::HostRoot>,
    /// Optional progress sink for transient terminal status updates.
    pub progress: Option<crate::progress::SharedProgress>,
}
