use mars_schema::HarnessId;
use std::collections::HashSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::command::{probe_timeout, run_command, strip_ansi};
use crate::harness::host::{PathExecutableResolver, resolve_binary_path};

pub const PI_REQUIRED_HELP_TOKEN_GROUPS: &[&[&str]] = &[
    &["--mode"],
    &["rpc"],
    &["--model"],
    &["--append-system-prompt"],
    &["--session"],
    &["--fork"],
    &["--session-dir", "PI_CODING_AGENT_SESSION_DIR"],
    &["--no-extensions"],
    &["--no-skills"],
    &["--no-context-files"],
    &["--no-prompt-templates"],
    &["-e", "--extension"],
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PiProbeResult {
    pub binary_path: String,
    pub version: Option<String>,
    /// Kept for older builds reading schema v3 `pi.json`; `listing()` derives incompatibility
    /// from `help_surface_tokens_missing` so startup/timeout failures are not misclassified.
    pub compatible: bool,
    /// `--list-models` completed, independently of help-surface compatibility.
    #[serde(default)]
    pub model_probe_success: bool,
    pub help_surface_tokens_present: Vec<String>,
    pub help_surface_tokens_missing: Vec<String>,
    #[serde(default)]
    pub model_slugs: HashSet<String>,
    pub error: Option<String>,
    /// The probe could not start the binary; not persisted, so never serialized.
    #[serde(skip)]
    pub not_started: bool,
}

pub fn probe() -> PiProbeResult {
    probe_with_timeout(probe_timeout())
}

impl super::cache::CachedProbe for PiProbeResult {
    const HARNESS: HarnessId = HarnessId::Pi;
    const CACHE_FILE: &'static str = "pi.json";
    const LOCK_FILE: &'static str = ".pi.lock";
    const SCHEMA_VERSION: u32 = 3;

    fn probe() -> Self {
        probe()
    }

    fn is_usable(&self) -> bool {
        self.model_probe_success && self.error.is_none()
    }

    fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn not_started(&self) -> bool {
        self.not_started
    }

    fn listing(&self) -> super::Listing {
        super::Listing {
            slugs: self.model_slugs.iter().cloned().collect(),
            succeeded: self.model_probe_success,
            error: self.error.clone(),
            // Only a completed `--help` check that found missing flags proves incompatibility;
            // a timeout or failed `--version`/`--help` run leaves support unknown instead.
            incompatible: !self.help_surface_tokens_missing.is_empty(),
            ..super::Listing::default()
        }
    }
}

pub fn probe_with_timeout(timeout: Duration) -> PiProbeResult {
    let resolver = PathExecutableResolver;
    let Some(binary_path) = resolve_binary_path(HarnessId::Pi.as_str(), &resolver) else {
        return PiProbeResult {
            compatible: false,
            error: Some("pi binary not found".to_string()),
            not_started: true,
            ..PiProbeResult::default()
        };
    };

    let binary_path_text = binary_path.to_string_lossy().to_string();
    let version_output = match run_command(&binary_path, &["--version"], timeout) {
        Ok(stdout) => stdout,
        Err(error) => {
            return PiProbeResult {
                binary_path: binary_path_text,
                compatible: false,
                error: Some(format!("pi --version probe failed: {error}")),
                not_started: error.is_not_started(),
                ..PiProbeResult::default()
            };
        }
    };

    let help_output = match run_command(&binary_path, &["--help"], timeout) {
        Ok(stdout) => stdout,
        Err(error) => {
            return PiProbeResult {
                binary_path: binary_path_text,
                version: first_non_empty_line(&version_output),
                compatible: false,
                error: Some(format!("pi --help probe failed: {error}")),
                not_started: error.is_not_started(),
                ..PiProbeResult::default()
            };
        }
    };

    let (present, missing) = classify_help_tokens(&help_output);
    let compatible = missing.is_empty();

    let list_models_output = match run_command(&binary_path, &["--list-models"], timeout) {
        Ok(stdout) => stdout,
        Err(error) => {
            return PiProbeResult {
                binary_path: binary_path_text,
                version: first_non_empty_line(&version_output),
                compatible,
                model_probe_success: false,
                help_surface_tokens_present: present,
                help_surface_tokens_missing: missing,
                model_slugs: HashSet::new(),
                error: Some(format!("pi --list-models probe failed: {error}")),
                not_started: error.is_not_started(),
            };
        }
    };

    PiProbeResult {
        binary_path: binary_path_text,
        version: first_non_empty_line(&version_output),
        compatible,
        model_probe_success: true,
        help_surface_tokens_present: present,
        help_surface_tokens_missing: missing,
        model_slugs: parse_models_output(&list_models_output),
        error: None,
        not_started: false,
    }
}

fn first_non_empty_line(output: &str) -> Option<String> {
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

fn parse_models_output(output: &str) -> HashSet<String> {
    let mut model_slugs = HashSet::new();
    for raw_line in output.lines() {
        let line = strip_ansi(raw_line.trim());
        if line.is_empty() || is_separator_line(&line) {
            continue;
        }

        if let Some((provider, model_id)) = parse_table_row(&line) {
            model_slugs.insert(format!("{provider}/{model_id}"));
            continue;
        }

        if let Some((provider, model_id)) = parse_slug_row(&line) {
            model_slugs.insert(format!("{provider}/{model_id}"));
        }
    }

    model_slugs
}

fn parse_table_row(line: &str) -> Option<(String, String)> {
    let normalized = line.replace('│', "|");
    let has_table_separators = normalized.contains('|');
    let columns: Vec<String> = if has_table_separators {
        normalized
            .split('|')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        normalized
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };

    if columns.len() < 2 {
        return None;
    }

    let provider = columns[0].trim().to_ascii_lowercase();
    let model_id = columns[1].trim().to_string();
    if is_header_cell(&provider) || is_header_cell(&model_id) {
        return None;
    }
    if provider.is_empty() || model_id.is_empty() {
        return None;
    }
    if model_id.ends_with(':') {
        return None;
    }
    if !provider
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
    {
        return None;
    }

    Some((provider, model_id))
}

fn parse_slug_row(line: &str) -> Option<(String, String)> {
    if is_header_cell(line) {
        return None;
    }
    let (provider, model_id) = line.split_once('/')?;
    let provider = provider.trim().to_ascii_lowercase();
    let model_id = model_id.trim().to_string();
    if provider.is_empty() || model_id.is_empty() {
        return None;
    }
    if !provider
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
    {
        return None;
    }
    Some((provider, model_id))
}

fn is_header_cell(cell: &str) -> bool {
    matches!(
        cell.trim().to_ascii_lowercase().as_str(),
        "provider" | "providers" | "model" | "models" | "id" | "name"
    )
}

fn is_separator_line(line: &str) -> bool {
    line.chars().all(|ch| {
        ch.is_whitespace()
            || matches!(
                ch,
                '-' | '='
                    | '+'
                    | '|'
                    | '│'
                    | '┌'
                    | '┐'
                    | '└'
                    | '┘'
                    | '├'
                    | '┤'
                    | '┬'
                    | '┴'
                    | '┼'
                    | '─'
                    | '━'
            )
    })
}

fn classify_help_tokens(help_output: &str) -> (Vec<String>, Vec<String>) {
    let mut present = Vec::new();
    let mut missing = Vec::new();
    let lowered = help_output.to_ascii_lowercase();

    for group in PI_REQUIRED_HELP_TOKEN_GROUPS {
        let found = group
            .iter()
            .copied()
            .find(|token| lowered.contains(&token.to_ascii_lowercase()));

        if let Some(token) = found {
            present.push(token.to_string());
        } else {
            missing.push(group.join(" | "));
        }
    }

    (present, missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::probes::cache::CachedProbe;

    #[test]
    fn only_missing_help_flags_make_pi_incompatible() {
        let timed_out = PiProbeResult {
            error: Some("pi --version probe failed: timeout".to_string()),
            ..PiProbeResult::default()
        };
        assert!(!timed_out.listing().incompatible);

        let missing_flags = PiProbeResult {
            help_surface_tokens_missing: vec!["--mode rpc".to_string()],
            ..PiProbeResult::default()
        };
        assert!(missing_flags.listing().incompatible);
    }
}
