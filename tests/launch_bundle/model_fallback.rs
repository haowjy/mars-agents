//! Profile fallback membership is independent of the active settings match.

use assert_fs::TempDir;
use serde_json::{Value, json};

use super::common::{install_fake_harnesses, replace_path_with, setup_bundle_project};
use crate::test_common::{API_PATH, mars_cmd, now_unix_secs};

fn assert_profile_falls_back(policies: &str, overrides: &str) {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let profile = format!(
        "---\nname: reviewer\nmodel: gpt55\nmodel-policies:\n{policies}\n---\nReview changes."
    );
    let config = format!(
        r#"[settings]
targets = [".claude"]

[models.gpt55]
model = "gpt-5"

[models.gptmini]
model = "gpt-5.4-mini"

[models.sonnet]
model = "claude-opus-4-6"

{overrides}"#
    );
    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", &profile, &[], &config);
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["model_token"], "sonnet");
    assert_eq!(bundle["routing"]["model"], "claude-opus-4-6");
    assert_eq!(bundle["routing"]["harness"], "claude");
    assert_eq!(bundle["execution_policy"]["effort"], "high");
}

#[test]
fn flagged_primary_does_not_veto_other_candidates() {
    assert_profile_falls_back(
        r#"  - match: {alias: gpt55}
    no-fallback: true
  - match: {alias: sonnet}
    override: {effort: high}"#,
        "",
    );
}

#[test]
fn unmatched_primary_override_preserves_profile_candidates() {
    assert_profile_falls_back(
        r#"  - match: {alias: gpt55}
  - match: {alias: sonnet}
    override: {effort: high}"#,
        "[agents.reviewer]\nmodel = \"gptmini\"",
    );
}

#[test]
fn middle_primary_does_not_hide_earlier_candidates() {
    assert_profile_falls_back(
        r#"  - match: {alias: sonnet}
    override: {effort: high}
  - match: {alias: gpt55}"#,
        "",
    );
}

#[test]
fn overlay_settings_match_does_not_remove_profile_candidates() {
    assert_profile_falls_back(
        r#"  - match: {alias: gpt55}
  - match: {alias: sonnet}
    override: {effort: high}"#,
        r#"[[agents.reviewer.model-policies]]
match = {alias = "gpt55"}
no-fallback = true
override = {effort = "low"}"#,
    );
}

#[test]
fn global_settings_match_does_not_remove_profile_candidates() {
    assert_profile_falls_back(
        r#"  - match: {alias: sonnet}
    override: {effort: high}"#,
        r#"[[settings.model-policies]]
match = {alias = "gpt55"}
no-fallback = true
override = {effort = "low"}"#,
    );
}

#[test]
fn literal_candidate_does_not_consume_an_alias_with_the_same_token() {
    assert_profile_falls_back(
        r#"  - match: {alias: gpt55}
  - match: {model: sonnet}
  - match: {alias: sonnet}
    override: {effort: high}"#,
        "",
    );
}

#[test]
fn flagged_entry_does_not_ban_an_unflagged_entry_for_the_same_alias() {
    assert_profile_falls_back(
        r#"  - match: {alias: gpt55}
  - match: {alias: sonnet}
    no-fallback: true
    override: {effort: high}
  - match: {alias: sonnet}
    override: {effort: low}"#,
        "",
    );
}

#[test]
fn alias_backup_rules_resolve_differently_from_explicit_model_token() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        r#"---
name: reviewer
model: primary
model-policies:
  - match: {alias: primary}
  - match: {model: gpt-5}
    override: {effort: high}
  - match: {alias: gpt-5}
    override: {effort: low}
---
Review changes.
"#,
        &[],
        r#"[settings]
targets = [".codex"]
native_agents = { harnesses = [], every_agent = false }
[models.primary]
model = "claude-opus-4-6"
[models.gpt-5]
model = "gpt-5.4-mini"
"#,
    );

    // The common catalog contains gpt-5, but not the colliding alias's model.
    std::fs::write(
        crate::test_common::cache_path(&project_root),
        serde_json::json!({
            "models": [
                {"id": "claude-opus-4-6", "provider": "anthropic"},
                {"id": "gpt-5", "provider": "openai"},
                {"id": "gpt-5.4-mini", "provider": "openai"}
            ],
            "fetched_at": null
        })
        .to_string(),
    )
    .unwrap();

    for (args, expected_model, expected_effort) in [
        (vec![], "gpt-5", "high"),
        (vec!["--model", "gpt-5"], "gpt-5.4-mini", "low"),
    ] {
        let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
        cmd.args([
            "build",
            "launch-bundle",
            "--agent",
            "reviewer",
            "--no-refresh-models",
        ])
        .args(args)
        .env("PATH", replace_path_with(&bin_dir));
        let output = cmd.assert().success().get_output().clone();
        let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(bundle["routing"]["model"], expected_model);
        assert_eq!(bundle["execution_policy"]["effort"], expected_effort);
    }
}

