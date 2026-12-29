//! Which tool rules a native agent file cannot carry, and what each costs.
//!
//! One classifier for every target: [`rule_loss`] names the kind a rule costs, and a target's
//! [`Carries`] says what its file can write. [`losses`] joins them, so no target guesses a kind
//! from a lowered field.

use crate::compiler::agents::agy_permission;
use crate::compiler::lossiness::{Lossiness, LossyField, Lost, ProjectLoss};
use mars_schema::HarnessId;
use mars_schema::mcp::McpSegment;
use mars_schema::tool_names::Capability;
use mars_schema::tool_policy::{EffectiveToolPolicy, RuleOrigin, ToolAction, ToolRule};
use mars_schema::tool_project::project;

/// How much of the deny side a target's file can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DenyCarry {
    Nothing,
    /// Every rule Mars can name (OpenCode `permission`).
    All,
    /// Only a deny of a whole tool (Claude `disallowedTools`). A scoped entry there removes the
    /// whole tool, so a rule with a pattern is lost rather than written.
    Unscoped,
    /// A whole-tool deny only by leaving the tool's names out of an allowlist (agy `tools`).
    /// A native name two capabilities share goes to the deny, so an allow that loses a name
    /// to one is lost too.
    Omission,
}

/// What one target's native agent file can say about tool rules.
#[derive(Debug, Clone, Copy)]
pub(super) struct Carries {
    pub deny: DenyCarry,
    /// The file can say `ask`.
    pub ask: bool,
    /// The file can write an allowlist (`'*': deny` plus allows), one that allows nothing
    /// included: Claude and agy read `tools: []` as no tool, OpenCode a `'*': deny` default.
    pub allowlist: bool,
    /// A deny of file writes is quiet: the file's read-only sandbox already blocks them.
    pub writes_covered: bool,
    /// How an MCP rule that loses nothing is classed; `None` records nothing for it.
    pub mcp_remainder: Option<Lossiness>,
}

/// Why a Claude agent file cannot hold an MCP rule that Claude's permission flags can. Its `tools`
/// and `disallowedTools` take one tool or one whole server, and ignore any other `*` without a
/// word; only `disallowedTools` takes every server (`mcp__*`), and it drops the whole tool for a parameter rule. Checked on Claude Code 2.1.358.
pub(super) fn claude_file_gap(rule: &ToolRule) -> Option<&'static str> {
    let mcp = rule.capability.mcp_ref()?;
    let held = match (&mcp.server, &mcp.tool) {
        _ if rule.is_mcp_parameter() => false,
        (McpSegment::Named(_), McpSegment::Named(_) | McpSegment::Any) => true,
        (McpSegment::Any, McpSegment::Any) => rule.action == ToolAction::Deny,
        _ => false,
    };
    (!held).then_some("a Claude agent file takes one MCP tool or one whole server")
}

/// What losing `rule` costs the agent: the shell, an MCP server, or another tool.
pub(super) fn rule_loss(rule: &ToolRule) -> Lost {
    match &rule.capability {
        capability if capability.names_mcp() => Lost::Mcp,
        Capability::Builtin("bash") => Lost::Shell,
        _ => Lost::Tool,
    }
}

fn is_file_write(rule: &ToolRule) -> bool {
    matches!(
        rule.capability,
        Capability::Builtin("write" | "edit" | "notebook")
    )
}

/// What a target's file leaves out of an agent's tool rules.
pub(super) struct ToolLosses {
    /// The agent's own restrictions, one field per kind lost.
    pub agent: Vec<LossyField>,
    /// Project-wide restrictions (`[settings.tools]`): the project's, not any one agent's, so
    /// the caller records each once per target.
    pub project: Vec<ProjectLoss>,
}

