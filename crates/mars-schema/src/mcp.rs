//! Canonical MCP tool references in `tools:` / `disallowed-tools:` lists.
//!
//! Mars expresses per-tool MCP gating with a scoped head `mcp(...)` where the inner
//! payload names a server and optional tool, `/`-separated. Names are case-sensitive.
//!
//! Every name has one form, [`underscored`], given to it here where it is read: `claude.ai Gmail`
//! and `claude_ai_Gmail` are one server. It is the form Claude Code and OpenCode match, so nothing
//! that writes or compares a name converts it again.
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
//! A name holds no parentheses: `mcp(server/tool(repo:x))` is refused, because read as a name it
//! would match no tool, or with a `*` every call of the tool.

/// Human-readable grammar for valid `mcp(...)` tool-list entries (used in validation errors).
pub(crate) const MCP_TOOL_NAME_GRAMMAR: &str = "valid mcp(server), mcp(server/tool), mcp(server/*), mcp(*/tool), or mcp(*/*) reference (* matches any characters and can be part of a name, as in mcp(server/delete_*); names are non-empty and hold no parentheses)";

/// The name Claude Code gives an MCP server or tool, `*` kept: `_` for each UTF-16 unit that is not
/// an ASCII letter, a digit, `_` or `-`, and in a name that starts with `claude.ai ` (a server's or a
/// tool's) one `_` for each run of them and none at either end. Checked on Claude Code 2.1.358 by the
/// tool names it sends. OpenCode 2.1.3 (`packages/core/src/tool/mcp.ts`) has only the first half, so a
/// server it calls `claude.ai A  B` is `claude_ai_A__B` there; those are Claude's own connectors.
fn underscored(name: &str) -> String {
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpRefParseError {
    Empty,
    EmptyServerSegment,
    EmptyToolSegment,
    TooManySegments,
    WhitespaceOnly,
    Parentheses,
}

impl std::fmt::Display for McpRefParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl McpRefParseError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Empty => "MCP reference payload is empty",
            Self::EmptyServerSegment => "MCP reference has an empty server segment",
            Self::EmptyToolSegment => "MCP reference has an empty tool segment",
            Self::TooManySegments => "MCP reference must have at most one '/' separator",
            Self::WhitespaceOnly => "MCP reference payload is whitespace only",
            Self::Parentheses => "an MCP server or tool name cannot contain parentheses",
        }
    }
}

impl std::fmt::Display for McpRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_canonical())
    }
}

impl McpRef {
    /// Canonical `mcp(server/tool)` spelling. Shorthand `mcp(server)` normalizes to `mcp(server/*)`.
    pub fn to_canonical(&self) -> String {
        format!("mcp({})", self.to_pattern())
    }

    /// Whether it names one tool of one server, with no `*`.
    pub(crate) fn names_one_tool(&self) -> bool {
        matches!(
            (&self.server, &self.tool),
            (McpSegment::Named(_), McpSegment::Named(_))
        )
    }

    /// The `server/tool` payload inside `mcp(...)`, as carried by an MCP tool rule.
    pub(crate) fn to_pattern(&self) -> String {
        format!("{}/{}", self.server.as_str(), self.tool.as_str())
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
            let server = parse_segment(remainder).ok()?;
            Some(McpRef {
                server,
                tool: McpSegment::Any,
            })
        }
        Some((server_part, tool_part)) => {
            let server = parse_segment(server_part).ok()?;
            let tool = parse_segment(tool_part).ok()?;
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
    let server = parse_segment(server_part).ok()?;
    let tool = parse_segment(tool_part).ok()?;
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

fn parse_segment(segment: &str) -> Result<McpSegment, McpRefParseError> {
    let trimmed = segment.trim();
    if trimmed.is_empty() {
        return Err(McpRefParseError::Empty);
    }
    if trimmed.contains(['(', ')']) {
        return Err(McpRefParseError::Parentheses);
    }
    let name = underscored(trimmed);
    Ok(if name.chars().all(|c| c == '*') {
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

/// Parse a full `mcp(...)` tool-list entry into an [`McpRef`].
pub fn try_parse_mcp_tool_name(raw: &str) -> Option<McpRef> {
    let trimmed = raw.trim();
    let open = trimmed.find('(')?;
    let head = trimmed[..open].trim();
    if !head.eq_ignore_ascii_case("mcp") {
        return None;
    }
    let payload = &trimmed[open..];
    let inner = extract_scoped_payload(payload)?;
    parse_mcp_ref(inner).ok()
}

fn extract_scoped_payload(payload: &str) -> Option<&str> {
    let trimmed = payload.trim();
    if trimmed.len() < 2 || !trimmed.starts_with('(') || !trimmed.ends_with(')') {
        return None;
    }
    Some(&trimmed[1..trimmed.len() - 1])
}

/// Parse the inner payload of `mcp(...)`, without the surrounding parentheses.
pub fn parse_mcp_ref(payload: &str) -> Result<McpRef, McpRefParseError> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return Err(McpRefParseError::WhitespaceOnly);
    }

    match trimmed.split_once('/') {
        None => {
            let server = parse_segment(trimmed)?;
            Ok(McpRef {
                server,
                tool: McpSegment::Any,
            })
        }
        Some((server_part, tool_part)) => {
            if trimmed.matches('/').count() > 1 {
                return Err(McpRefParseError::TooManySegments);
            }
            let server = parse_segment(server_part).map_err(|err| match err {
                McpRefParseError::Empty => McpRefParseError::EmptyServerSegment,
                other => other,
            })?;
            let tool = parse_segment(tool_part).map_err(|err| match err {
                McpRefParseError::Empty => McpRefParseError::EmptyToolSegment,
                other => other,
            })?;
            Ok(McpRef { server, tool })
        }
    }
}
