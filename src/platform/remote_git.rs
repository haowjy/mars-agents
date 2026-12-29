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
    BackgroundGroup, ProcessTreeGuard, display_command, git_config, git_result,
    remove_git_local_env,
};
use crate::error::{MarsError, SilentRemote};

/// Git servers send a keepalive every 5 seconds while they prepare an answer
/// (`uploadpack.keepAlive`), and Cargo gives up at 30 after two retries. Mars doesn't retry.
const SILENCE_LIMIT_SECS: u64 = 60;

/// The limit for a lookup Mars can do without. It is two of those keepalives, and a launch may be
/// waiting for it.
const OPTIONAL_SILENCE_LIMIT_SECS: u64 = 10;

/// How often the wait for a first HTTP answer looks at the trace.
const TRACE_POLL: Duration = Duration::from_millis(250);

/// Whether a git command may ask the user for a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Login {
    Ask,
    /// One that needs a password fails, and so does one whose server stays silent for a few
    /// seconds: Mars can do without the answer.
    Never,
}

impl Login {
    /// Run a git command that contacts `url`.
    pub(crate) fn run(
        self,
        args: &[&str],
        cwd: &Path,
        url: &str,
        context: &str,
    ) -> Result<String, MarsError> {
        match self {
            Self::Ask => run_remote_git(args, cwd, url, context),
            Self::Never => {
                let mut group = BackgroundGroup::new()?;
                let limit = OPTIONAL_SILENCE_LIMIT_SECS;
                run_unattended(args, cwd, url, context, limit, |command| {
                    group.spawn(command)
                })
            }
        }
    }
}

/// Run a git command that contacts `url`. It may ask the user for a password on the terminal.
pub(crate) fn run_remote_git(
    args: &[&str],
    cwd: &Path,
    url: &str,
    context: &str,
) -> Result<String, MarsError> {
    run(args, cwd, url, context, SILENCE_LIMIT_SECS, Command::spawn)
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
    run_unattended(args, cwd, url, context, SILENCE_LIMIT_SECS, spawn)
}

