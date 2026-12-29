//! Lowering a tool policy onto one host: the native names each rule becomes, the gaps Mars
//! cannot name, and which stricter rule wins a shared name.
//!
//! Canonical Mars profiles express tool gating with a `tools:` action map (`rule: allow`,
//! `load`, `defer`, `deny` or `ask`), whole-server or per-tool MCP grants being `mcp(...)` keys in it.
//! [`project`] spells a policy for one [`Host`]: a harness the binary writes files for, or
//! Meridian Flow, which only consumes the result. Native agent lowering, skill lowering, the
//! launch bundle and the WASM export all read that projection; nothing else turns a rule into
//! native permission names or unscoped harness tool names.

use crate::Host;
use crate::harness::McpNaming;
use crate::mcp::McpSegment;
use crate::tool_cover::{covered, match_tool_pattern};
use crate::tool_names::{Capability, render_scoped};
use crate::tool_natives::{self, Native};
use crate::tool_policy::{EffectiveToolPolicy, ToolAction, ToolRule};
use serde::ser::{SerializeStruct, Serializer};
use serde::{Deserialize, Serialize};

/// Whether Mars can name a rule's tools on a harness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeStatus {
    /// Mars knows the native name(s). A stricter rule on the same native name can leave this
    /// rule no surviving name.
    Known,
    /// The harness has no such tool, so there is nothing to allow or deny.
    Absent,
    /// Mars cannot name it on this harness, for the reason given: the harness has no switch
    /// for it, Mars has no row for it, or the name is not one Mars recognizes (a typo). The
    /// launch bundle reports the reason in `note` and nowhere else.
    Unknown(&'static str),
    /// The rule has a pattern and the host's tools take no scope, so it cannot be applied as
    /// written. Only a host that does not scope patterns reports it.
    Unscopable,
}

impl NativeStatus {
    /// The projection's `status`. The launch bundle has its own, narrower vocabulary.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Known => "known",
            Self::Absent => "absent",
            Self::Unknown(_) => "unknown",
            Self::Unscopable => "unscopable",
        }
    }

    /// Why Mars could not name the rule, for `unknown` and `unscopable`.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::Unknown(note) => Some(note),
            Self::Unscopable => Some(UNSCOPABLE_NOTE),
            Self::Known | Self::Absent => None,
        }
    }
}

const UNSCOPABLE_NOTE: &str = "this host's tool takes no pattern, so the rule cannot be scoped";
const MCP_UNREADABLE: &str = "no tool has this MCP name: a server or tool name cannot be empty";
const CLAUDE_SERVER_GRANT: &str = "Claude allows MCP tools only on a server named in full";
const OPENCODE_SERVER_GRANT: &str = "OpenCode joins an MCP server and tool name with `_`, so with a `*` in the server name this could also allow tools the rule does not name";
const OPENCODE_SERVER_RESTRICTION: &str = "OpenCode joins an MCP server and tool name with `_`, so with a `*` in the server name this can also apply to tools the rule does not name";
const AGY_MCP_RESTRICTION: &str = "agy gives every agent every MCP server, so this rule cannot restrict them; the restriction is lost";
const MCP_PARAMETER_UNMATCHED: &str =
    "this app cannot match an MCP call's parameters, so nothing applies this rule";
/// Joined to the note of a `load` or `defer` rule on a host that is given `allow` for it.
const LOADING_AS_ALLOW_NOTE: &str = "written as allow: Mars says when a tool's definition loads only in Meridian Flow, so it loads as this app loads any other";
const NO_NATIVE_NAME: &str = "no native name known for this tool on this harness; left out";

/// The stricter rule that wins a covered rule's calls, as its author wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoveredBy {
    pub action: ToolAction,
    pub key: String,
}

impl CoveredBy {
    fn new(rule: &ToolRule) -> Self {
        Self {
            action: rule.action,
            key: rule.render(),
        }
    }
}

impl std::fmt::Display for CoveredBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.action.as_str(), self.key)
    }
}

/// One permission spelling and the unscoped harness tool names the canonical rule concerns.
///
/// Keeping the relationship intact lets conflict resolution remove availability tools with
/// the permission they belong to. Claude scoped rules are the non-trivial case: one
/// `Edit(path)` permission can concern `Edit`, `Write` and `NotebookEdit`.
///
/// A binding is never removed. `beaten_by` marks one a stricter rule wins, so it is still
/// something the rule makes available but no longer something it tells the permission engine.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NativeBinding {
    native: String,
    native_tools: Vec<String>,
    /// The stricter rule (`deny bash`) that wins this name.
    beaten_by: Option<CoveredBy>,
}

impl NativeBinding {
    fn direct(name: &str, pattern: Option<&str>) -> Self {
        Self {
            native: render_scoped(name, pattern),
            native_tools: vec![name.to_string()],
            beaten_by: None,
        }
    }

