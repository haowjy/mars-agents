//! What Mars asks GitHub itself, over HTTPS and with no credentials, instead of through `git`:
//! the refs of a public repository and the archive of a commit.
//!
//! Every request answers `None` when `git` may do better (see [`send`]), and has a time limit.

use std::sync::OnceLock;
use std::time::Duration;

use super::RemoteRef;
use crate::error::MarsError;
use crate::platform::process::git_config;

/// A repository to ask GitHub about directly.
pub(crate) struct Repo<'a> {
    owner: &'a str,
    name: &'a str,
}

/// An HTTP failure from a direct GitHub request; cloneable so `LsRemote` can share it across callers.
#[derive(Clone)]
pub(crate) struct HttpError {
    url: String,
    status: u16,
    message: String,
}

impl From<HttpError> for MarsError {
    fn from(err: HttpError) -> Self {
        MarsError::Http {
            url: err.url,
            status: err.status,
            message: err.message,
        }
    }
}

/// The repository to ask GitHub about directly, or `None` when only `git` may be asked: another
/// host, SSH, credentials/port/query/fragment in the URL, or a `git` that reaches this URL
/// somewhere else or another way.
pub(crate) fn repo(url: &str) -> Option<Repo<'_>> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let path = path.strip_suffix('/').unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    let plain = |s: &str| !s.is_empty() && !s.contains(['/', '?', '#']);
    if !plain(owner) || !plain(name) || git_differs(url) {
        return None;
    }
    Some(Repo { owner, name })
}

/// Whether the user's `git` would send `url` to another place (`url.<base>.insteadOf`) or through
/// a proxy the shared client does not use.
fn git_differs(url: &str) -> bool {
    static CONFIG: OnceLock<Option<Vec<(String, String)>>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| git_config(r"^(url\..*\.insteadof|http\.(.*\.)?proxy)$"));
    let Some(config) = config else {
        return true;
    };
    config
        .iter()
        .any(|(key, value)| key.starts_with("http.") || url.starts_with(value.as_str()))
        || matches!(env_proxy(), EnvProxy::LeaveToGit)
}

enum EnvProxy {
    Direct,
    Proxy(ureq::Proxy),
    LeaveToGit,
}

/// The proxy `git` (libcurl) uses for `https://github.com`: `https_proxy`, `HTTPS_PROXY`,
/// `all_proxy`, `ALL_PROXY` (the first set wins, even when empty), `HTTP_PROXY` ignored, and
/// `no_proxy` / `NO_PROXY` respected. Anything `ureq` cannot match (SOCKS, invalid URI, or a
/// `NO_PROXY` rule that splits `github.com` from `codeload.github.com`) is left to `git`.
fn env_proxy() -> &'static EnvProxy {
    static PROXY: OnceLock<EnvProxy> = OnceLock::new();
    PROXY.get_or_init(|| {
        let Some(raw) = ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"]
            .into_iter()
            .find_map(|name| std::env::var(name).ok())
            .filter(|val| !val.is_empty())
        else {
            return EnvProxy::Direct;
        };
        let no_proxy = ["no_proxy", "NO_PROXY"]
            .into_iter()
            .find_map(|name| std::env::var(name).ok())
            .unwrap_or_default();
        if no_proxy
            .split(',')
            .any(|e| no_proxy_matches(e, "github.com"))
        {
            return EnvProxy::Direct;
        }
        if no_proxy
            .split(',')
            .any(|e| no_proxy_matches(e, "codeload.github.com"))
        {
            return EnvProxy::LeaveToGit;
        }
        match ureq::Proxy::new(&raw) {
            Ok(proxy)
                if matches!(
                    proxy.protocol(),
                    ureq::ProxyProtocol::Http | ureq::ProxyProtocol::Https
                ) =>
            {
                EnvProxy::Proxy(proxy)
            }
            _ => EnvProxy::LeaveToGit,
        }
    })
}

fn no_proxy_matches(entry: &str, host: &str) -> bool {
    let entry = entry.trim();
    if entry == "*" {
        return true;
    }
    let pattern = entry.strip_prefix('.').unwrap_or(entry);
    if pattern.is_empty() {
        return false;
    }
    host.eq_ignore_ascii_case(pattern)
        || (host.len() > pattern.len()
            && host.as_bytes()[host.len() - pattern.len() - 1] == b'.'
            && host[host.len() - pattern.len()..].eq_ignore_ascii_case(pattern))
}

