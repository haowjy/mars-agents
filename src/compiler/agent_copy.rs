//! Selective native agent emission when `settings.meridian.agent_copy` is configured.

use crate::config::Settings;
use crate::diagnostic::DiagnosticCollector;
use mars_schema::HarnessId;
use mars_schema::agent::AgentMode;

/// Validated harness allowlist for selective native emission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCopySpec {
    pub harnesses: Vec<HarnessId>,
    /// `[settings.meridian.fanout].agents`: launched by `meridian spawn` only, so never copied.
    pub fanout: Vec<String>,
}

impl AgentCopySpec {
    /// Whether the harness's own agent tool is a route for this agent: a primary is launched
    /// as a session and a fan-out agent through `meridian spawn`, so neither gets a copy.
    pub fn copies(&self, name: &str, mode: Option<&AgentMode>) -> bool {
        is_native_route(name, mode, &self.fanout)
    }
}

/// Whether the harness's own agent tool is a route for the agent, wherever a file for it is
/// written (`agent_emission = "always"` writes one for every agent). `mars agents` reads this
/// too.
pub fn is_native_route(name: &str, mode: Option<&AgentMode>, fanout: &[String]) -> bool {
    mode != Some(&AgentMode::Primary) && !fanout.iter().any(|f| f.eq_ignore_ascii_case(name))
}

/// Validate `agent_copy.harnesses` and build a spec for the compiler.
pub fn build_agent_copy_spec(
    settings: &Settings,
    managed_targets: &[String],
    diag: &mut DiagnosticCollector,
) -> Option<AgentCopySpec> {
    let config = settings.meridian_agent_copy()?;
    if config.include_fanout.is_some() {
        diag.warn_advisory(
            "agent-copy-include-fanout-deprecated",
            "settings.meridian.agent_copy.include_fanout is deprecated and read as nothing: an \
             agent in [settings.meridian.fanout] is launched by `meridian spawn` only, so it gets \
             no native copy. Delete the key; it goes in the next minor release.",
        );
    }
    if config.harnesses.is_empty() {
        return None;
    }

    let mut harnesses = Vec::new();
    for name in &config.harnesses {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(kind) = mars_schema::harness::parse(trimmed) else {
            diag.warn_advisory(
                "agent-copy-invalid-harness",
                format!(
                    "settings.meridian.agent_copy.harnesses: unknown harness '{trimmed}'; \
                     valid harnesses: {}",
                    mars_schema::harness::names()
                ),
            );
            continue;
        };
        let target = kind.target_dir();
        if !managed_targets.contains(&target) {
            diag.warn_advisory(
                "agent-copy-harness-not-in-targets",
                format!(
                    "settings.meridian.agent_copy.harnesses: harness '{trimmed}' maps to target \
                     `{target}` which is not in settings.targets; add `{target}` to \
                     settings.targets to emit native agents there"
                ),
            );
            continue;
        }
        if !harnesses.contains(&kind) {
            harnesses.push(kind);
        }
    }

    if harnesses.is_empty() {
        return None;
    }

    Some(AgentCopySpec {
        harnesses,
        fanout: settings.meridian_fanout_agents().to_vec(),
    })
}
