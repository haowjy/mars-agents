use mars_schema::HarnessId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::harness::host::{
    AuthState, ExecutableResolver, PathExecutableResolver, auth_probe_timeout,
    run_native_auth_probe,
};

/// Environment variables that can change which account or config directory `claude auth status`
/// inspects. Only their SHA-256 digest is written to disk.
const CONTEXT_ENV_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CONFIG_DIR",
    "HOME",
    "USERPROFILE",
    "XDG_CONFIG_HOME",
];

/// Result of checking `claude auth status`.
///
/// Only a positive `authenticated: true` result is ever persisted; `error` and `not_started` are
/// skipped so no failure detail or diagnostic text is written to disk.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClaudeAuthProbeResult {
    pub authenticated: bool,
    #[serde(skip)]
    pub error: Option<String>,
    #[serde(skip)]
    pub not_started: bool,
}

impl ClaudeAuthProbeResult {
    pub(crate) fn from_auth_state(state: AuthState, not_started: bool) -> Self {
        match state {
            AuthState::Authenticated => Self {
                authenticated: true,
                error: None,
                not_started: false,
            },
            AuthState::Unknown { reason } => Self {
                authenticated: false,
                error: Some(reason),
                not_started,
            },
            _ => Self {
                authenticated: false,
                error: None,
                not_started,
            },
        }
    }
}

pub fn probe() -> ClaudeAuthProbeResult {
    let resolver = PathExecutableResolver;
    let executable = resolver.resolve(HarnessId::Claude.as_str());
    let (state, not_started) = run_native_auth_probe(
        HarnessId::Claude,
        &executable,
        &resolver,
        auth_probe_timeout(),
    );
    ClaudeAuthProbeResult::from_auth_state(state, not_started)
}

impl super::cache::CachedProbe for ClaudeAuthProbeResult {
    const HARNESS: HarnessId = HarnessId::Claude;
    const CACHE_FILE: &'static str = "claude-auth.json";
    const LOCK_FILE: &'static str = ".claude-auth.lock";
    const SCHEMA_VERSION: u32 = 1;
    const CACHE_FAILURES: bool = false;

    fn probe() -> Self {
        probe()
    }

    fn is_usable(&self) -> bool {
        self.authenticated
    }

    fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn not_started(&self) -> bool {
        self.not_started
    }

    fn context_hash() -> Option<String> {
        let mut hasher = Sha256::new();
        for name in CONTEXT_ENV_VARS {
            hasher.update((name.len() as u64).to_le_bytes());
            hasher.update(name.as_bytes());
            match std::env::var_os(name) {
                Some(value) => {
                    let bytes = value.as_encoded_bytes();
                    hasher.update([1u8]);
                    hasher.update((bytes.len() as u64).to_le_bytes());
                    hasher.update(bytes);
                }
                None => {
                    hasher.update([0u8]);
                }
            }
        }
        let digest = hasher.finalize();
        Some(digest.iter().map(|b| format!("{b:02x}")).collect())
    }

    fn listing(&self) -> super::Listing {
        super::Listing::default()
    }
}