    fn scoped(name: &str, pattern: &str, native_tools: &[&str]) -> Self {
        Self {
            native: render_scoped(name, Some(pattern)),
            native_tools: native_tools
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            beaten_by: None,
        }
    }
}

/// A rule as one harness spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedRule {
    /// Every name the rule makes available. The ones not `beaten_by` are what it tells the
    /// permission engine ([`Self::native`]); a covered rule tells it nothing, so a reader that
    /// ignores `covered_by` cannot let through a call the covering rule refuses.
    bindings: Vec<NativeBinding>,
    /// `None` for `*`, which names no tool.
    pub status: Option<NativeStatus>,
    /// A harness-specific consequence of this projection that callers must surface even when
    /// the native name is known.
    note: Option<&'static str>,
    /// The author wrote `load` or `defer`, which this host is given as `allow`.
    loading_as_allow: bool,
    /// The stricter rule (`deny bash`) that covers this one, so that it never applies: another
    /// rule wins every call it would match, or every name it has on this harness.
    pub covered_by: Option<CoveredBy>,
}

impl ProjectedRule {
    fn known(bindings: Vec<NativeBinding>, note: Option<&'static str>) -> Self {
        Self {
            bindings,
            status: Some(NativeStatus::Known),
            note,
            loading_as_allow: false,
            covered_by: None,
        }
    }

    fn with_status(status: NativeStatus) -> Self {
        Self {
            bindings: Vec::new(),
            status: Some(status),
            note: None,
            loading_as_allow: false,
            covered_by: None,
        }
    }

    fn winning(&self) -> impl Iterator<Item = &NativeBinding> {
        self.bindings
            .iter()
            .filter(|binding| binding.beaten_by.is_none())
    }

    /// Permission-rule spellings after conflict resolution.
    pub fn native(&self) -> Vec<String> {
        self.native_names().cloned().collect()
    }

    /// Unscoped harness tool names concerned by the surviving permission rules, each once.
    pub fn native_tools(&self) -> Vec<String> {
        let mut tools = Vec::new();
        for binding in self.winning() {
            for tool in &binding.native_tools {
                if !tools.contains(tool) {
                    tools.push(tool.clone());
                }
            }
        }
        tools
    }

    fn native_names(&self) -> impl Iterator<Item = &String> {
        self.winning().map(|binding| &binding.native)
    }

    /// Every name the rule makes available, whether or not a stricter rule wins it.
    fn available_names(&self) -> impl Iterator<Item = &String> {
        self.bindings.iter().map(|binding| &binding.native)
    }

    fn beat(&mut self, by: CoveredBy) {
        for binding in &mut self.bindings {
            binding.beaten_by.get_or_insert_with(|| by.clone());
        }
        self.covered_by = Some(by);
    }

    /// The stricter rule that wins at least one native name this rule makes available.
    pub fn overridden_by(&self) -> Option<&CoveredBy> {
        self.bindings
            .iter()
            .find_map(|binding| binding.beaten_by.as_ref())
    }

    /// Why Mars could not name this rule on the harness, when it could not.
    pub fn gap(&self) -> Option<&'static str> {
        self.status.and_then(NativeStatus::note)
    }

    /// A known projection's semantic note or an unknown projection's gap reason, then what became
    /// of a `load` or `defer`, joined with `; `.
    pub fn note(&self) -> Option<String> {
        self.note
            .or_else(|| self.gap())
            .into_iter()
            .chain(self.loading_as_allow.then_some(LOADING_AS_ALLOW_NOTE))
            .map(str::to_owned)
            .reduce(|note, next| format!("{note}; {next}"))
    }
}

/// Project `rule` onto `harness`. The one place a capability becomes native permission names
/// and unscoped harness tool names.
fn project_rule(rule: &ToolRule, host: Host) -> ProjectedRule {
    match &rule.capability {
        Capability::Any => ProjectedRule {
            bindings: Vec::new(),
            status: None,
            note: None,
            loading_as_allow: false,
            covered_by: None,
        },
        // Before any app names the tool, so that none applies the rule to every call.
        _ if rule.is_mcp_parameter() && !host.spec().mcp.matches_parameters() => {
            ProjectedRule::with_status(NativeStatus::Unknown(MCP_PARAMETER_UNMATCHED))
        }
        capability if capability.names_mcp() => project_mcp(rule, host.spec().mcp),
        Capability::Mcp(_) | Capability::Unknown(_) => {
            ProjectedRule::with_status(NativeStatus::Unknown(NO_NATIVE_NAME))
        }
        Capability::Builtin("skill") if host == Host::MeridianFlow && rule.pattern.is_some() => {
            project_flow_skill(rule)
        }
        Capability::Builtin(name) => {
            project_builtin_capability(name, rule.pattern.as_deref(), host)
        }
    }
}

