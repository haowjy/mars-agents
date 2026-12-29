//! Which tool-rule key covers which: the one place that decides whether one rule's scope
//! holds inside another's.
//!
//! [`relation`] answers only what it can prove for every harness, and returns
//! [`Relation::Unknown`] for the rest. A wrong `Covers` makes a caller drop a rule that
//! should apply, so a case that is not listed below is `Unknown`, never a guess.
//!
//! What it proves, by capability:
//! - `edit` covers `write` and `notebook`; `web` covers `web_search` and `web_fetch`
//!   ([`capability_covers`]). Other pairs of distinct capabilities never overlap.
//! - An unscoped key covers every key of a capability it covers.
//! - `bash` patterns, compared as text: a literal followed by one trailing `*` covers
//!   every pattern that starts with that literal, and covers the bare command (`git *`
//!   covers `git`, not `gitk`). Two such patterns whose literals are not prefixes of each
//!   other are disjoint. This is what Pi's `globMatches`, Codex's `_glob_matches` and
//!   OpenCode's `Wildcard.match` agree on once `?` (a wildcard on OpenCode, a literal on
//!   the others), `\` (OpenCode reads it as `/`) and any other `*` are excluded.
//! - `skill` names with no wildcard character: two different ones are disjoint.
//! - A rule on one MCP tool covers that tool's parameter rules, and never the reverse; two
//!   different parameter rules on one tool are `Unknown`, because one call can match both.
//! - MCP names, the server and the tool apart: `*` is any run of characters, and
//!   [`segment_relation`] decides every pair.
//!
//! Path capabilities are always `Unknown` for two different scopes: Pi anchors and
//! normalizes path patterns, Claude gives `/`, `//`, `./` and `~` different roots, and
//! Claude's `*` does not cross `/`, so no text comparison proves anything there.

use crate::mcp::{McpRef, McpSegment, parse_mcp_ref, parse_mcp_subject};
use crate::mcp_parameter::McpParameter;
use crate::models::glob_match;
use crate::tool_names::{
    Capability, ParsedToolName, canonicalize_head, is_mcp_wire_token, normalize_bash_pattern,
    parse_mars_tool_name,
};
use crate::tool_policy::{EffectiveToolPolicy, ToolAction, ToolRule};

/// How the scope of key `a` stands to the scope of key `b`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    /// The same scope.
    Equal,
    /// Everything `b` matches, `a` matches too.
    Covers,
    /// Everything `a` matches, `b` matches too.
    CoveredBy,
    /// No call matches both.
    Disjoint,
    /// Not provable here: the scopes may overlap, nest or be apart.
    Unknown,
}

/// A rule's key: its capability and scope, without the action.
#[derive(Debug, Clone, Copy)]
pub struct ToolKey<'a> {
    pub capability: &'a Capability,
    pub pattern: Option<&'a str>,
}

impl<'a> From<&'a ToolRule> for ToolKey<'a> {
    fn from(rule: &'a ToolRule) -> Self {
        Self {
            capability: &rule.capability,
            pattern: rule.pattern.as_deref(),
        }
    }
}

impl<'a> From<&'a ParsedToolName> for ToolKey<'a> {
    fn from(name: &'a ParsedToolName) -> Self {
        Self {
            capability: &name.capability,
            pattern: name.pattern.as_deref(),
        }
    }
}

/// Whether capability `a` includes capability `b` as a part of itself.
pub fn capability_covers(a: &str, b: &str) -> bool {
    matches!(
        (a, b),
        ("edit", "write" | "notebook") | ("web", "web_search" | "web_fetch")
    )
}

pub fn relation(a: ToolKey<'_>, b: ToolKey<'_>) -> Relation {
    if a.capability == b.capability && a.pattern == b.pattern {
        return Relation::Equal;
    }
    match (a.capability, b.capability) {
        // `*` names the tools no other rule names, not a set a key can be measured against.
        (Capability::Any, _) | (_, Capability::Any) => Relation::Unknown,
        (Capability::Mcp(x), Capability::Mcp(y)) => {
            match (mcp_relation(x, y), a.pattern, b.pattern) {
                (names, None, None) | (names @ Relation::Disjoint, _, _) => names,
                (Relation::Equal | Relation::Covers, None, Some(_)) => Relation::Covers,
                (Relation::Equal | Relation::CoveredBy, Some(_), None) => Relation::CoveredBy,
                _ => Relation::Unknown,
            }
        }
        // An `mcp__server__tool` wire token may name the same tool as an `mcp(...)` key.
        (Capability::Mcp(_), Capability::Unknown(name))
        | (Capability::Unknown(name), Capability::Mcp(_)) => {
            if is_mcp_wire_token(name) {
                Relation::Unknown
            } else {
                Relation::Disjoint
            }
        }
        (Capability::Mcp(_), _) | (_, Capability::Mcp(_)) => Relation::Disjoint,
        // Wire tokens may carry `*` (`mcp__github__*`), so two of them can overlap.
        (Capability::Unknown(x), Capability::Unknown(y))
            if x == y || (is_mcp_wire_token(x) && is_mcp_wire_token(y)) =>
        {
            Relation::Unknown
        }
        (Capability::Unknown(_), _) | (_, Capability::Unknown(_)) => Relation::Disjoint,
        (Capability::Builtin(x), Capability::Builtin(y)) => builtin_relation(x, y, a, b),
    }
}

