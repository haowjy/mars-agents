//! Canonical MCP tool references in `tools:` / `disallowed-tools:` lists.
//!
//! Mars expresses per-tool MCP gating with a scoped head `mcp(...)` where the inner
//! payload names a server and optional tool, `/`-separated. Names are case-sensitive.
//!
//! Every name has one form, [`underscored`], given to it here where it is read: `claude.ai Gmail`
//! and `claude_ai_Gmail` are one server. It is the form Claude Code and OpenCode match, so nothing
//! that writes or compares a name converts it again. A harness that matches a server's real name
//! needs the server itself installed under this form.
//!
//! Foreign harness tokens (Claude `mcp__…`, Cursor `Mcp(server:tool)`) are parsed by
//! [`parse_foreign_mcp_token`] during inbound lift and converted to canonical `mcp(...)`.
//!
//! `*` is the only wildcard. It matches any run of characters, none included, anywhere in the
//! server or the tool name:
//! - `mcp(server)` — whole server (equivalent to `mcp(server/*)`)
//! - `mcp(server/tool)` — one specific tool
//! - `mcp(server/*)` — all tools on one server
//! - `mcp(server/delete_*)` — the tools of one server whose names start with `delete_`
//! - `mcp(*/tool)` — a tool name across any server
//! - `mcp(*/*)` — all MCP tools
//!
//! `mcp(server/tool(parameter:value))` is one tool's calls with that value ([`crate::mcp_parameter`]).
//! The parameter is the rule's pattern; an [`McpRef`] is only ever the names.

use crate::mcp_parameter::McpParameter;
use crate::tool_names::{ToolNameParseError, render_scoped, split_tool_name};

/// Human-readable grammar for valid `mcp(...)` tool-list entries (used in validation errors).
pub(crate) const MCP_TOOL_NAME_GRAMMAR: &str = "valid mcp(server), mcp(server/tool), mcp(server/*), mcp(*/tool), or mcp(*/*) reference (* matches any characters and can be part of a name, as in mcp(server/delete_*); names are non-empty and hold no parentheses), or mcp(server/tool(parameter:value)) for a deny or ask on one parameter of a tool's calls";

/// The name Claude Code gives an MCP server or tool, `*` kept: `_` for each UTF-16 unit that is not
/// an ASCII letter, a digit, `_` or `-`, and in a name that starts with `claude.ai ` (a server's or a
/// tool's) one `_` for each run of them and none at either end. Checked on Claude Code 2.1.358 by the
/// tool names it sends. OpenCode 2.1.3 (`packages/core/src/tool/mcp.ts`) has only the first half, so a
/// server it calls `claude.ai A  B` is `claude_ai_A__B` there; those are Claude's own connectors.
pub fn underscored(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '*') {
            out.push(c);
        } else {
            out.extend(std::iter::repeat_n('_', c.len_utf16()));
        }
    }
    if name.starts_with("claude.ai ") {
        let words: Vec<&str> = out.split('_').filter(|word| !word.is_empty()).collect();
        out = words.join("_");
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpSegment {
    /// `*`: every name.
    Any,
    /// One name.
    Named(String),
    /// A name with `*` in part of it (`delete_*`).
    Pattern(String),
}

impl McpSegment {
    /// The name, in the form [`underscored`] gives.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Any => "*",
            Self::Named(text) | Self::Pattern(text) => text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpRef {
    pub server: McpSegment,
    pub tool: McpSegment,
}

impl std::fmt::Display for McpRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_canonical(None))
    }
}

impl McpRef {
    /// Canonical `mcp(server/tool)` spelling, with the rule's parameter when it has one:
    /// `mcp(server/tool(repo:acme*))`. Shorthand `mcp(server)` normalizes to `mcp(server/*)`.
    pub(crate) fn to_canonical(&self, parameter: Option<&str>) -> String {
        format!("mcp({})", self.to_pattern(parameter))
    }

    /// Whether it names one tool of one server, with no `*`.
    pub(crate) fn names_one_tool(&self) -> bool {
        matches!(
            (&self.server, &self.tool),
            (McpSegment::Named(_), McpSegment::Named(_))
        )
    }

    /// The payload inside `mcp(...)`, as carried by an MCP tool rule.
    pub(crate) fn to_pattern(&self, parameter: Option<&str>) -> String {
        let names = format!("{}/{}", self.server.as_str(), self.tool.as_str());
        render_scoped(&names, parameter)
    }
}