/// A rule that names MCP tools, as `mcp(...)` or as a wire token (`mcp__server__tool`). Names are
/// kept as [`crate::mcp`] reads them, never re-cased.
///
/// Claude and OpenCode match a rule against the server and tool joined into one text, so a `*` in
/// the server name can run on into the tool's: `git*_issue` matches `github_create_issue`. A grant
/// that could open a tool its author did not name is a gap; a deny or an ask only refuses more.
fn project_mcp(rule: &ToolRule, mcp: McpNaming) -> ProjectedRule {
    let gap = |why| ProjectedRule::with_status(NativeStatus::Unknown(why));
    let Some(mcp_ref) = rule.capability.mcp_ref() else {
        return gap(MCP_UNREADABLE);
    };
    let grant = rule.action.is_grant();
    let server_named = matches!(mcp_ref.server, McpSegment::Named(_));
    let (server, tool) = (mcp_ref.server.as_str(), mcp_ref.tool.as_str());
    let mut note = None;
    let name = match mcp {
        McpNaming::Claude if grant && !server_named => return gap(CLAUDE_SERVER_GRANT),
        McpNaming::Claude if (server, tool) == ("*", "*") => "mcp__*".to_owned(),
        McpNaming::Claude => format!("mcp__{server}__{tool}"),
        McpNaming::OpenCode => {
            if !server_named && (server, tool) != ("*", "*") {
                if grant {
                    return gap(OPENCODE_SERVER_GRANT);
                }
                note = Some(OPENCODE_SERVER_RESTRICTION);
            }
            format!("{server}_{tool}")
        }
        McpNaming::Flow => mcp_ref.to_canonical(None),
        // A wire token for one tool is the name Codex gives that tool, so a launcher can match it.
        McpNaming::NoName(reason) => match &rule.capability {
            Capability::Unknown(token) if mcp_ref.names_one_tool() => token.clone(),
            _ => return gap(reason),
        },
        McpNaming::Ungated => return project_agy_mcp(rule.action),
    };
    let binding = match rule.pattern.as_deref() {
        None => NativeBinding::direct(&name, None),
        // No tool: a launcher keeps the tools an `ask` names, and this rule makes none available.
        parameter => NativeBinding {
            native: match mcp {
                McpNaming::Flow => mcp_ref.to_canonical(parameter),
                // In a rule, Claude reads `\\` as one backslash and drops the one in `\(`.
                _ => render_scoped(
                    &name,
                    parameter.map(|text| text.replace('\\', r"\\")).as_deref(),
                ),
            },
            native_tools: Vec::new(),
            beaten_by: None,
        },
    };
    ProjectedRule::known(vec![binding], note)
}

fn project_flow_skill(rule: &ToolRule) -> ProjectedRule {
    let pattern = rule.pattern.as_deref().unwrap();
    let note = match rule.action {
        ToolAction::Deny if match_tool_pattern("skill", pattern, pattern) == Some(true) => {
            return ProjectedRule::known(vec![NativeBinding::direct("skill", Some(pattern))], None);
        }
        ToolAction::Deny => Some("Flow can only deny skills by literal name; this rule is ignored"),
        ToolAction::Ask => Some("Flow doesn't ask before loading a skill; this rule is ignored"),
        ToolAction::Allow | ToolAction::Load | ToolAction::Defer => None,
    };
    ProjectedRule::known(Vec::new(), note)
}

/// `agy` gives every agent every MCP server and no `tools` entry names them, so an allow loses
/// nothing and a deny or an ask cannot be applied.
fn project_agy_mcp(action: ToolAction) -> ProjectedRule {
    match action {
        ToolAction::Allow | ToolAction::Load | ToolAction::Defer => {
            ProjectedRule::known(Vec::new(), None)
        }
        ToolAction::Deny | ToolAction::Ask => {
            ProjectedRule::with_status(NativeStatus::Unknown(AGY_MCP_RESTRICTION))
        }
    }
}

/// Project one canonical builtin capability through the same table and status semantics as a
/// profile rule. Launch-bundle platform rules use this without inventing a second native-name
/// projection path.
pub fn project_platform_capability(capability: &'static str, host: Host) -> ProjectedRule {
    project_builtin_capability(capability, None, host)
}