fn builtin_relation(x: &str, y: &str, a: ToolKey<'_>, b: ToolKey<'_>) -> Relation {
    if x == y {
        return match (a.pattern, b.pattern) {
            (None, Some(_)) => Relation::Covers,
            (Some(_), None) => Relation::CoveredBy,
            (Some(p), Some(q)) if x == "bash" => bash_relation(p, q),
            // A skill name with no wildcard character names one skill, and every harness
            // compares it whole.
            (Some(p), Some(q)) if x == "skill" && is_plain(p) && is_plain(q) => Relation::Disjoint,
            _ => Relation::Unknown,
        };
    }
    if capability_covers(x, y) {
        // `edit(src/**)` against `write` overlaps without either holding the other.
        return if a.pattern.is_none() {
            Relation::Covers
        } else {
            Relation::Unknown
        };
    }
    if capability_covers(y, x) {
        return if b.pattern.is_none() {
            Relation::CoveredBy
        } else {
            Relation::Unknown
        };
    }
    Relation::Disjoint
}

/// A `bash` pattern as far as the three matchers agree on its meaning.
enum BashPattern<'a> {
    /// Matches only this command.
    Literal(&'a str),
    /// Matches every command that starts with this text, and the bare command when the
    /// text ends in a space.
    Prefix(&'a str),
    Other,
}

/// No character any of the matchers reads as a wildcard or an escape.
fn is_plain(text: &str) -> bool {
    !text.contains(['*', '?', '\\', '\n', '\r'])
}

fn bash_pattern(pattern: &str) -> BashPattern<'_> {
    let wildcards = pattern.matches('*').count();
    let literal = pattern.strip_suffix('*').unwrap_or(pattern);
    let plain = is_plain(literal);
    match (wildcards, pattern.ends_with('*'), plain) {
        (0, _, true) => BashPattern::Literal(pattern),
        (1, true, true) => BashPattern::Prefix(literal),
        _ => BashPattern::Other,
    }
}

fn prefix_matches(prefix: &str, command: &str) -> bool {
    command.starts_with(prefix) || bare_prefix(prefix) == Some(command)
}

fn bare_prefix(prefix: &str) -> Option<&str> {
    prefix.strip_suffix(' ')
}

/// Match one concrete tool subject. `None` means Mars cannot interpret the pattern
/// for this capability or the subject is not a concrete MCP tool key.
pub fn match_tool_pattern(capability: &str, pattern: &str, subject: &str) -> Option<bool> {
    let capability = capability.trim();
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return None;
    }
    if capability.eq_ignore_ascii_case("mcp") {
        // A parameter is not a name: `match_mcp_call` matches those.
        let (pattern, None) = parse_mcp_ref(pattern).ok()? else {
            return None;
        };
        let subject = parse_mcp_subject(subject)?;
        return Some(matches!(
            mcp_relation(&pattern, &subject),
            Relation::Equal | Relation::Covers
        ));
    }
    match canonicalize_head(capability) {
        Capability::Builtin("bash") => Some(bash_matches(pattern, subject)),
        Capability::Builtin("skill") if is_plain(pattern) => Some(pattern == subject),
        _ => None,
    }
}

/// Whether a call of the MCP tool `tool` (`server/tool`, by its real names) with `input` matches a
/// rule on one parameter, `mcp(server/tool(repo:acme*))`. An argument that can't be read is an error,
/// because `false` would let the call through.
pub fn match_mcp_call(
    rule: &str,
    tool: &str,
    input: &serde_json::Map<String, serde_json::Value>,
) -> Result<bool, &'static str> {
    let rule = parse_mars_tool_name(rule).ok();
    let (names, parameter) = rule
        .as_ref()
        .and_then(|rule| {
            let Capability::Mcp(names) = &rule.capability else {
                return None;
            };
            Some((names, McpParameter::parse(rule.pattern.as_deref()?)?))
        })
        .ok_or("the rule must be a rule on one MCP parameter, as in mcp(server/tool(repo:x))")?;
    let called = parse_mcp_subject(tool)
        .ok_or("the tool must be `server/tool`, with neither name empty and no `*`")?;
    Ok(*names == called && parameter.matches(input))
}