/// Parse a foreign harness MCP permission token into an [`McpRef`].
///
/// Returns `None` for non-MCP tool tokens (including already-canonical `mcp(...)` entries).
///
/// ## Claude wire form (`mcp__` prefix)
///
/// The first `__` after `mcp__` separates server from tool when a tool segment is present;
/// if there is no further `__`, the remainder names a whole server.
///
/// | Token | `McpRef` |
/// |---|---|
/// | `mcp__server__tool` | `Named(server)`, `Named(tool)` |
/// | `mcp__server__*` | `Named(server)`, `Any` |
/// | `mcp__server` | `Named(server)`, `Any` |
/// | `mcp__server__delete_*` | `Named(server)`, `Pattern(delete_*)` |
/// | `mcp__*` | `Any`, `Any` |
///
/// **Limitation:** server names cannot contain `__` reliably — the first `__` after `mcp__`
/// is always treated as the server/tool boundary.
///
/// ## Cursor form (`Mcp(server:tool)`)
///
/// Colon-separated payload inside `Mcp(...)`. Only attempted when `dialect` is Cursor.
pub fn parse_foreign_mcp_token(raw: &str, dialect: ForeignMcpDialect) -> Option<McpRef> {
    match dialect {
        ForeignMcpDialect::Claude => parse_claude_mcp_wire_token(raw.trim()),
        ForeignMcpDialect::Cursor => parse_cursor_mcp_token(raw.trim()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignMcpDialect {
    Claude,
    Cursor,
}

fn parse_claude_mcp_wire_token(raw: &str) -> Option<McpRef> {
    const PREFIX: &str = "mcp__";
    let remainder = match raw.get(..PREFIX.len()) {
        Some(p) if p.eq_ignore_ascii_case(PREFIX) => &raw[PREFIX.len()..],
        _ => return None,
    };
    if remainder.is_empty() {
        return None;
    }

    match remainder.split_once("__") {
        None => {
            let server = parse_segment(remainder)?;
            Some(McpRef {
                server,
                tool: McpSegment::Any,
            })
        }
        Some((server_part, tool_part)) => {
            let server = parse_segment(server_part)?;
            let tool = parse_segment(tool_part)?;
            Some(McpRef { server, tool })
        }
    }
}

fn parse_cursor_mcp_token(raw: &str) -> Option<McpRef> {
    let open = raw.find('(')?;
    let head = raw[..open].trim();
    if !head.eq_ignore_ascii_case("mcp") {
        return None;
    }
    let inner = extract_scoped_payload(&raw[open..])?;
    // Tool names are simple (no `:`); server ids may contain `:` (e.g. `plugin:context7:context7`).
    let (server_part, tool_part) = inner.rsplit_once(':')?;
    let server = parse_segment(server_part)?;
    let tool = parse_segment(tool_part)?;
    Some(McpRef { server, tool })
}

/// Parse a concrete MCP subject key (`server/tool`) for matching a call against a pattern.
/// The server is everything before the first `/` and the tool is the rest, so a tool name may
/// contain `/`. A server chooses its tools' names, so any other character is taken too: a name
/// refused here would escape a deny of the whole server. `None` when either segment is empty or
/// holds a `*`.
pub(crate) fn parse_mcp_subject(subject: &str) -> Option<McpRef> {
    let name = |segment: &str| {
        let name = segment.trim();
        (!name.is_empty() && !name.contains('*')).then(|| McpSegment::Named(underscored(name)))
    };
    let (server, tool) = subject.split_once('/')?;
    Some(McpRef {
        server: name(server)?,
        tool: name(tool)?,
    })
}

/// `None` when the name is empty or holds a parenthesis, which an author writes as `_`: read as part
/// of a name, a malformed parameter would restrict nothing and say so nowhere.
fn parse_segment(segment: &str) -> Option<McpSegment> {
    let trimmed = segment.trim();
    if trimmed.is_empty() || trimmed.contains(['(', ')']) {
        return None;
    }
    let name = underscored(trimmed);
    Some(if name.chars().all(|c| c == '*') {
        McpSegment::Any
    } else if name.contains('*') {
        McpSegment::Pattern(name)
    } else {
        McpSegment::Named(name)
    })
}

/// A wire token (`mcp__claude.ai Gmail__send`) with its names in the form [`underscored`] gives, and
/// everything else as written.
pub(crate) fn underscored_wire_token(token: &str) -> String {
    let mut parts = token.splitn(3, "__");
    let prefix = parts.next().unwrap_or_default();
    parts.fold(prefix.to_owned(), |token, name| {
        format!("{token}__{}", underscored(name))
    })
}

/// The text inside `(...)`, or `None` when `payload` is not one pair of parentheses.
pub(crate) fn extract_scoped_payload(payload: &str) -> Option<&str> {
    let trimmed = payload.trim();
    if trimmed.len() < 2 || !trimmed.starts_with('(') || !trimmed.ends_with(')') {
        return None;
    }
    Some(&trimmed[1..trimmed.len() - 1])
}

/// Parse the inner payload of `mcp(...)`, without the surrounding parentheses: the reference, and the
/// rule's pattern when the payload has a parameter (`server/tool(repo:acme*)`).
pub(crate) fn parse_mcp_ref(payload: &str) -> Result<(McpRef, Option<String>), ToolNameParseError> {
    let trimmed = payload.trim();
    // The value may hold `/`, so the parameter comes off before the names are split.
    let (names, scope) = split_tool_name(trimmed);
    let mcp_ref = parse_names(names)?;
    if scope.is_empty() {
        return Ok((mcp_ref, None));
    }
    let pattern = parse_mcp_parameter(&mcp_ref, scope)?;
    Ok((mcp_ref, Some(pattern)))
}

/// The pattern of a rule for `mcp_ref` scoped by `scope`, parentheses included.
pub(crate) fn parse_mcp_parameter(
    mcp_ref: &McpRef,
    scope: &str,
) -> Result<String, ToolNameParseError> {
    extract_scoped_payload(scope)
        .filter(|_| mcp_ref.names_one_tool())
        .and_then(McpParameter::parse)
        .map(|parameter| parameter.render())
        .ok_or(ToolNameParseError::InvalidMcpParameter)
}

fn parse_names(names: &str) -> Result<McpRef, ToolNameParseError> {
    if names.trim().is_empty() {
        return Err(ToolNameParseError::InvalidMcpRef);
    }
    let (server, tool) = match names.split_once('/') {
        None => (names, "*"),
        Some((_, tool)) if tool.contains('/') => return Err(ToolNameParseError::InvalidMcpRef),
        Some(names) => names,
    };
    let segment = |text| parse_segment(text).ok_or(ToolNameParseError::InvalidMcpRef);
    Ok(McpRef {
        server: segment(server)?,
        tool: segment(tool)?,
    })
}