fn run_unattended(
    args: &[&str],
    cwd: &Path,
    url: &str,
    context: &str,
    silence_secs: u64,
    spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
) -> Result<String, MarsError> {
    run(args, cwd, url, context, silence_secs, |command| {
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
    silence_secs: u64,
    spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
) -> Result<String, MarsError> {
    // Files, not pipes: nothing has to drain them, and a helper that outlives git holds up no one.
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let trace = tempfile::NamedTempFile::new()?;

    let mut command = Command::new("git");
    remove_git_local_env(&mut command);
    limit_silence(&mut command, cwd, silence_secs);
    command
        .args(args)
        .current_dir(cwd)
        .env("LC_MESSAGES", "C")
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
    let Some(status) = wait_while_answering(&mut child, trace.path(), silence_secs)? else {
        return Err(silent(format!("no answer for {silence_secs} seconds")));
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
fn limit_silence(command: &mut Command, cwd: &Path, silence_secs: u64) {
    let user = git_config(
        cwd,
        r"^(http\.lowspeed(limit|time)|core\.sshcommand|ssh\.variant)$",
    )
    .unwrap_or_default();
    let configured = |name: &str| {
        user.iter()
            .rfind(|(key, _)| key == name)
            .map(|(_, value)| value)
    };
    // Fewer than 1 byte a second for the whole time: any movement at all keeps a clone going.
    for (key, value) in [
        ("http.lowspeedlimit", 1),
        ("http.lowspeedtime", silence_secs),
    ] {
        if configured(key).is_none() {
            command.arg("-c").arg(format!("{key}={value}"));
        }
    }

    let variant = std::env::var("GIT_SSH_VARIANT")
        .ok()
        .or_else(|| configured("ssh.variant").cloned());
    if let Some(variant) = variant
        && !variant.is_empty()
        && !variant.eq_ignore_ascii_case("auto")
        && !variant.eq_ignore_ascii_case("ssh")
    {
        return;
    }

    let ssh = std::env::var_os("GIT_SSH_COMMAND")
        .or_else(|| configured("core.sshcommand").map(OsString::from));
    let mut ssh = match ssh {
        Some(ssh) => ssh,
        None if std::env::var_os("GIT_SSH").is_some() => return,
        None => OsString::from("ssh"),
    };
    // Another program (`plink`, a wrapper) or a shell command with `--`/operators may not take
    // trailing OpenSSH options.
    if can_append_openssh_options(&ssh.to_string_lossy()) {
        // `ServerAlive*` also times the key exchange and the login.
        ssh.push(format!(
            " -o ConnectTimeout={silence_secs} -o ServerAliveInterval={} -o ServerAliveCountMax=4",
            silence_secs / 4
        ));
        command.env("GIT_SSH_COMMAND", ssh);
    }
}

/// Whether `command` runs a plain OpenSSH `ssh` invocation that can safely take trailing `-o`
/// options.
fn can_append_openssh_options(command: &str) -> bool {
    let command = command.trim();
    let program = match command.strip_prefix(['"', '\'']) {
        Some(quoted) => quoted.split(['"', '\'']).next(),
        None => command.split_whitespace().next(),
    };
    let name = program.and_then(|program| program.rsplit(['/', '\\']).next());
    if !matches!(name, Some("ssh" | "ssh.exe")) {
        return false;
    }
    if command.contains([';', '&', '|', '#', '\n', '\r']) {
        return false;
    }
    !command.split_whitespace().any(|token| token == "--")
}

/// Whether the git server has sent an HTTP response header (or a proxy rejected or challenged
/// `CONNECT`). Ignores an HTTP proxy's 2xx `CONNECT` tunnel response, because the TLS handshake to
/// the git server happens after it and curl's `http.lowSpeedTime` does not start until then.
fn server_answered(trace: &str) -> bool {
    let mut in_connect = false;
    for line in trace.lines() {
        if let Some((_, header)) = line.split_once("=> Send header: ") {
            if header.starts_with("CONNECT ") {
                in_connect = true;
            } else if header
                .rsplit_once(' ')
                .is_some_and(|(_, version)| version.starts_with("HTTP/"))
            {
                in_connect = false;
            }
        } else if let Some((_, header)) = line.split_once("<= Recv header: ") {
            if !in_connect {
                return true;
            }
            if header.starts_with("HTTP/")
                && header
                    .split_whitespace()
                    .nth(1)
                    .is_some_and(|status| !status.starts_with('2'))
            {
                return true;
            }
        }
    }
    false
}

/// Wait for git. `None` when curl started and then nothing happened for the limit before a server
/// answered; git and its helpers are gone by then.
fn wait_while_answering(
    child: &mut Child,
    trace: &Path,
    silence_secs: u64,
) -> io::Result<Option<std::process::ExitStatus>> {
    let mut helpers = ProcessTreeGuard::for_descendants(child);
    let mut seen = 0;
    let mut last_change = Instant::now();
    let status = loop {
        if let Some(status) = child.wait_timeout(TRACE_POLL)? {
            break status;
        }
        let trace = std::fs::read(trace)?;
        if server_answered(&String::from_utf8_lossy(&trace)) {
            break child.wait()?;
        }
        if trace.len() != seen {
            seen = trace.len();
            last_change = Instant::now();
        }
        // Without curl there is no trace, and ssh keeps the time.
        if seen > 0 && last_change.elapsed() >= Duration::from_secs(silence_secs) {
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

/// What curl or ssh said when it gave up on a silent server.
fn timed_out(stderr: &[u8]) -> Option<String> {
    for line in String::from_utf8_lossy(stderr).lines() {
        let line = line.trim();
        if line.starts_with("remote:") {
            continue;
        }
        // `fatal: unable to access '<url>': <reason>`
        if let Some(rest) = line.strip_prefix("fatal: unable to access '")
            && let Some((_, reason)) = rest.rsplit_once("': ")
        {
            if reason.contains("Operation too slow") || reason.contains("timed out") {
                return Some(reason.trim().to_string());
            }
            continue;
        }
        // `error: RPC failed; curl 28 <reason>`
        if let Some(reason) = line.strip_prefix("error: RPC failed; curl 28 ") {
            return Some(reason.trim().to_string());
        }
        // OpenSSH timeout messages.
        if (line.starts_with("ssh: ")
            || line.starts_with("Connection ")
            || line.starts_with("Timeout, server "))
            && (line.contains("timed out") || line.contains("not responding"))
        {
            return Some(line.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_answered_ignores_proxy_connect_200_until_origin_replies() {
        let tunnel_only = "\
22:07:08.166849 http.c:804 => Send header: CONNECT example.invalid:443 HTTP/1.1
22:07:08.166852 http.c:804 => Send header: Host: example.invalid:443
22:07:08.167272 http.c:804 <= Recv header: HTTP/1.1 200 Connection Established
22:07:08.167280 http.c:804 <= Recv header: Proxy-Agent: squid
22:07:08.167285 http.c:804 <= Recv header:
22:07:08.194641 http.c:845 == Info: ALPN: curl offers h2,http/1.1
";
        assert!(!server_answered(tunnel_only));

        let with_origin_reply = format!(
            "{tunnel_only}\
22:07:09.000000 http.c:804 => Send header: GET /repo.git/info/refs?service=git-upload-pack HTTP/2
22:07:09.100000 http.c:804 <= Recv header: HTTP/2 200
"
        );
        assert!(server_answered(&with_origin_reply));
    }

    #[test]
    fn server_answered_stops_on_proxy_407_challenge() {
        let proxy_auth = "\
22:07:08.166849 http.c:804 => Send header: CONNECT example.invalid:443 HTTP/1.1
22:07:08.167272 http.c:804 <= Recv header: HTTP/1.1 407 Proxy Authentication Required
";
        assert!(server_answered(proxy_auth));
    }

    #[test]
    fn timed_out_ignores_url_and_unrelated_errors() {
        assert_eq!(
            timed_out(
                b"fatal: unable to access 'https://example.com/timed out/': The requested URL returned error: 404\n"
            ),
            None
        );
        assert_eq!(timed_out(b"error: credential helper timed out\n"), None);
        assert_eq!(
            timed_out(b"remote: server timed out talking to backend\n"),
            None
        );
        assert_eq!(
            timed_out(
                b"fatal: unable to access 'https://example.com/repo.git/': Operation too slow. Less than 1 bytes/sec transferred the last 60 seconds\n"
            ),
            Some(
                "Operation too slow. Less than 1 bytes/sec transferred the last 60 seconds"
                    .to_string()
            )
        );
        assert_eq!(
            timed_out(b"Timeout, server git.example.com not responding.\n"),
            Some("Timeout, server git.example.com not responding.".to_string())
        );
        assert_eq!(
            timed_out(b"ssh: connect to host git.example.com port 22: Connection timed out\n"),
            Some("ssh: connect to host git.example.com port 22: Connection timed out".to_string())
        );
    }

    #[test]
    fn can_append_openssh_options_rejects_end_of_options_and_shell_ops() {
        assert!(can_append_openssh_options("ssh"));
        assert!(can_append_openssh_options("/usr/bin/ssh -i ~/.ssh/id_work"));
        assert!(!can_append_openssh_options("plink"));
        assert!(!can_append_openssh_options("ssh -i ~/.ssh/id_work --"));
        assert!(!can_append_openssh_options("ssh -i ~/.ssh/id_work # note"));
        assert!(!can_append_openssh_options("ssh -v && true"));
    }
}
