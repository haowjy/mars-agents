//! `fixtures/compose-agent/<case>/`: `agent.md`, the Agent (none for a `null` base),
//! `request.json` (`overlays`: config files whose `[agents.agent]` tables stand above it, lowest
//! first)
//! and `expected.json`, what `composeAgent` returns.

use std::fs;

use mars_schema::agent_overlay::{AgentBase, compose_agent};
use mars_schema::config::AgentOverlay;

mod common;

#[derive(serde::Deserialize)]
struct Request {
    overlays: Vec<String>,
}

#[derive(serde::Deserialize)]
struct File {
    agents: indexmap::IndexMap<String, AgentOverlay>,
}

#[test]
fn compose_agent_fixtures_match() {
    for case in common::cases("compose-agent") {
        let request: Request =
            serde_json::from_slice(&fs::read(case.join("request.json")).unwrap()).unwrap();
        // The base goes through the JSON `read` returns, as a JavaScript caller's does.
        let base: AgentBase = match fs::read_to_string(case.join("agent.md")) {
            Ok(text) => {
                let fields = mars_schema::agent::read(&text).fields.unwrap();
                serde_json::from_value(serde_json::to_value(&fields).unwrap()).unwrap()
            }
            Err(_) => AgentBase::default(),
        };
        let overlays: Vec<AgentOverlay> = (request.overlays.iter())
            .map(|text| toml::from_str::<File>(text).unwrap().agents["agent"].clone())
            .collect();
        let composed = compose_agent(&base, &overlays);
        common::assert_file(&case.join("expected.json"), &common::pretty(&composed));
    }
}