/// `agents list` names what a launch runs: the same walk gives both, backup and effort included.
#[test]
fn agents_list_default_is_the_launch_bundles_routing() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let profile = "---\nname: reviewer\nmodel: gpt55\nmodel-policies:\n  - match: {alias: sonnet}\n    override: {effort: high}\n---\nReview changes.";
    let config = "[settings]\ntargets = [\".claude\"]\n\n[models.gpt55]\nmodel = \"gpt-5\"\n\n[models.sonnet]\nmodel = \"claude-opus-4-6\"\n";
    let (server, project_root) = setup_bundle_project(&temp, "bundle-source", profile, &[], config);
    let run = |args: &[&str]| -> Value {
        let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
        cmd.args(args).env("PATH", replace_path_with(&bin_dir));
        let output = cmd.assert().success().get_output().clone();
        serde_json::from_slice(&output.stdout).unwrap()
    };

    let bundle = run(&["build", "launch-bundle", "--agent", "reviewer"]);
    let listed = run(&["agents", "list", "--json"]);
    let default = &listed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["name"] == "reviewer")
        .unwrap()["default"];
    assert_eq!(default["model"], bundle["routing"]["model_token"]);
    assert_eq!(default["model_id"], bundle["routing"]["model"]);
    assert_eq!(default["harness"], bundle["routing"]["harness"]);
    assert_eq!(default["effort"], bundle["execution_policy"]["effort"]);
    assert_eq!(default["model"], "sonnet");
}

/// `agents show` reports what a launch does: a row that can't run says why, an agent with no
/// default still has the harness its own default runs on, and `decided_by` names the file that
/// wrote the entry the view names even after a `...` splice across config files.
#[test]
fn agents_show_reports_the_launch_per_row_and_per_file() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agents = [
        (
            "reviewer",
            "---\nname: reviewer\nmodels:\n  - gpt55\n---\nReview.",
        ),
        ("nodef", "---\nname: nodef\n---\nNo model."),
    ];
    let config = "[settings]\ntargets = [\".claude\"]\n\n[models.gpt55]\nmodel = \"gpt-5\"\n\n[models.sonnet]\nmodel = \"claude-opus-4-6\"\nprompting = \"Be terse.\"\nnote = \"Careful.\"\n\n[agents.reviewer]\nmodels = [\"sonnet\", \"...\"]\n";
    let (server, project_root) = super::common::setup_bundle_project_with_agents(
        &temp,
        "bundle-source",
        &agents,
        &[],
        config,
    );
    std::fs::write(
        project_root.join("mars.local.toml"),
        "[agents.reviewer]\nmodels = [\"...\", \"gpt-5.4-mini\"]\n",
    )
    .unwrap();
    let show = |name: &str| -> Value {
        let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
        cmd.args(["agents", "show", name, "--json"])
            .env("PATH", replace_path_with(&bin_dir));
        serde_json::from_slice(&cmd.assert().success().get_output().stdout).unwrap()
    };

    let reviewer = show("reviewer");
    let selected = &reviewer["selected"];
    assert_eq!(selected["model"], "sonnet");
    assert_eq!(selected["prompting"], "Be terse.");
    assert_eq!(selected["note"], "Careful.");
    assert_eq!(selected["decided_by"]["layer"], "overlay");
    let file = selected["decided_by"]["path"].as_str().unwrap();
    assert!(file.ends_with("mars.toml"), "{file}");
    let rows = reviewer["models"].as_array().unwrap();
    let gpt = rows.iter().find(|row| row["model"] == "gpt55").unwrap();
    assert_eq!(gpt["runs"], false);
    assert!(gpt["reason"]["code"].is_string(), "{gpt}");
    assert_eq!(rows[0]["prompting"], "Be terse.");

    let nodef = show("nodef");
    assert!(nodef["selected"]["model"].is_null());
    assert_eq!(nodef["selected"]["harness"], "claude");
    assert!(nodef["selected"]["decided_by"].is_null());
}