impl Repo<'_> {
    /// `HEAD`, the branches and the tags, in the order `git ls-remote` lists them.
    pub(crate) fn refs(&self) -> Result<Option<Vec<RemoteRef>>, HttpError> {
        // Only protocol 2 can leave out `refs/pull/*`, which is megabytes in a large repository.
        const LS_REFS: &str = "0014command=ls-refs\n0001\
            0009peel\n\
            0014ref-prefix HEAD\n\
            001bref-prefix refs/heads/\n\
            001aref-prefix refs/tags/\n\
            0000";
        let url = format!(
            "https://github.com/{}/{}.git/git-upload-pack",
            self.owner, self.name
        );
        let body = send(&url, |agent| {
            agent
                .post(&url)
                .header("Content-Type", "application/x-git-upload-pack-request")
                .header("Accept", "application/x-git-upload-pack-result")
                .header("Git-Protocol", "version=2")
                .send(LS_REFS)
        })?;
        Ok(body.and_then(|body| parse_refs(&body)))
    }

    /// The `.tar.gz` of `commit`.
    pub(crate) fn archive(&self, commit: &str) -> Result<Option<Vec<u8>>, HttpError> {
        let url = format!(
            "https://github.com/{}/{}/archive/{commit}.tar.gz",
            self.owner, self.name
        );
        send(&url, |agent| agent.get(&url).call())
    }
}

/// Every ref of an `ls-refs` response, or `None` unless it is whole and all of it is understood:
/// part of a list would read as tags the repository does not have.
fn parse_refs(body: &[u8]) -> Option<Vec<RemoteRef>> {
    let mut refs = Vec::new();
    let mut rest = body;
    loop {
        let (length, after) = rest.split_at_checked(4)?;
        let length = usize::from_str_radix(std::str::from_utf8(length).ok()?, 16).ok()?;
        if length == 0 {
            return after.is_empty().then_some(refs);
        }
        let (line, after) = after.split_at_checked(length.checked_sub(4)?)?;
        refs.push(parse_ref(&String::from_utf8_lossy(line))?);
        rest = after;
    }
}

/// `<object> <name>[ <attribute>]...`, where an annotated tag has `peeled:<commit>`.
fn parse_ref(line: &str) -> Option<RemoteRef> {
    let is_object = |id: &str| id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    let mut fields = line.trim_end_matches('\n').split(' ');
    let object = fields.next().filter(|id| is_object(id))?;
    let name = fields.next().filter(|name| !name.is_empty())?;
    let peeled = fields.find_map(|field| field.strip_prefix("peeled:"));
    if !peeled.is_none_or(is_object) {
        return None;
    }
    Some(RemoteRef {
        name: name.to_string(),
        commit: peeled.unwrap_or(object).to_string(),
    })
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let proxy = match env_proxy() {
            EnvProxy::Proxy(proxy) => Some(proxy.clone()),
            EnvProxy::Direct | EnvProxy::LeaveToGit => None,
        };
        ureq::Agent::config_builder()
            .proxy(proxy)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(120)))
            .build()
            .into()
    })
}

/// The body GitHub answers a request with, trying again after a brief failure.
///
/// A brief failure that lasts is the error: `git` would meet it too, and waits with no time limit.
/// Any other failure — including 429 after retries — is `None`, because `git` may get past it: it
/// has the user's credentials (a private repository answers 401 or 404 here, and authenticated
/// requests have a higher rate limit), their certificates and their proxy login.
fn send(
    url: &str,
    request: impl Fn(&ureq::Agent) -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Option<Vec<u8>>, HttpError> {
    const MAX_ATTEMPTS: u64 = 3;

    let mut attempt = 1;
    loop {
        let body = request(agent()).and_then(|mut response| {
            response
                .body_mut()
                .with_config()
                .limit(200 * 1024 * 1024)
                .read_to_vec()
        });
        match body {
            Ok(body) => return Ok(Some(body)),
            Err(err) if !is_transient(&err) => return Ok(None),
            Err(_) if attempt < MAX_ATTEMPTS => {
                std::thread::sleep(Duration::from_millis(150 * attempt));
                attempt += 1;
            }
            Err(ureq::Error::StatusCode(429)) => return Ok(None),
            Err(err) => {
                let (status, message) = match err {
                    ureq::Error::StatusCode(status) => {
                        (status, format!("request failed with HTTP status {status}"))
                    }
                    err => (0, err.to_string()),
                };
                return Err(HttpError {
                    url: url.to_string(),
                    status,
                    message,
                });
            }
        }
    }
}

/// Whether the same request may succeed if sent again.
fn is_transient(err: &ureq::Error) -> bool {
    match err {
        ureq::Error::StatusCode(status) => matches!(status, 429 | 500..=599),
        // A certificate the client does not trust arrives as an `io::Error` of this kind.
        ureq::Error::Io(err) => err.kind() != std::io::ErrorKind::InvalidData,
        ureq::Error::Timeout(_) | ureq::Error::ConnectionFailed => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A failure `is_transient` refuses is left to `git`, which has the user's credentials.
    #[test]
    fn a_private_repository_is_left_to_git_and_a_server_error_is_not() {
        for status in [401, 403, 404] {
            assert!(!is_transient(&ureq::Error::StatusCode(status)), "{status}");
        }
        assert!(is_transient(&ureq::Error::StatusCode(500)));
    }
}
