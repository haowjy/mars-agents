//! Git commands that talk to a remote, ended when the remote goes silent.
//!
//! A git command waits for its server with no time limit. The limit here is on silence, not on the
//! whole command, and it never counts the time a person takes at a password, passphrase or
//! security key: no clock outside git can tell that wait from a dead server, so the program that
//! holds the connection keeps the time.
//!
//! - ssh times every wait for the server itself (`ConnectTimeout` and `ServerAlive*`).
//! - curl times a request once it has sent it (`http.lowSpeed*`), but not the connection, the TLS
//!   handshake or a proxy before it. Git asks for a login only after the server has answered, so
//!   until then the silence is measured here, on git's trace of what curl does.

use std::ffi::OsString;
use std::io::{self, Read, Seek};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use mars_schema::git_url::canonicalize_git_url;
use wait_timeout::ChildExt;

use super::process::{
    ProcessTreeGuard, display_command, git_config, git_result, remove_git_local_env,
};
use crate::error::{MarsError, SilentRemote};

/// Git servers send a keepalive every 5 seconds while they prepare an answer
/// (`uploadpack.keepAlive`), and Cargo gives up at 30 after two retries. Mars doesn't retry.
const SILENCE_LIMIT_SECS: u64 = 60;

/// How often the wait for a first HTTP answer looks at the trace.
const TRACE_POLL: Duration = Duration::from_millis(250);

/// Run a git command that contacts `url`. It may ask the user for a password on the terminal.
pub(crate) fn run_remote_git(
    args: &[&str],
    cwd: &Path,
    url: &str,
    context: &str,
) -> Result<String, MarsError> {
    run(args, cwd, url, context, Command::spawn)
}

/// The same, started by `spawn` away from the terminal. It asks for no password, on a terminal, in
/// a window or through an askpass program: one it needs makes it fail.
pub(crate) fn run_background_remote_git(
    args: &[&str],
    cwd: &Path,
    url: &str,
    context: &str,
    spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
) -> Result<String, MarsError> {
    run(args, cwd, url, context, |command| {
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("SSH_ASKPASS", "")
            .env("SSH_ASKPASS_REQUIRE", "never")
            .env("GCM_INTERACTIVE", "never");
        spawn(command)
    })
}

fn run(
    args: &[&str],
    cwd: &Path,
    url: &str,
    context: &str,
    spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
) -> Result<String, MarsError> {
    // Files, not pipes: nothing has to drain them, and a helper that outlives git holds up no one.
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let trace = tempfile::NamedTempFile::new()?;

    let mut command = Command::new("git");
    remove_git_local_env(&mut command);
    limit_silence(&mut command, cwd);
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_TRACE_CURL", trace.path())
        .env("GIT_TRACE_CURL_NO_DATA", "1")
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?);
    let mut child = spawn(&mut command).map_err(|error| MarsError::GitCli {
        command: display_command(args),
        message: format!(
            "{context} (cwd: {}): failed to execute git: {error}",
            cwd.display()
        ),
    })?;

    let silent = |detail: String| {
        MarsError::RemoteSilent(SilentRemote {
            remote: canonicalize_git_url(url),
            detail,
        })
    };
    let Some(status) = wait_while_answering(&mut child, trace.path())? else {
        return Err(silent(format!(
            "no answer for {SILENCE_LIMIT_SECS} seconds"
        )));
    };
    let stdout = read_back(&mut stdout)?;
    let stderr = read_back(&mut stderr)?;
    if !status.success()
        && let Some(detail) = timed_out(&stderr)
    {
        return Err(silent(detail));
    }
    git_result(args, context, status, &stdout, &stderr)
}

/// Make curl and ssh give up on a silent server. A low-speed limit the user set for git, and the
/// options in their own ssh command, stay as they are.
fn limit_silence(command: &mut Command, cwd: &Path) {
    let user =
        git_config(cwd, r"^(http\.lowspeed(limit|time)|core\.sshcommand)$").unwrap_or_default();
    let configured = |name: &str| {
        user.iter()
            .rfind(|(key, _)| key == name)
            .map(|(_, value)| value)
    };
    // Fewer than 1 byte a second for the whole time: any movement at all keeps a clone going.
    for (key, value) in [
        ("http.lowspeedlimit", 1),
        ("http.lowspeedtime", SILENCE_LIMIT_SECS),
    ] {
        if configured(key).is_none() {
            command.arg("-c").arg(format!("{key}={value}"));
        }
    }

    let ssh = std::env::var_os("GIT_SSH_COMMAND")
        .or_else(|| configured("core.sshcommand").map(OsString::from));
    let mut ssh = match ssh {
        Some(ssh) => ssh,
        None if std::env::var_os("GIT_SSH").is_some() => return,
        None => OsString::from("ssh"),
    };
    // Another program (`plink`, a wrapper) may not take OpenSSH's options.
    if is_openssh(&ssh.to_string_lossy()) {
        // `ServerAlive*` also times the key exchange and the login.
        ssh.push(format!(
            " -o ConnectTimeout={SILENCE_LIMIT_SECS} -o ServerAliveInterval={} -o ServerAliveCountMax=4",
            SILENCE_LIMIT_SECS / 4
        ));
        command.env("GIT_SSH_COMMAND", ssh);
    }
}

/// Whether the shell command `command` runs a program named `ssh`.
fn is_openssh(command: &str) -> bool {
    let command = command.trim_start();
    let program = match command.strip_prefix(['"', '\'']) {
        Some(quoted) => quoted.split(['"', '\'']).next(),
        None => command.split_whitespace().next(),
    };
    let name = program.and_then(|program| program.rsplit(['/', '\\']).next());
    matches!(name, Some("ssh" | "ssh.exe"))
}

/// Wait for git. `None` when curl started and then nothing happened for the limit before a server
/// answered; git and its helpers are gone by then.
fn wait_while_answering(
    child: &mut Child,
    trace: &Path,
) -> io::Result<Option<std::process::ExitStatus>> {
    let mut helpers = ProcessTreeGuard::for_descendants(child);
    let mut seen = 0;
    let mut last_change = Instant::now();
    let status = loop {
        if let Some(status) = child.wait_timeout(TRACE_POLL)? {
            break status;
        }
        let trace = std::fs::read(trace)?;
        if String::from_utf8_lossy(&trace).contains("<= Recv header") {
            break child.wait()?;
        }
        if trace.len() != seen {
            seen = trace.len();
            last_change = Instant::now();
        }
        // Without curl there is no trace, and ssh keeps the time.
        if seen > 0 && last_change.elapsed() >= Duration::from_secs(SILENCE_LIMIT_SECS) {
            // Losing its helper, git removes a clone it began and exits.
            helpers.kill();
            if child.wait_timeout(Duration::from_secs(5))?.is_none() {
                child.kill()?;
                child.wait()?;
            }
            return Ok(None);
        }
    };
    helpers.release();
    Ok(Some(status))
}

fn read_back(file: &mut std::fs::File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.rewind()?;
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// What curl or ssh said when it gave up on a silent server. Neither translates its messages.
fn timed_out(stderr: &[u8]) -> Option<String> {
    String::from_utf8_lossy(stderr)
        .lines()
        .filter(|line| !line.starts_with("remote:"))
        .find(|line| {
            ["Operation too slow", "timed out", "not responding"]
                .iter()
                .any(|sign| line.contains(sign))
        })
        // `fatal: unable to access '<url>': <reason>`
        .map(|line| line.rsplit("': ").next().unwrap_or(line).trim().to_string())
}
