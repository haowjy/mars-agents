use std::path::Path;
use std::time::Duration;

use mars_schema::HarnessId;
use serde::{Deserialize, Serialize};

use super::command::{CommandError, probe_timeout, resolve_command, run_command, strip_ansi};

/// Result of probing OpenCode's runtime availability.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpenCodeProbeResult {
    /// Full model slug list, e.g. `openai/gpt-5.4`.
    pub model_slugs: Vec<String>,
    /// Whether the model list probe succeeded.
    pub model_probe_success: bool,
    /// Redacted error message if probing failed.
    pub error: Option<String>,
    /// The probe could not start the binary; not persisted, so never serialized.
    #[serde(skip)]
    pub not_started: bool,
}

/// Probe OpenCode with the configured timeout.
pub fn probe() -> OpenCodeProbeResult {
    probe_with_timeout(probe_timeout())
}

impl super::cache::CachedProbe for OpenCodeProbeResult {
    const HARNESS: HarnessId = HarnessId::OpenCode;
    const CACHE_FILE: &'static str = "opencode-probe.json";
    const LOCK_FILE: &'static str = ".opencode-probe.lock";
    const SCHEMA_VERSION: u32 = 1;

    fn probe() -> Self {
        probe()
    }

    fn is_usable(&self) -> bool {
        self.model_probe_success
    }

    fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn not_started(&self) -> bool {
        self.not_started
    }

    fn listing(&self) -> super::Listing {
        super::Listing {
            slugs: self.model_slugs.clone(),
            succeeded: self.model_probe_success,
            error: self.error.clone(),
            ..super::Listing::default()
        }
    }
}

/// Probe OpenCode with a specific timeout.
pub fn probe_with_timeout(timeout: Duration) -> OpenCodeProbeResult {
    let mut result = OpenCodeProbeResult::default();

    match list_models(&resolve_command(HarnessId::OpenCode.as_str()), timeout) {
        Ok(stdout) => {
            result.model_slugs = parse_models_output(&stdout);
            result.model_probe_success = true;
        }
        Err(error) => {
            result.not_started = error.is_not_started();
            result.error = Some(format!("model probe failed: {error}"));
        }
    }

    result
}

/// On OpenCode 2, a plain `opencode models` starts OpenCode's background service, which resumes
/// every session that was cut off mid-turn. A private server resumes nothing. OpenCode 1 has no
/// such service and rejects the flag.
fn list_models(program: &Path, timeout: Duration) -> Result<String, CommandError> {
    let version = run_command(program, &["--version"], timeout)?;
    let is_v1 = version.trim().trim_start_matches('v').starts_with("1.");
    let args: &[&str] = if is_v1 {
        &["models"]
    } else {
        &["models", "--standalone"]
    };
    run_command(program, args, timeout)
}

fn parse_models_output(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(|line| strip_ansi(line.trim()))
        .filter(|line| !line.is_empty() && line.contains('/'))
        .collect()
}
