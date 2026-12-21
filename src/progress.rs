//! Progress reporting seam for long-running library operations.
//!
//! Library code never writes to stdout or stderr directly; callers inject a [`ProgressSink`]
//! (or rely on [`NoopProgress`]) to render status updates in interactive terminals.

use std::fmt;
use std::sync::Arc;

/// Sink for transient, single-line status updates during long-running operations.
pub trait ProgressSink: Send + Sync + fmt::Debug {
    /// Display a transient status line, replacing any previous status line.
    fn status(&self, msg: &str);

    /// Clear any currently displayed status line.
    fn clear(&self);
}

/// Default no-op sink used when no terminal progress reporter is attached.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopProgress;

impl ProgressSink for NoopProgress {
    fn status(&self, _msg: &str) {}
    fn clear(&self) {}
}

/// Shared handle to a [`ProgressSink`].
pub type SharedProgress = Arc<dyn ProgressSink>;

/// Return a shared no-op progress sink.
pub fn noop() -> SharedProgress {
    Arc::new(NoopProgress)
}