/// `agents list` ranks as a launch does without starting an auth command, for every agent.
/// An on-request entry ahead of the default is shown but is no launch candidate: it neither makes
/// the default a fallback nor stands in for it when nothing runs.
#[test]
fn agents_list_default_equals_the_launch_for_every_agent() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude", "opencode", "agy"]);
    let cache_root = temp.path().join("mars-cache");
    std::fs::create_dir_all(cache_root.join("availability")).unwrap();
    let now = now_unix_secs();
    std::fs::write(
        cache_root.join("availability/agy-probe.json"),
        json!({
            "schema_version": 1,
            "harness": "agy",
            "fetched_at": now,
            "last_attempt_at": now,
            "last_error": null,
            "result": {
                "slugs": ["gemini-3.8-flash-high", "gemini-3.8-flash-medium", "gemini-3.8-flash-low"],
                "model_probe_success": true,
                "error": null
            }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        cache_root.join("availability/opencode-probe.json"),
        json!({
            "schema_version": 1,
            "harness": "opencode",
            "fetched_at": now,
            "last_attempt_at": now,
            "last_error": null,
            "result": {
                "model_slugs": [
                    "openai/gpt-5",
                    "openai/gpt-5.4-mini",
                    "openai/gpt-5.5",
                    "anthropic/claude-opus-4-6",
                    "anthropic/claude-opus-4-7",
                    "google/gemini-2.5-pro"
                ],
                "model_probe_success": true,
                "error": null
            }
        })
        .to_string(),
    )
    .unwrap();
    let agents = [
        (
            "prober",
            "---
name: prober
models:
  - gpt55
  - sonnet
---
Probe.",
        ),
        (
            "plain",
            "---
name: plain
models:
  - sonnet
---
Plain.",
        ),
        (
            "nodef",
            "---
name: nodef
---
No model.",
        ),
        (
            "onreq",
            "---
name: onreq
models:
  - sonnet
  - {model: gpt55, no-fallback: true}
---
On request first.",
        ),
        (
            "tiers",
            "---
name: tiers
effort: medium
models:
  - sonnet
  - gem
  - {model: gemini-3.8-flash-high, no-fallback: true}
---
Rows not chosen on a tiered harness.",
        ),
    ];
    let config = "[settings]\ntargets = [\".claude\", \".opencode\", \".agy\"]\nharness_order = [\"opencode\", \"claude\"]\n\n[models.gpt55]\nmodel = \"gpt-5\"\n\n[models.sonnet]\nmodel = \"claude-opus-4-6\"\n\n[models.gem]\nmodel = \"gemini-3.8-flash\"\n\n[agents.onreq]\nmodels = [\"...\", \"sonnet\"]\n";
    let (server, project_root) = super::common::setup_bundle_project_with_agents(
        &temp,
        "bundle-source",
        &agents,
        &[],
        config,
    );
    let mars = |args: &[&str]| {
        let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
        cmd.args(args)
            .env("PATH", replace_path_with(&bin_dir))
            .env("MARS_CACHE_DIR", &cache_root)
            .env("MARS_PROBE_CACHE_TTL_SECS", "600");
        cmd
    };
    let run = |args: &[&str]| -> Value {
        serde_json::from_slice(&mars(args).assert().success().get_output().stdout).unwrap()
    };
    let listed = run(&["agents", "list", "--json"]);
    let listed = listed["agents"].as_array().unwrap();
    assert_eq!(listed.len(), agents.len());
    for agent in listed {
        let name = agent["name"].as_str().unwrap();
        let bundle = run(&["build", "launch-bundle", "--agent", name]);
        let default = &agent["default"];
        assert_eq!(default["harness"], bundle["routing"]["harness"], "{name}");
        let launched = bundle["routing"]["model"]
            .as_str()
            .filter(|id| !id.is_empty());
        assert_eq!(default["model_id"].as_str(), launched, "{name}");
        assert_eq!(
            default["fell_back_from"].as_str(),
            bundle["provenance"]["model_fallback_from"].as_str(),
            "{name}"
        );
    }

    // Rows that weren't chosen route as a launch of that entry, a tiered harness's effort included.
    let tiers = listed
        .iter()
        .find(|agent| agent["name"] == "tiers")
        .unwrap();
    let shown = run(&["agents", "show", "tiers", "--json"]);
    let rows: Vec<_> = tiers["models"]
        .as_array()
        .unwrap()
        .iter()
        .zip(shown["models"].as_array().unwrap())
        .map(|(row, shown)| {
            assert_eq!(
                (&row["model"], &row["harness"], &row["effort"]),
                (&shown["model"], &shown["harness"], &shown["effort"])
            );
            let model = row["model"].as_str().unwrap();
            let bundle = run(&[
                "build",
                "launch-bundle",
                "--agent",
                "tiers",
                "--model",
                model,
            ]);
            assert_eq!(row["harness"], bundle["routing"]["harness"], "{model}");
            assert_eq!(
                row["effort"], bundle["execution_policy"]["effort"],
                "{model}"
            );
            (model, row["harness"].as_str(), row["effort"].as_str())
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("sonnet", Some("opencode"), Some("medium")),
            ("gem", Some("agy"), Some("medium")),
            ("gemini-3.8-flash-high", Some("agy"), Some("high")),
        ]
    );

    let excluded = [
        "--exclude-harness",
        "claude",
        "--exclude-harness",
        "opencode",
        "--exclude-harness",
        "agy",
    ];
    let exhausted = run(&[&["agents", "list", "--json"], &excluded[..]].concat());
    let onreq = exhausted["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["name"] == "onreq")
        .unwrap();
    assert_eq!(onreq["default"]["model"], "sonnet", "{onreq}");
    let mut cmd = mars(
        &[
            &["build", "launch-bundle", "--agent", "onreq"],
            &excluded[..],
        ]
        .concat(),
    );
    let launch_error =
        String::from_utf8(cmd.assert().failure().get_output().stderr.clone()).unwrap();
    let error = onreq["default"]["error"].as_str().unwrap();
    assert!(
        launch_error.lines().next().unwrap().ends_with(error),
        "{error}\n{launch_error}"
    );
}
