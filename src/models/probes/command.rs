//! What the probes that run a harness's model-listing command share: the timeout, the run
//! and the cleanup of its output.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use wait_timeout::ChildExt;

const DEFAULT_PROBE_TIMEOUT_SECS: u64 = 5;

pub(super) fn probe_timeout() -> Duration {
    std::env::var("MARS_PROBE_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(DEFAULT_PROBE_TIMEOUT_SECS))
}

/// Why a probe command produced no output.
#[derive(Debug)]
pub(super) enum CommandError {
    /// The binary never ran: the spawn failed, or the shell reported it could not execute it
    /// (126) or find it (127, which `env` also returns for a missing interpreter such as
    /// `node`). That says what this process's environment lacks, not what the harness answered,
    /// so it is never written to the cache shared by every shell.
    NotStarted(String),
    /// The binary ran and crashed, hung or printed something unusable.
    Failed(String),
}

impl CommandError {
    pub(super) fn is_not_started(&self) -> bool {
        matches!(self, Self::NotStarted(_))
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::NotStarted(message) | Self::Failed(message)) = self;
        f.write_str(message)
    }
}

impl CommandError {
    fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}

/// Run `program` and return its stdout, or its stderr when stdout is blank (pi 0.75+ may print
/// its CLI text to stderr only).
pub(super) fn run_command(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, CommandError> {
    let mut cmd = Command::new(program);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|error| CommandError::NotStarted(format!("spawn failed: {error}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| CommandError::failed("stdout capture unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| CommandError::failed("stderr capture unavailable"))?;
    let stdout_reader = thread::spawn(move || read_stream_to_end(stdout, "stdout"));
    let stderr_reader = thread::spawn(move || read_stream_to_end(stderr, "stderr"));

    match child
        .wait_timeout(timeout)
        .map_err(|error| CommandError::failed(format!("wait failed: {error}")))?
    {
        Some(status) if status.success() => {
            let stdout = stdout_reader
                .join()
                .map_err(|_| CommandError::failed("stdout reader panicked"))??;
            let stderr = stderr_reader
                .join()
                .map_err(|_| CommandError::failed("stderr reader panicked"))??;
            let stdout = String::from_utf8(stdout)
                .map_err(|error| CommandError::failed(format!("invalid utf8 stdout: {error}")))?;
            let stderr = String::from_utf8(stderr)
                .map_err(|error| CommandError::failed(format!("invalid utf8 stderr: {error}")))?;
            Ok(if stdout.trim().is_empty() {
                stderr
            } else {
                stdout
            })
        }
        Some(status) => {
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            let code = status.code();
            let message = format!("exit code {}", code.unwrap_or(-1));
            Err(if matches!(code, Some(126 | 127)) {
                CommandError::NotStarted(message)
            } else {
                CommandError::Failed(message)
            })
        }
        None => {
            #[cfg(unix)]
            {
                // SAFETY: `child` was spawned in its own process group (`process_group(0)`),
                // so signalling `-pid` reaches any grandchild holding stdout/stderr pipes.
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            // Detach reader threads instead of joining: if a grandchild escaped with an open pipe
            // (e.g. on Windows), joining would exceed the probe timeout.
            drop(stdout_reader);
            drop(stderr_reader);
            Err(CommandError::failed("timeout"))
        }
    }
}

fn read_stream_to_end(mut stream: impl Read, label: &str) -> Result<Vec<u8>, CommandError> {
    let mut output = Vec::new();
    stream
        .read_to_end(&mut output)
        .map(|_| output)
        .map_err(|error| CommandError::failed(format!("{label} read failed: {error}")))
}

pub(super) fn resolve_command(cmd: &str) -> PathBuf {
    let resolver = crate::harness::host::PathExecutableResolver;
    crate::harness::host::resolve_binary_path(cmd, &resolver).unwrap_or_else(|| cmd.into())
}

pub(super) fn strip_ansi(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            while let Some(&next) = chars.peek() {
                chars.next();
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            result.push(ch);
        }
    }

    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn timeout_returns_while_a_grandchild_holds_the_output_pipes() {
        let started = Instant::now();
        let result = run_command(
            Path::new("/bin/sh"),
            &["-c", "sleep 30 & sleep 30"],
            Duration::from_secs(1),
        );
        assert!(matches!(result, Err(CommandError::Failed(ref message)) if message == "timeout"));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