fn project_builtin_capability(
    capability: &str,
    pattern: Option<&str>,
    host: Host,
) -> ProjectedRule {
    let row = tool_natives::lookup(capability, host);
    if pattern.is_some()
        && !host.spec().pattern_scoping.allows(capability)
        && matches!(row, Some(Native::Tools(_) | Native::ScopedTools { .. }))
    {
        return ProjectedRule::with_status(NativeStatus::Unscopable);
    }
    match row {
        Some(Native::Tools(names)) => ProjectedRule::known(
            names
                .iter()
                .map(|name| NativeBinding::direct(name, pattern))
                .collect(),
            None,
        ),
        Some(
            native @ Native::ScopedTools {
                unscoped,
                scoped: scoped_names,
                note,
            },
        ) => {
            let (bindings, note) = match pattern {
                Some(pattern) => (
                    scoped_names
                        .iter()
                        .map(|name| NativeBinding::scoped(name, pattern, native.native_tools()))
                        .collect(),
                    Some(note),
                ),
                None => (
                    unscoped
                        .iter()
                        .map(|name| NativeBinding::direct(name, None))
                        .collect(),
                    None,
                ),
            };
            ProjectedRule::known(bindings, note)
        }
        Some(Native::Absent) => ProjectedRule::with_status(NativeStatus::Absent),
        Some(Native::NoSwitch(note)) => ProjectedRule::with_status(NativeStatus::Unknown(note)),
        None => ProjectedRule::with_status(NativeStatus::Unknown(NO_NATIVE_NAME)),
    }
}

/// Lower `policy` onto `host`. The one place a rule list becomes native names, gaps and
/// coverage; pure over the rules, the host and the published native tables.
///
/// `load` and `defer` become `allow` here, for every host but Meridian Flow, before any rule is
/// compared with another. What reads the projection (native files, the launch bundle) therefore never meets one.
pub fn project(policy: &EffectiveToolPolicy, host: impl Into<Host>) -> PolicyProjection {
    let host = host.into();
    let mut policy = policy.clone();
    let mut as_allow = vec![false; policy.rules.len()];
    if host != Host::MeridianFlow {
        for (rule, as_allow) in policy.rules.iter_mut().zip(&mut as_allow) {
            if rule.action.sets_loading() {
                rule.action = ToolAction::Allow;
                *as_allow = true;
            }
        }
    }
    let restricted = policy
        .rules
        .iter()
        .any(|rule| rule.is_wildcard() && !rule.action.is_grant());
    let mut rules: Vec<(&ToolRule, ProjectedRule)> = policy
        .rules
        .iter()
        .zip(as_allow)
        .map(|(rule, loading_as_allow)| {
            let mut projected = project_rule(rule, host);
            projected.loading_as_allow = loading_as_allow;
            (rule, projected)
        })
        .collect();
    keep_strictest_per_native(&mut rules);
    for (index, by) in covered(&policy) {
        rules[index].1.beat(CoveredBy::new(by));
    }
    if host == Host::MeridianFlow
        && restricted
        && !rules.iter().any(|(rule, projected)| {
            rule.action != ToolAction::Deny && projected.native_names().any(|name| name == "skill")
        })
    {
        for (rule, projected) in &mut rules {
            if rule.capability == Capability::Builtin("skill")
                && rule.pattern.is_some()
                && rule.action != ToolAction::Deny
            {
                projected.note =
                    Some("Flow doesn't grant skills by name through tool rules; none is granted");
            }
        }
    }
    let projected: Vec<ProjectedRule> = rules.into_iter().map(|(_, projected)| projected).collect();
    PolicyProjection {
        host,
        rules: policy.rules.into_iter().zip(projected).collect(),
    }
}

/// Which rules that name tools a query covers. `*` names none, so no kind covers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    /// Built-in tools: everything but MCP refs.
    Builtin,
    Mcp,
    All,
}

impl RuleKind {
    fn covers(self, rule: &ToolRule) -> bool {
        match self {
            Self::Builtin => !rule.is_mcp() && !rule.is_wildcard(),
            Self::Mcp => rule.is_mcp(),
            Self::All => !rule.is_wildcard(),
        }
    }
}

/// The `note` on a rule that lost a native name to a stricter rule on the same name.
const STRICTER_RULE_NOTE: &str = "a stricter rule controls the same native tool and wins (deny, then ask, then defer, then load, then allow); this rule is left out";

/// A policy's rules spelled for one harness, in profile order.
pub struct PolicyProjection {
    host: Host,
    rules: Vec<(ToolRule, ProjectedRule)>,
}

impl PolicyProjection {
    /// Each rule with its lowering. A `load` or `defer` this host is given as `allow` is an `allow` here.
    pub fn rules(&self) -> &[(ToolRule, ProjectedRule)] {
        &self.rules
    }

    /// What a tool no rule names gets: the strictest `*` rule's action, or `None` without one.
    pub fn default_action(&self) -> Option<ToolAction> {
        self.rules
            .iter()
            .filter(|(rule, _)| rule.is_wildcard())
            .map(|(rule, _)| rule.action)
            .max_by_key(|action| action.strictness())
    }

    /// The projected `kind` rules with `action` that `keep` takes: built-in tools first, then MCP refs.
    fn select(
        &self,
        action: ToolAction,
        kind: RuleKind,
        keep: impl Fn(&ToolRule) -> bool,
    ) -> Vec<&ProjectedRule> {
        let mut picked: Vec<_> = self
            .rules
            .iter()
            .filter(|(rule, _)| rule.action == action && kind.covers(rule) && keep(rule))
            .collect();
        picked.sort_by_key(|(rule, _)| rule.is_mcp());
        picked.into_iter().map(|(_, projected)| projected).collect()
    }

