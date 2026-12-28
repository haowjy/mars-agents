//! Tool rules a caller supplies in place of the agent's own (`--agent-tool-rules`).

use mars_schema::tool_policy::{RuleOrigin, ToolAction, ToolRule};
use serde::Deserialize;

use crate::error::MarsError;

#[derive(Deserialize)]
struct Entry {
    capability: String,
    #[serde(default)]
    pattern: Option<String>,
    action: ToolAction,
}

/// Parse a JSON array of `tools.rules` entries. Entries of origin `project` are skipped; one
/// entry that does not parse, or has any other origin, fails the whole input.
pub(crate) fn parse_agent_tool_rules(json: &str) -> Result<Vec<ToolRule>, MarsError> {
    let entries: Vec<serde_json::Value> = serde_json::from_str(json).map_err(|err| {
        invalid(format!(
            "--agent-tool-rules must be a JSON array of rule objects: {err}"
        ))
    })?;
    let mut rules = Vec::new();
    for (index, value) in entries.into_iter().enumerate() {
        let fail = |reason: String| invalid(format!("--agent-tool-rules entry {index}: {reason}"));
        let origin = match value.get("origin").and_then(|origin| origin.as_str()) {
            Some("profile") => RuleOrigin::Profile,
            Some("overlay") => RuleOrigin::Overlay,
            Some("package") => RuleOrigin::Package,
            Some("project") => continue,
            Some(other) => {
                return Err(fail(format!(
                    "`origin` must be `profile`, `overlay`, `package` or `project`, not `{other}`"
                )));
            }
            None => return Err(fail("`origin` must be a string".to_string())),
        };
        let entry = Entry::deserialize(value).map_err(|err| fail(err.to_string()))?;
        let rule = ToolRule::from_wire(&entry.capability, entry.pattern.as_deref(), entry.action)
            .map_err(|err| {
            let pattern = entry
                .pattern
                .as_deref()
                .map_or(String::new(), |p| format!("({p})"));
            fail(format!(
                "`{}{pattern}` is not a rule Mars accepts; allowed: {}",
                entry.capability,
                err.allowed()
            ))
        })?;
        rules.push(rule.with_origin(origin));
    }
    Ok(rules)
}

fn invalid(message: String) -> MarsError {
    MarsError::InvalidRequest { message }
}