fn bash_matches(pattern: &str, command: &str) -> bool {
    let pattern = normalize_bash_pattern(pattern);
    match bash_pattern(&pattern) {
        BashPattern::Literal(literal) => literal == command,
        BashPattern::Prefix(prefix) => prefix_matches(prefix, command),
        BashPattern::Other => {
            glob_match(&pattern, command)
                || pattern
                    .strip_suffix('*')
                    .and_then(bare_prefix)
                    .is_some_and(|bare| glob_match(bare, command))
        }
    }
}

fn bash_relation(p: &str, q: &str) -> Relation {
    let (p, q) = (normalize_bash_pattern(p), normalize_bash_pattern(q));
    if p == q {
        return Relation::Equal;
    }
    match (bash_pattern(&p), bash_pattern(&q)) {
        (BashPattern::Literal(_), BashPattern::Literal(_)) => Relation::Disjoint,
        (BashPattern::Prefix(prefix), BashPattern::Literal(command)) => {
            if prefix_matches(prefix, command) {
                Relation::Covers
            } else {
                Relation::Disjoint
            }
        }
        (BashPattern::Literal(command), BashPattern::Prefix(prefix)) => {
            if prefix_matches(prefix, command) {
                Relation::CoveredBy
            } else {
                Relation::Disjoint
            }
        }
        (BashPattern::Prefix(x), BashPattern::Prefix(y)) => {
            if y.starts_with(x) {
                Relation::Covers
            } else if x.starts_with(y) {
                Relation::CoveredBy
            } else {
                Relation::Disjoint
            }
        }
        _ => Relation::Unknown,
    }
}

fn mcp_relation(a: &McpRef, b: &McpRef) -> Relation {
    let server = segment_relation(&a.server, &b.server);
    let tool = segment_relation(&a.tool, &b.tool);
    match (server, tool) {
        (Relation::Disjoint, _) | (_, Relation::Disjoint) => Relation::Disjoint,
        (Relation::Equal, other) | (other, Relation::Equal) => other,
        (x, y) if x == y => x,
        // `*/tool` against `github/*`: they meet at `github/tool` and neither holds the other.
        _ => Relation::Unknown,
    }
}

/// A pattern that matches another's text holds it whole: only a `*` matches a `*`, and then it
/// matches whatever that `*` stands for. `Unknown` is two patterns that share some names.
fn segment_relation(a: &McpSegment, b: &McpSegment) -> Relation {
    let (a, b) = (a.as_str(), b.as_str());
    match (glob_match(a, b), glob_match(b, a)) {
        (true, true) => Relation::Equal,
        (true, false) => Relation::Covers,
        (false, true) => Relation::CoveredBy,
        (false, false) if share_a_name(a, b) => Relation::Unknown,
        (false, false) => Relation::Disjoint,
    }
}

/// Whether some name matches both patterns, when neither holds the other. Only the text before
/// the first `*` and after the last can rule it out: one name has room for the rest of both.
fn share_a_name(a: &str, b: &str) -> bool {
    fn ends(pattern: &str) -> Option<(&str, &str)> {
        Some((pattern.split_once('*')?.0, pattern.rsplit_once('*')?.1))
    }
    let (Some((a_start, a_end)), Some((b_start, b_end))) = (ends(a), ends(b)) else {
        return false;
    };
    (a_start.starts_with(b_start) || b_start.starts_with(a_start))
        && (a_end.ends_with(b_end) || b_end.ends_with(a_end))
}

/// Each allow, load, defer or ask in `policy`, by index, with the stricter rule that covers it or has its
/// key: a call it matches also matches that rule, so under strictest-wins it never applies.
/// `*` takes part only through [`closed_parameter`], and a pair [`relation`] cannot decide is left out:
/// the enforcer matches the real call.
pub fn covered(policy: &EffectiveToolPolicy) -> Vec<(usize, &ToolRule)> {
    policy
        .rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.action != ToolAction::Deny && !rule.is_wildcard())
        .filter_map(|(index, rule)| {
            policy
                .rules
                .iter()
                .filter(|other| other.action.strictness() > rule.action.strictness())
                .filter(|other| !other.is_wildcard())
                .filter(|other| {
                    matches!(
                        relation(ToolKey::from(*other), ToolKey::from(rule)),
                        Relation::Equal | Relation::Covers
                    )
                })
                .min_by_key(|other| std::cmp::Reverse(other.action.strictness()))
                .or_else(|| closed_parameter(policy, rule))
                .map(|other| (index, other))
        })
        .collect()
}