/// Every restriction `tools` places on the agent that `carries` cannot write, and each `load` and
/// `defer`, quietly. A plain grant loses nothing and records nothing.
pub(super) fn losses(
    tools: &EffectiveToolPolicy,
    harness: HarnessId,
    target: &str,
    carries: Carries,
) -> ToolLosses {
    let projection = project(tools, harness);
    let mut lost: Vec<(Lost, String)> = Vec::new();
    let mut covered: Vec<String> = Vec::new();
    let mut loading: Vec<String> = Vec::new();
    let mut project: Vec<ProjectLoss> = Vec::new();

    for (rule, projected) in projection.rules() {
        // Only a target that writes names has a naming gap worth reporting.
        let gap = projected
            .gap()
            .or_else(|| {
                let written = harness == HarnessId::Claude && projected.covered_by.is_none();
                written.then(|| claude_file_gap(rule)).flatten()
            })
            .filter(|_| carries.deny != DenyCarry::Nothing);
        // `meridian agy` applies a scoped deny or ask the file cannot hold through `--settings`.
        let launch_only = harness == HarnessId::Agy
            && matches!(
                agy_permission::for_rule(rule, projected),
                Some(agy_permission::Translation::Carried(_))
            );
        let label = || match gap {
            _ if launch_only => format!(
                "{} {} ({})",
                rule.action.as_str(),
                rule.render(),
                agy_permission::LAUNCH_ONLY
            ),
            Some(note) => format!("{} {} ({note})", rule.action.as_str(), rule.render()),
            None => format!("{} {}", rule.action.as_str(), rule.render()),
        };
        match rule.action {
            ToolAction::Deny if !rule.is_wildcard() => {
                let carried = gap.is_none()
                    && match carries.deny {
                        DenyCarry::All => true,
                        DenyCarry::Unscoped | DenyCarry::Omission => rule.pattern.is_none(),
                        DenyCarry::Nothing => false,
                    };
                if carried {
                    continue;
                }
                if carries.writes_covered && is_file_write(rule) {
                    lose_quietly(
                        rule,
                        label(),
                        target,
                        SANDBOX_COVERS_WRITES,
                        &mut covered,
                        &mut project,
                    );
                } else {
                    lose(rule, label(), target, &mut lost, &mut project);
                }
            }
            ToolAction::Allow if carries.deny == DenyCarry::Omission => {
                if let Some(by) = projected.overridden_by() {
                    let label = format!(
                        "allow {} (a stricter rule, {by}, controls the same native tool and wins)",
                        rule.render()
                    );
                    lose(rule, label, target, &mut lost, &mut project);
                } else if tools.is_allowlist() && gap.is_some() {
                    lose(rule, label(), target, &mut lost, &mut project);
                }
            }
            ToolAction::Ask if carries.ask && gap.is_none() => {}
            ToolAction::Ask => lose(rule, label(), target, &mut lost, &mut project),
            // The allowlist's default denies this tool, which the profile allows.
            ToolAction::Allow if carries.allowlist && tools.is_allowlist() && gap.is_some() => {
                lose(rule, label(), target, &mut lost, &mut project)
            }
            _ => {}
        }
    }

    // The projection already says `allow` for these; the profile's own rules say `load` or `defer`.
    for rule in tools.rules.iter().filter(|rule| rule.action.sets_loading()) {
        let label = format!("{} {}", rule.action.as_str(), rule.render());
        lose_quietly(rule, label, target, APP_LOADS, &mut loading, &mut project);
    }

    if tools.is_allowlist() && !carries.allowlist {
        record_allowlist_loss(tools, &mut lost);
    }
    let mut fields: Vec<LossyField> = [Lost::Shell, Lost::Tool, Lost::Mcp]
        .into_iter()
        .filter_map(|kind| {
            let rules: Vec<&str> = lost
                .iter()
                .filter(|(k, _)| *k == kind)
                .map(|(_, rule)| rule.as_str())
                .collect();
            (!rules.is_empty()).then(|| {
                let noun = match kind {
                    Lost::Shell => "shell",
                    Lost::Mcp => "mcp",
                    _ => "tools",
                };
                LossyField {
                    field: format!("{noun} ({})", rules.join(", ")),
                    target: target.into(),
                    classification: Lossiness::Dropped(kind),
                }
            })
        })
        .collect();

    for (quiet, why) in [(covered, SANDBOX_COVERS_WRITES), (loading, APP_LOADS)] {
        if !quiet.is_empty() {
            fields.push(LossyField {
                field: format!("tools ({})", quiet.join(", ")),
                target: target.into(),
                classification: Lossiness::Quiet { why },
            });
        }
    }
    if let Some(remainder) = carries.mcp_remainder
        && tools.rules.iter().any(ToolRule::is_mcp)
        && !lost.iter().any(|(kind, _)| *kind == Lost::Mcp)
    {
        fields.push(LossyField {
            field: "mcp".into(),
            target: target.into(),
            classification: remainder,
        });
    }
    ToolLosses {
        agent: fields,
        project,
    }
}

/// The project key a [`ProjectLoss`] is named by, as in `[settings.tools]`.
fn project_key(rule: &ToolRule) -> String {
    format!("tools.{}", rule.render())
}

/// A project-wide rule's loss is recorded once for the project; the label of any other rule
/// comes back for the agent's own record.
fn agent_label(
    rule: &ToolRule,
    label: String,
    target: &str,
    classification: Lossiness,
    project: &mut Vec<ProjectLoss>,
) -> Option<String> {
    if rule.origin != RuleOrigin::Project {
        return Some(label);
    }
    project.push(ProjectLoss {
        key: project_key(rule),
        field: LossyField {
            field: label,
            target: target.into(),
            classification,
        },
    });
    None
}

fn lose(
    rule: &ToolRule,
    label: String,
    target: &str,
    lost: &mut Vec<(Lost, String)>,
    project: &mut Vec<ProjectLoss>,
) {
    let loss = rule_loss(rule);
    if let Some(label) = agent_label(rule, label, target, Lossiness::Dropped(loss), project) {
        lost.push((loss, label));
    }
}

fn lose_quietly(
    rule: &ToolRule,
    label: String,
    target: &str,
    why: &'static str,
    quiet: &mut Vec<String>,
    project: &mut Vec<ProjectLoss>,
) {
    quiet.extend(agent_label(
        rule,
        label,
        target,
        Lossiness::Quiet { why },
        project,
    ));
}

const SANDBOX_COVERS_WRITES: &str =
    "the read-only sandbox written to this file already blocks file writes";

const APP_LOADS: &str = "the tool is allowed, and its definition loads as this app loads any other";

/// An allow list the file cannot hold withholds every tool it does not name; the shell too,
/// unless the list grants it plainly.
fn record_allowlist_loss(tools: &EffectiveToolPolicy, lost: &mut Vec<(Lost, String)>) {
    let withholds_shell = !tools.rules.iter().any(|rule| {
        rule.action.is_grant()
            && rule.pattern.is_none()
            && rule.capability == Capability::Builtin("bash")
    });
    let rules: Vec<String> = tools
        .rules
        .iter()
        .filter(|rule| !rule.is_mcp())
        .filter(|rule| rule.is_wildcard() || rule.action.is_grant())
        .map(|rule| format!("{} {}", rule.action.as_str(), rule.render()))
        .collect();
    lost.push((Lost::Tool, rules.join(", ")));
    if withholds_shell {
        lost.push((Lost::Shell, "deny bash (not in the allow list)".into()));
    }
}