    /// Native names of the `kind` rules with `action`, built-in tools first, each name once. Meridian
    /// Flow's hold whole tools only: its MCP parameter rules are in [`Self::flow_calls`].
    pub fn natives(&self, action: ToolAction, kind: RuleKind) -> Vec<String> {
        self.names(action, kind, |rule| !self.is_flow_call(rule))
    }

    /// Meridian Flow's MCP parameter rules with `action`, for `match_mcp_call`. Empty on any other host.
    fn flow_calls(&self, action: ToolAction) -> Vec<String> {
        self.names(action, RuleKind::Mcp, |rule| self.is_flow_call(rule))
    }

    fn is_flow_call(&self, rule: &ToolRule) -> bool {
        self.host == Host::MeridianFlow && rule.is_mcp_parameter()
    }

    fn names(
        &self,
        action: ToolAction,
        kind: RuleKind,
        keep: impl Fn(&ToolRule) -> bool,
    ) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for projected in self.select(action, kind, keep) {
            for native in projected.native_names() {
                if !names.contains(native) {
                    names.push(native.clone());
                }
            }
        }
        names
    }

    /// Names of every allow, load, defer and ask rule, taken before coverage and conflict resolution
    /// cleared any: the tools an allowlist must keep available. A deny that beats one of them is
    /// written beside the list, never by emptying it. An `ask` on an MCP parameter makes no tool
    /// available.
    pub fn available(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let mut rules: Vec<_> = self
            .rules
            .iter()
            .filter(|(rule, _)| {
                rule.action != ToolAction::Deny && !rule.is_wildcard() && !rule.is_mcp_parameter()
            })
            .collect();
        rules.sort_by_key(|(rule, _)| rule.is_mcp());
        for (_, projected) in rules {
            for name in projected.available_names() {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        names
    }

    /// Each `kind` rule with `action` that Mars could not name, as the author wrote it, with why.
    pub fn gaps(&self, action: ToolAction, kind: RuleKind) -> Vec<(String, &'static str)> {
        self.rules
            .iter()
            .filter(|(rule, _)| rule.action == action && kind.covers(rule))
            .filter_map(|(rule, projected)| Some((rule.render(), projected.gap()?)))
            .collect()
    }
}

/// The published shape of a projection (`project` in the WASM package): per rule, then the
/// native names each action ends with. A consumer decides from these what to warn about: a
/// `status` other than `known`, a `covered_by` or a `note` is something the author may not
/// have meant.
impl Serialize for PolicyProjection {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        struct Rule<'r>(&'r ToolRule, &'r ProjectedRule);
        impl Serialize for Rule<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let Rule(rule, projected) = self;
                let mut out = serializer.serialize_struct("ProjectedRule", 6)?;
                out.serialize_field("rule", rule)?;
                out.serialize_field("status", &projected.status.map(NativeStatus::as_str))?;
                out.serialize_field("native", &projected.native())?;
                out.serialize_field("native_tools", &projected.native_tools())?;
                out.serialize_field("note", &projected.note())?;
                out.serialize_field("covered_by", &projected.covered_by)?;
                out.end()
            }
        }
        let rules: Vec<Rule> = self.rules.iter().map(|(r, p)| Rule(r, p)).collect();
        let mut out = serializer.serialize_struct("ToolProjection", 11)?;
        out.serialize_field("host", &self.host)?;
        out.serialize_field("default", &self.default_action().map(ToolAction::as_str))?;
        out.serialize_field("rules", &rules)?;
        out.serialize_field("allow", &self.natives(ToolAction::Allow, RuleKind::All))?;
        out.serialize_field("load", &self.natives(ToolAction::Load, RuleKind::All))?;
        out.serialize_field("defer", &self.natives(ToolAction::Defer, RuleKind::All))?;
        out.serialize_field("deny", &self.natives(ToolAction::Deny, RuleKind::All))?;
        out.serialize_field("ask", &self.natives(ToolAction::Ask, RuleKind::All))?;
        out.serialize_field("deny_calls", &self.flow_calls(ToolAction::Deny))?;
        out.serialize_field("ask_calls", &self.flow_calls(ToolAction::Ask))?;
        out.serialize_field("available", &self.available())?;
        out.end()
    }
}

