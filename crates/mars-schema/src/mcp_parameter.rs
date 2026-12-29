//! The parameter of an MCP rule, `mcp(server/tool(parameter:value))`: how it is written and which
//! calls it matches.
//!
//! A rule's `pattern` holds it as `parameter:value`. Claude Code applies the same text itself, so
//! [`McpParameter::matches`] gives Claude Code's answers: each rule below was checked on 2.1.358 by
//! calling a tool with exact inputs, and `fixtures/match-mcp-call/` holds the table.

use serde_json::{Map, Value};

use crate::models::glob_match;

pub(crate) const MCP_PARAMETER_GRAMMAR: &str = "mcp(server/tool(parameter:value)) with one server and one tool named in full, one parameter (letters, digits, `_`, `-` and `.`) and a value, where `*` matches any characters; write one rule per parameter, and write any other character in a server or tool name as `_`";

/// One parameter and the value it must have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct McpParameter<'a> {
    name: &'a str,
    value: &'a str,
}

impl<'a> McpParameter<'a> {
    /// `parameter:value`, split at the first `:`. Claude Code skips a rule with any other parameter
    /// name, so such a rule would restrict nothing.
    pub(crate) fn parse(text: &'a str) -> Option<Self> {
        let (name, value) = text.split_once(':')?;
        let (name, value) = (trim(name), trim(value));
        let valid = !name.is_empty()
            && !value.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        valid.then_some(Self { name, value })
    }

    /// The rule's `pattern`.
    pub(crate) fn render(&self) -> String {
        format!("{}:{}", self.name, self.value)
    }

    /// Whether a call with this input has the parameter with a matching value. A call can hold both
    /// `repo` and `Repo`; either counts.
    pub(crate) fn matches(&self, input: &Map<String, Value>) -> bool {
        let (name, pattern) = (self.name.to_uppercase(), self.value.to_uppercase());
        input
            .iter()
            .filter(|(key, _)| key.to_uppercase() == name)
            .any(|(_, value)| value_matches(&pattern, value))
    }
}

/// An object, or a list that holds an object or a list, matches whatever the pattern says: nothing
/// can be read out of it, and a deny must not be got around that way.
fn value_matches(pattern: &str, value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Object(_) => true,
        Value::Array(items) if items.is_empty() => glob_match(pattern, ""),
        Value::Array(items) => items
            .iter()
            .any(|item| scalar_text(item).is_none_or(|text| text_matches(pattern, &text))),
        scalar => scalar_text(scalar).is_some_and(|text| text_matches(pattern, &text)),
    }
}

/// Upper case, not lower, decides which letters are one: `ß` is `SS` and `ſ` is `S`, but the Kelvin
/// sign is not `k`.
fn text_matches(pattern: &str, text: &str) -> bool {
    glob_match(pattern, &trim(text).to_uppercase())
}

/// A value that is not an object or a list, as JavaScript's `String` writes it.
fn scalar_text(value: &Value) -> Option<String> {
    Some(match value {
        Value::Null => "null".into(),
        Value::Bool(value) => value.to_string(),
        Value::Number(number) => javascript_number(number.as_f64()?),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => return None,
    })
}

/// JavaScript's `trim`: Rust's whitespace with U+FEFF and without U+0085.
fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

/// A number as JavaScript writes it: `1.0` is `1`, `1e21` is `1e+21`, `0.0000001` is `1e-7`. Rust and
/// JavaScript agree on the shortest digits and differ in when they use an exponent.
fn javascript_number(number: f64) -> String {
    if number == 0.0 {
        return "0".into();
    }
    if (1e-6..1e21).contains(&number.abs()) {
        return number.to_string();
    }
    let text = format!("{number:e}");
    if text.contains("e-") {
        text
    } else {
        text.replace('e', "e+")
    }
}