/// The `'*': deny` that refuses every call an `ask` on an MCP parameter could match, when no rule
/// opens the tool. Such an ask doesn't name the tool, so by itself it must not make an app offer the
/// matching calls to a person who could then allow them.
fn closed_parameter<'p>(policy: &'p EffectiveToolPolicy, rule: &ToolRule) -> Option<&'p ToolRule> {
    if !rule.is_mcp_parameter() {
        return None;
    }
    // The joined name, because `mcp__a__b__c` can be tool `b__c` of `a` or tool `c` of `a__b`.
    let joined = |rule: &ToolRule| {
        let names = rule.capability.mcp_ref()?;
        Some(format!(
            "{}__{}",
            names.server.as_str(),
            names.tool.as_str()
        ))
    };
    let tool = joined(rule)?;
    let opened = policy.rules.iter().any(|other| {
        other.action != ToolAction::Deny
            && !other.is_mcp_parameter()
            && joined(other).is_some_and(|names| glob_match(&names, &tool))
    });
    policy
        .rules
        .iter()
        .find(|other| !opened && other.is_wildcard() && other.action == ToolAction::Deny)
}

#[cfg(test)]
mod tests {
    use super::Relation::*;
    use super::*;

    fn rel(a: &str, b: &str) -> Relation {
        let (a, b) = (
            parse_mars_tool_name(a).unwrap(),
            parse_mars_tool_name(b).unwrap(),
        );
        relation((&a).into(), (&b).into())
    }

    fn flipped(relation: Relation) -> Relation {
        match relation {
            Covers => CoveredBy,
            CoveredBy => Covers,
            other => other,
        }
    }

