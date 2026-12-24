//! `fixtures/append-instructions/<case>/`: the config files present (`config.toml`, `mars.toml`,
//! `mars.local.toml`), an optional `agent.md`, `request.json` (`rows`, `model?`, `literalModel?`,
//! `agent?`, `dependencyAliases?`) and `expected.json`, what `resolveAppendInstructions` returns for
//! the files as `read` reads them, and the errors reading them gave.

use std::fs;

use mars_schema::config_layers::{Launch, resolve_append_instructions};
use mars_schema::models::CachedModel;
use serde_json::{Value, json};

mod common;

/// Declared in the order the runners compare keys in.
#[derive(serde::Serialize)]
struct Expected<'a> {
    pieces: &'a [mars_schema::append_instructions::AppendInstructionPiece],
    errors: &'a [ReadError],
}

#[derive(serde::Serialize)]
struct ReadError {
    file: String,
    code: Value,
    path: Value,
}

#[test]
fn append_instructions_fixtures_match() {
    for case in common::cases("append-instructions") {
        let mut errors = Vec::new();
        let mut read = |file: &str, path: &str| -> Option<Value> {
            let text = fs::read_to_string(case.join(file)).ok()?;
            let reading = mars_schema::read::read(path, &text).unwrap();
            let reading = serde_json::to_value(&reading).unwrap();
            for diagnostic in reading["diagnostics"].as_array().unwrap() {
                if diagnostic["severity"] == "error" {
                    errors.push(ReadError {
                        file: file.to_owned(),
                        code: diagnostic["code"].clone(),
                        path: diagnostic["path"].clone(),
                    });
                }
            }
            Some(reading)
        };
        let mut request: Value =
            serde_json::from_slice(&fs::read(case.join("request.json")).unwrap()).unwrap();
        let layers: Vec<Value> = ["config.toml", "mars.toml", "mars.local.toml"]
            .into_iter()
            .filter_map(|file| {
                let mut layer = read(file, file)?;
                layer["file"] = json!(file);
                Some(layer)
            })
            .collect();
        if let Some(profile) = read("agent.md", "agents/agent.md") {
            request["agent"]["file"] = json!("agent.md");
            request["agent"]["fields"] = profile["fields"].clone();
        }
        request["layers"] = json!(layers);
        let mut rows = request["rows"].take();
        for row in rows.as_array_mut().unwrap() {
            row["provider_key"] = row["provider"].clone();
        }
        let rows: Vec<CachedModel> = serde_json::from_value(rows).unwrap();
        let launch: Launch = serde_json::from_value(request).unwrap();
        let pieces = resolve_append_instructions(&launch, rows).unwrap();
        common::assert_file(
            &case.join("expected.json"),
            &common::pretty(&Expected {
                pieces: &pieces,
                errors: &errors,
            }),
        );
    }
}
