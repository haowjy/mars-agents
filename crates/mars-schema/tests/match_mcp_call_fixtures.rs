//! The calls an MCP parameter rule matches: `fixtures/match-mcp-call/cases.json`. Every answer in
//! `rules` is Claude Code's own (2.1.358), given the name `project` writes for the rule.

use mars_schema::tool_cover::match_mcp_call;
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Deserialize)]
struct Cases {
    tool: String,
    rules: Vec<Case<Map<String, Value>>>,
    tools: Vec<Case<String>>,
    invalid: Vec<Invalid>,
}

#[derive(Deserialize)]
struct Case<T> {
    rule: String,
    matches: Vec<T>,
    misses: Vec<T>,
}

#[derive(Deserialize)]
struct Invalid {
    rule: String,
    tool: String,
}

#[test]
fn match_mcp_call_fixtures_match() {
    let cases: Cases =
        serde_json::from_str(include_str!("../fixtures/match-mcp-call/cases.json")).unwrap();
    for case in &cases.rules {
        for (inputs, expected) in [(&case.matches, true), (&case.misses, false)] {
            for input in inputs {
                let matched = match_mcp_call(&case.rule, &cases.tool, input);
                assert_eq!(matched, Ok(expected), "{} {input:?}", case.rule);
            }
        }
    }
    let input = Map::from_iter([("to".to_string(), json!("x"))]);
    for case in &cases.tools {
        for (tools, expected) in [(&case.matches, true), (&case.misses, false)] {
            for tool in tools {
                let matched = match_mcp_call(&case.rule, tool, &input);
                assert_eq!(matched, Ok(expected), "{} {tool}", case.rule);
            }
        }
    }
    for Invalid { rule, tool } in &cases.invalid {
        assert!(match_mcp_call(rule, tool, &input).is_err(), "{rule} {tool}");
    }
}
