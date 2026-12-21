//! Progress reporting seam for long-running library operations.
//!
//! Library code never writes to stdout or stderr directly; callers optionally inject a
//! [`ProgressSink`] to render status updates in interactive terminals.

use std::fmt;
use std::sync::Arc;

/// Sink for transient, single-line status updates during long-running operations.
pub trait ProgressSink: Send + Sync + fmt::Debug {
    /// Display a transient status line, replacing any previous status line.
    fn status(&self, msg: &str);

    /// Clear any currently displayed status line.
    fn clear(&self);
}

/// Shared handle to a [`ProgressSink`].
pub type SharedProgress = Arc<dyn ProgressSink>;