/// Of the rules that name one native permission, the strictest action keeps it (deny, then ask,
/// then defer, then load, then allow), as Claude's own lists do. `edit: deny` beside `write: allow`
/// leaves the allow no `Write` on Claude and no `write` on Pi; capabilities a harness cannot tell apart
/// (`write` and `edit` on Codex) resolve the same way. A rule that loses a name gets a note.
fn keep_strictest_per_native(rules: &mut [(&ToolRule, ProjectedRule)]) {
    let named: Vec<(&ToolRule, Vec<String>)> = rules
        .iter()
        .map(|(rule, projected)| (*rule, projected.native()))
        .collect();
    for (rule, projected) in rules.iter_mut() {
        let mut beaten = 0;
        for binding in &mut projected.bindings {
            let by = named.iter().find(|(stricter, names)| {
                stricter.action.strictness() > rule.action.strictness()
                    && names.contains(&binding.native)
            });
            if let Some((stricter, _)) = by {
                binding.beaten_by = Some(CoveredBy::new(stricter));
                beaten += 1;
            }
        }
        if beaten > 0 {
            projected.note = Some(STRICTER_RULE_NOTE);
        }
        if beaten > 0 && beaten == projected.bindings.len() {
            projected.covered_by = projected.bindings[0].beaten_by.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HarnessId;
    use crate::frontmatter::Frontmatter;
    use crate::tool_names::parse_mars_tool_name;
    use crate::tool_policy::append_mcp_server_entries_to_tools;
    use serde_yaml::Value;

    fn agent_policy(yaml: &str) -> EffectiveToolPolicy {
        let reading = crate::agent::read(yaml);
        assert!(
            reading.diagnostics.is_empty(),
            "agent diags: {:?}",
            reading.diagnostics
        );
        reading.fields.unwrap().tools
    }

    /// Native names and status of a raw tool entry on a harness, via parse then table.
    fn natives(raw: &str, harness: &str) -> (Vec<String>, &'static str) {
        let kind = Host::parse(harness).expect("test host exists");
        let parsed = parse_mars_tool_name(raw).unwrap();
        let projected = project_rule(&ToolRule::from_parsed(parsed, ToolAction::Deny), kind);
        (
            projected.native(),
            projected.status.map_or("none", NativeStatus::as_str),
        )
    }

    fn known(names: &[&str]) -> (Vec<String>, &'static str) {
        (names.iter().map(|n| n.to_string()).collect(), "known")
    }

    #[test]
    fn covered_allows_stay_available() {
        // `deny` covers the allow, so the allow names no permission; the tool it opens stays
        // on Claude's `tools:` list, and the deny is what takes it back.
        let policy = agent_policy(
            "---\nname: a\ndescription: d\ntools:\n  '*': deny\n  write: allow\n  edit: deny\n  'bash(git status *)': allow\n  bash: ask\n---\n",
        );
        let projection = project(&policy, HarnessId::Claude);
        assert_eq!(
            projection.natives(ToolAction::Allow, RuleKind::All),
            Vec::<String>::new()
        );
        assert_eq!(
            projection.available(),
            ["Write", "Bash(git status *)", "Bash"]
        );
    }

    #[test]
    fn defer_is_allow_with_a_note_on_every_harness() {
        let policy = agent_policy(
            "---\nname: a\ndescription: d\ntools:\n  '*': defer\n  bash: defer\n  write: allow\n  edit: defer\n---\n",
        );
        for harness in [
            HarnessId::Claude,
            HarnessId::Codex,
            HarnessId::OpenCode,
            HarnessId::Pi,
            HarnessId::Agy,
        ] {
            let projection = project(&policy, harness);
            assert_eq!(projection.default_action(), Some(ToolAction::Allow));
            for (index, (rule, projected)) in projection.rules().iter().enumerate() {
                assert_eq!(rule.action, ToolAction::Allow, "{harness:?}");
                assert_eq!(projected.covered_by, None, "{harness:?}");
                assert_eq!(
                    projected.note().as_deref(),
                    (index != 2).then_some(LOADING_AS_ALLOW_NOTE),
                    "{harness:?} {}",
                    rule.render()
                );
            }
            assert!(
                !projection
                    .natives(ToolAction::Allow, RuleKind::All)
                    .is_empty()
            );
        }
    }

    #[test]
    fn append_mcp_server_entries_to_tools_preserves_map_form() {
        let mut fm = Frontmatter::parse("---\ntools:\n  Bash: allow\n  Read: deny\n---\n").unwrap();
        assert!(append_mcp_server_entries_to_tools(
            &mut fm,
            &["context7".to_string(), "github".to_string()]
        ));
        let tools = fm.get("tools").unwrap();
        let Value::Mapping(mapping) = tools else {
            panic!("expected map-form tools, got {tools:?}");
        };
        assert_eq!(
            mapping.get(Value::String("Bash".into())),
            Some(&Value::String("allow".into()))
        );
        assert_eq!(
            mapping.get(Value::String("Read".into())),
            Some(&Value::String("deny".into()))
        );
        assert_eq!(
            mapping.get(Value::String("mcp(context7)".into())),
            Some(&Value::String("allow".into()))
        );
        assert_eq!(
            mapping.get(Value::String("mcp(github)".into())),
            Some(&Value::String("allow".into()))
        );
    }

    #[test]
    fn map_form_allows_are_grants_not_an_allowlist() {
        let policy = agent_policy(
            "---\nname: a\ndescription: d\ntools:\n  read: allow\n  edit: deny\n---\n",
        );
        assert_eq!(policy.describe(), vec!["allow:read", "deny:edit"]);
        assert!(!policy.is_allowlist());
    }

    #[test]
    fn explicit_wildcard_deny_makes_a_map_an_allowlist() {
        let policy = agent_policy(
            "---\nname: a\ndescription: d\ntools:\n  '*': deny\n  'bash(rg *)': allow\n---\n",
        );
        assert_eq!(policy.describe(), vec!["deny:*", "allow:bash(rg *)"]);
        assert!(policy.is_allowlist());
    }

    #[test]
    fn the_strictest_action_keeps_each_native_name_on_every_harness() {
        // (rules, harness, the allow rule's surviving names, the deny rule's)
        type Row = (
            &'static str,
            &'static str,
            HarnessId,
            &'static [&'static str],
            &'static [&'static str],
        );
        let rows: &[Row] = &[
            (
                "edit",
                "write",
                HarnessId::Claude,
                &[],
                &["Edit", "Write", "NotebookEdit"],
            ),
            (
                "edit",
                "notebook",
                HarnessId::Claude,
                &[],
                &["Edit", "Write", "NotebookEdit"],
            ),
            ("edit", "write", HarnessId::Pi, &[], &["edit", "write"]),
            ("edit", "write", HarnessId::Codex, &[], &["apply_patch"]),
            ("edit", "write", HarnessId::OpenCode, &[], &["edit"]),
            (
                "web",
                "web_fetch",
                HarnessId::Claude,
                &[],
                &["WebSearch", "WebFetch"],
            ),
            (
                "web",
                "web_search",
                HarnessId::Claude,
                &[],
                &["WebSearch", "WebFetch"],
            ),
        ];
        for (deny, allow, harness, allowed, denied) in rows {
            let policy = agent_policy(&format!(
                "---\nname: a\ndescription: d\ntools:\n  {deny}: deny\n  {allow}: allow\n---\n"
            ));
            let projection = project(&policy, *harness);
            assert_eq!(
                projection.rules()[1].1.native(),
                *allowed,
                "{deny}/{allow} {harness:?}"
            );
            assert!(projection.rules()[1].1.note().is_some());
            assert_eq!(
                projection.rules()[0].1.native(),
                *denied,
                "{deny}/{allow} {harness:?}"
            );
        }
    }

    #[test]
    fn a_scoped_rule_does_not_narrow_an_unscoped_one() {
        let policy = agent_policy(
            "---\nname: a\ndescription: d\ntools:\n  bash: allow\n  'bash(git push *)': deny\n---\n",
        );
        let projection = project(&policy, HarnessId::Claude);
        assert_eq!(projection.rules()[0].1.native(), ["Bash"]);
        assert_eq!(projection.rules()[1].1.native(), ["Bash(git push *)"]);
    }

    #[test]
    fn mcp_server_entries_appended_to_absent_tools_do_not_create_an_allowlist() {
        // A Claude agent with `mcpServers` and no `tools:` inherits every tool. The
        // synthesized `mcp(server)` grant must not turn that into "MCP only".
        let mut fm = Frontmatter::parse("---\nname: a\n---\n").unwrap();
        assert!(append_mcp_server_entries_to_tools(
            &mut fm,
            &["context7".to_string()]
        ));
        let policy = crate::agent::read(&fm.render()).fields.unwrap().tools;
        assert_eq!(policy.describe(), vec!["allow:mcp(context7/*)"]);
        assert!(!policy.is_allowlist());
    }

    #[test]
    fn aliases_and_native_spellings_reach_the_same_native_tools() {
        assert_eq!(natives("Bash", "codex"), known(&["exec_command"]));
        assert_eq!(natives("shell", "claude"), known(&["Bash"]));
        assert_eq!(natives("exec_command", "claude"), known(&["Bash"]));
        assert_eq!(natives("WebSearch", "opencode"), known(&["websearch"]));
        assert_eq!(
            natives("web", "opencode"),
            known(&["websearch", "webfetch"])
        );
        assert_eq!(
            natives("AskUserQuestion", "claude"),
            known(&["AskUserQuestion"])
        );
        assert_eq!(natives("askuser", "opencode"), known(&["question"]));
        assert_eq!(
            natives("edit", "claude"),
            known(&["Edit", "Write", "NotebookEdit"])
        );
        assert_eq!(natives("todowrite", "claude").0.len(), 7);
    }

    #[test]
    fn claude_scoped_file_rules_separate_permissions_from_callable_tools() {
        assert_eq!(
            natives("bash(git push *)", "codex"),
            known(&["exec_command(git push *)"])
        );
        for (rule, native, native_tools) in [
            ("read(src/**)", "Read(src/**)", &["Read"][..]),
            ("write(src/**)", "Edit(src/**)", &["Write"][..]),
            (
                "edit(src/**)",
                "Edit(src/**)",
                &["Edit", "Write", "NotebookEdit"][..],
            ),
            ("notebook(src/**)", "Edit(src/**)", &["NotebookEdit"][..]),
            ("glob(src/**)", "Read(src/**)", &["Glob"][..]),
            ("grep(src/**)", "Read(src/**)", &["Grep"][..]),
            (
                "web_fetch(domain:example.com)",
                "WebFetch(domain:example.com)",
                &["WebFetch"][..],
            ),
        ] {
            assert_eq!(natives(rule, "claude"), known(&[native]), "{rule}");
            let parsed = parse_mars_tool_name(rule).unwrap();
            let projected = project_rule(
                &ToolRule::from_parsed(parsed, ToolAction::Deny),
                Host::Harness(HarnessId::Claude),
            );
            assert_eq!(projected.native_tools(), native_tools, "{rule}");
        }

        let write = project_rule(
            &ToolRule::from_parsed(
                parse_mars_tool_name("write(src/**)").unwrap(),
                ToolAction::Allow,
            ),
            Host::Harness(HarnessId::Claude),
        );
        assert!(
            write
                .note()
                .is_some_and(|note| note.contains("deny also refuses other built-in file edits")),
            "{:?}",
            write.note()
        );
    }

    #[test]
    fn claude_strictest_action_wins_when_scoped_capabilities_share_a_permission() {
        let policy = agent_policy(
            "---\nname: a\ndescription: d\ntools:\n  'write(src/**)': allow\n  'edit(src/**)': ask\n  'notebook(src/**)': deny\n---\n",
        );
        let projection = project(&policy, HarnessId::Claude);
        assert!(projection.rules()[0].1.native().is_empty(), "allow loses");
        assert!(
            projection.rules()[0].1.native_tools().is_empty(),
            "shadowed rules name no availability tools"
        );
        assert!(projection.rules()[1].1.native().is_empty(), "ask loses");
        assert!(projection.rules()[1].1.native_tools().is_empty());
        assert_eq!(projection.rules()[2].1.native(), ["Edit(src/**)"]);
        assert_eq!(projection.rules()[2].1.native_tools(), ["NotebookEdit"]);
        assert_eq!(
            projection.natives(ToolAction::Deny, RuleKind::Builtin),
            ["Edit(src/**)"]
        );
        assert!(projection.rules()[0].1.note().is_some_and(|note| {
            note.contains("deny, then ask, then defer, then load, then allow")
        }));
    }

    #[test]
    fn a_tool_the_harness_lacks_is_absent_not_guessed() {
        assert_eq!(natives("notebook", "codex"), (vec![], "absent"));
        assert_eq!(natives("ask_user", "pi"), (vec![], "absent"));
    }

    #[test]
    fn a_thing_the_harness_can_do_without_a_tool_to_switch_is_unknown_not_absent() {
        // Codex fetches pages through `web_search` and reads, globs and greps through its shell;
        // Codex and Pi load skills by reading files.
        for (capability, harness) in [
            ("web_fetch", "codex"),
            ("skill", "codex"),
            ("skill", "pi"),
            ("read", "codex"),
            ("glob", "codex"),
            ("grep", "codex"),
        ] {
            assert_eq!(
                natives(capability, harness),
                (vec![], "unknown"),
                "{harness} {capability}"
            );
        }
    }

    #[test]
    fn a_name_without_a_table_row_is_unknown_with_no_native_name() {
        // Not a capability at all, including one that merely looks like the `mcp` capability.
        for harness in ["claude", "codex", "opencode", "pi"] {
            assert_eq!(
                natives("my_custom_tool", harness),
                (vec![], "unknown"),
                "{harness}"
            );
        }
        for raw in ["café_tool", "🚀tool"] {
            assert_eq!(natives(raw, "claude"), (vec![], "unknown"));
        }
    }

    #[test]
    fn mcp_wire_tokens_for_one_tool_are_verbatim_where_tools_have_wire_names() {
        for raw in ["mcp__github__CreateIssue", "mcp__github__create_issue"] {
            for harness in ["claude", "codex", "pi"] {
                assert_eq!(natives(raw, harness), known(&[raw]), "{raw} on {harness}");
                let kind = Host::parse(harness).expect("test host exists");
                let projected = project_rule(
                    &ToolRule::from_parsed(parse_mars_tool_name(raw).unwrap(), ToolAction::Deny),
                    kind,
                );
                assert_eq!(projected.native_tools(), [raw], "{raw} on {harness}");
            }
        }
    }

    #[test]
    fn the_any_capability_names_no_tool_and_has_no_status() {
        assert_eq!(natives("*", "claude"), (vec![], "none"));
    }
}