    #[test]
    fn relations() {
        let rows: &[(&str, &str, Relation)] = &[
            // Same key, spelled two ways.
            ("bash", "shell", Equal),
            ("bash(git push:*)", "bash(git push *)", Equal),
            ("read(src/**)", "read(src/**)", Equal),
            ("mcp(github)", "mcp(github/*)", Equal),
            // Capabilities.
            ("edit", "write", Covers),
            ("edit", "notebook", Covers),
            ("web", "web_search", Covers),
            ("web", "web_fetch", Covers),
            ("write", "notebook", Disjoint),
            ("web_search", "web_fetch", Disjoint),
            ("edit", "web", Disjoint),
            ("bash", "read", Disjoint),
            ("grep", "read", Disjoint),
            ("edit", "bash(git *)", Disjoint),
            ("skill(init)", "agent(init)", Disjoint),
            // Unscoped covers scoped; scoped never covers unscoped.
            ("bash", "bash(git *)", Covers),
            ("read", "read(src/**)", Covers),
            ("edit", "write(src/**)", Covers),
            ("web", "web_fetch(domain:example.com)", Covers),
            ("write(src/**)", "edit", CoveredBy),
            ("edit(src/**)", "write", Unknown),
            ("edit(src/**)", "write(src/**)", Unknown),
            ("web_fetch(domain:a.com)", "web", CoveredBy),
            // Bash prefixes.
            ("bash(git *)", "bash(git push *)", Covers),
            ("bash(git *)", "bash(git push)", Covers),
            ("bash(git *)", "bash(git)", Covers),
            ("bash(git *)", "bash(gitk)", Disjoint),
            ("bash(git *)", "bash(gitk *)", Disjoint),
            ("bash(git*)", "bash(gitk *)", Covers),
            ("bash(git*)", "bash(git *)", Covers),
            ("bash(git*)", "bash(git)", Covers),
            ("bash(*)", "bash(git push *)", Covers),
            ("bash(git push *)", "bash(git pull *)", Disjoint),
            ("bash(git push *)", "bash(git status)", Disjoint),
            ("bash(git status)", "bash(git status -s)", Disjoint),
            ("bash(git status)", "bash(git status)", Equal),
            ("bash(git push *)", "bash(git push -f *)", Covers),
            ("bash(git push -f *)", "bash(git push *)", CoveredBy),
            ("bash(pkill -f *)", "bash(pkill -f)", Covers),
            // Bash patterns that are not a literal plus one trailing `*`.
            ("bash(git * main)", "bash(git push main)", Unknown),
            ("bash(git *)", "bash(git * main)", Unknown),
            ("bash(git **)", "bash(git push *)", Unknown),
            ("bash(*git)", "bash(git)", Unknown),
            ("bash(git ?*)", "bash(git a *)", Unknown),
            ("bash(git push?)", "bash(git push1)", Unknown),
            ("bash(git push?)", "bash(git push *)", Unknown),
            ("bash(git *)", "bash(git\\ push)", Unknown),
            ("bash(git\\ *)", "bash(git\\ push *)", Unknown),
            // Paths are never compared as text.
            ("read(src/**)", "read(src/lib/**)", Unknown),
            ("read(./src/*)", "read(src/*)", Unknown),
            ("read(~/x)", "read(/home/x)", Unknown),
            ("read(src/a)", "read(src/b)", Unknown),
            ("write(src/**)", "write(docs/**)", Unknown),
            ("grep(src/**)", "grep(src/a/**)", Unknown),
            ("skill(init)", "skill(review)", Disjoint),
            ("skill(init)", "skill(re*)", Unknown),
            (
                "web_fetch(domain:a.com)",
                "web_fetch(domain:b.com)",
                Unknown,
            ),
            // MCP.
            ("mcp(github)", "mcp(github/create_issue)", Covers),
            ("mcp(github/*)", "mcp(github/create_issue)", Covers),
            ("mcp(*/*)", "mcp(github)", Covers),
            ("mcp(*/*)", "mcp(github/create_issue)", Covers),
            ("mcp(*/create_issue)", "mcp(github/create_issue)", Covers),
            (
                "mcp(github/create_issue)",
                "mcp(github/delete_repo)",
                Disjoint,
            ),
            ("mcp(github)", "mcp(gitlab)", Disjoint),
            ("mcp(github)", "mcp(gitlab/x)", Disjoint),
            ("mcp(*/create_issue)", "mcp(github/*)", Unknown),
            ("mcp(github/Create)", "mcp(github/create)", Disjoint),
            ("mcp(github)", "bash", Disjoint),
            ("mcp(github)", "bash(git *)", Disjoint),
            ("mcp(*/*)", "edit", Disjoint),
            // `*`, unknown names and wire tokens.
            ("*", "bash", Unknown),
            ("*", "mcp(github)", Unknown),
            ("*", "*", Equal),
            ("mystery", "mystery", Equal),
            ("mystery", "mystery(x)", Unknown),
            ("mystery", "other", Disjoint),
            ("mystery", "bash", Disjoint),
            ("mystery", "mcp(github)", Disjoint),
            ("mcp__github__create_issue", "mcp(github)", Unknown),
            (
                "mcp__github__create_issue",
                "mcp__github__create_issue",
                Equal,
            ),
            ("mcp__github__a", "mcp__github__b", Unknown),
        ];
        for (a, b, expected) in rows {
            assert_eq!(rel(a, b), *expected, "{a} against {b}");
            assert_eq!(rel(b, a), flipped(*expected), "{b} against {a}");
        }
    }

    #[test]
    fn match_tool_pattern_cases() {
        let rows: &[(&str, &str, &str, Option<bool>)] = &[
            ("bash", "git clean *", "git clean -fd", Some(true)),
            ("bash", "git clean *", "git status", Some(false)),
            ("skill", "review", "review", Some(true)),
            ("mcp", "github", "github/list_issues", Some(true)),
            ("mcp", "*/List", "github/list", Some(false)),
            ("mcp", "github/*", "github/list_issues", Some(true)),
            ("mcp", "github/*", "github/repo/delete", Some(true)),
            ("mcp", "*/*", "github/repo/delete", Some(true)),
            // The subject's tool is everything after the first `/`; a pattern's grammar is unchanged.
            ("mcp", "github/repo/delete", "github/repo/delete", None),
            ("mcp", "github/delete_*", "github/delete_repo", Some(true)),
            ("mcp", "git*", "github/delete_repo", Some(true)),
            ("mcp", "github/*", "github/run(fast)", Some(true)),
            ("mcp", "github/run(fast)", "github/run(fast)", None),
            ("mcp", "github/*", "github", None),
            ("mcp", "github/*", "github/", None),
            ("mcp", "github/*", "github/*", None),
            ("mcp", "*/*", "/delete", None),
            ("mcp", "*/*", "*/delete", None),
            ("read", "src/**", "src/chapter.md", None),
        ];
        for (capability, pattern, subject, expected) in rows {
            assert_eq!(
                match_tool_pattern(capability, pattern, subject),
                *expected,
                "{capability} {pattern} {subject}"
            );
        }
    }
}
