//! TTY-gated single-line progress reporter for `stderr`.
//!
//! Silent whenever `--json` is active or `stderr` is not a terminal.
//! Guards writes behind a `Mutex` so parallel fetch workers never interleave output.

use std::fmt;
use std::io::{IsTerminal, Write};
use std::sync::{Arc, Mutex};

use crate::progress::ProgressSink;

const CLEAR_LINE: &str = "\r\x1b[2K";

struct WriterState {
    writer: Box<dyn Write + Send>,
    active: bool,
}

impl WriterState {
    fn write_status(&mut self, msg: &str) {
        let _ = write!(self.writer, "{CLEAR_LINE}{msg}");
        let _ = self.writer.flush();
        self.active = true;
    }

    fn clear_if_active(&mut self) {
        if !self.active {
            return;
        }
        let _ = write!(self.writer, "{CLEAR_LINE}");
        let _ = self.writer.flush();
        self.active = false;
    }
}

/// Single-line `stderr` progress reporter for interactive terminals.
pub(crate) struct TerminalProgress {
    state: Option<Mutex<WriterState>>,
}

impl fmt::Debug for TerminalProgress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalProgress")
            .field("enabled", &self.state.is_some())
            .finish()
    }
}

impl TerminalProgress {
    /// Create a progress reporter that writes to `stderr` only when `!json` and `stderr` is a TTY.
    pub(crate) fn new(json: bool) -> Arc<Self> {
        let enabled = !json && std::io::stderr().is_terminal();
        let state = enabled.then(|| {
            Mutex::new(WriterState {
                writer: Box::new(std::io::stderr()),
                active: false,
            })
        });
        Arc::new(Self { state })
    }

    /// Return a `SharedProgress` handle for library options.
    pub(crate) fn shared(self: &Arc<Self>) -> crate::progress::SharedProgress {
        Arc::clone(self) as crate::progress::SharedProgress
    }

    #[cfg(test)]
    fn with_writer(writer: impl Write + Send + 'static) -> Self {
        Self {
            state: Some(Mutex::new(WriterState {
                writer: Box::new(writer),
                active: false,
            })),
        }
    }
}

impl ProgressSink for TerminalProgress {
    fn status(&self, msg: &str) {
        let Some(state) = &self.state else {
            return;
        };
        if let Ok(mut guard) = state.lock() {
            guard.write_status(msg);
        }
    }

    fn clear(&self) {
        let Some(state) = &self.state else {
            return;
        };
        if let Ok(mut guard) = state.lock() {
            guard.clear_if_active();
        }
    }
}

impl Drop for TerminalProgress {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::NoopProgress;

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);

    impl SharedBuf {
        fn contents(&self) -> String {
            let bytes = self.0.lock().unwrap().clone();
            String::from_utf8(bytes).unwrap()
        }
    }

    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn noop_progress_is_silent_and_safe() {
        let sink = NoopProgress;
        sink.status("Resolving 3 sources (1/3)...");
        sink.clear();
        let shared = crate::progress::noop();
        shared.status("Fetching 2 packages (2/2)...");
        shared.clear();
    }

    #[test]
    fn terminal_progress_formats_updates_and_clears_once() {
        let buf = SharedBuf::default();
        let progress = TerminalProgress::with_writer(buf.clone());

        // Clearing before any status is written emits nothing.
        progress.clear();
        assert_eq!(buf.contents(), "");

        progress.status("Resolving 2 sources (1/2)...");
        progress.status("Resolving 2 sources (2/2)...");
        progress.clear();
        // Second clear after already cleared emits nothing.
        progress.clear();

        assert_eq!(
            buf.contents(),
            "\r\x1b[2KResolving 2 sources (1/2)...\r\x1b[2KResolving 2 sources (2/2)...\r\x1b[2K"
        );
    }

    #[test]
    fn terminal_progress_clears_on_drop_when_active() {
        let buf = SharedBuf::default();
        {
            let progress = TerminalProgress::with_writer(buf.clone());
            progress.status("Syncing 3 targets...");
        }
        assert_eq!(buf.contents(), "\r\x1b[2KSyncing 3 targets...\r\x1b[2K");
    }

    #[test]
    fn terminal_progress_disabled_in_json_mode() {
        let progress = TerminalProgress::new(true);
        assert!(progress.state.is_none());
        progress.status("should not print");
        progress.clear();
    }
}
