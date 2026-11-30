//! `harness_order` and `catalog_providers` limit what is chosen for you; what a launch asks for
//! always runs, with the line saying it is outside.

use assert_fs::TempDir;
use serde_json::{Value, json};

use super::common::{install_fake_harnesses, replace_path_with, setup_bundle_project};
use crate::test_common::{API_PATH, mars_cmd};

const AGENT: &str = r#"---
name: reviewer
models: [codexish, claude-opus-4-6]
---
Review changes."#;

fn bundle(settings: &str, agent: &str, extra_args: &[&str]) -> Value {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude", "codex", "pi"]);
    let config = format!(
        "[settings]\n{settings}\n\n[models.codexish]\nmodel = \"gpt-5\"\nprovider = \"openai\"\nharness = \"codex\"\n\n[models.autoopenai]\nprovider = \"openai\"\nmatch = [\"gpt-5\"]\n"
    );
    let (server, project_root) = setup_bundle_project(&temp, "bundle-source", agent, &[], &config);
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.args(extra_args);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn an_entry_naming_an_unlisted_harness_is_passed_over_not_rerouted() {
    let bundle = bundle("harness_order = [\"claude\", \"pi\"]", AGENT, &[]);
    assert_eq!(bundle["routing"]["model_token"], "claude-opus-4-6");
    assert_eq!(bundle["routing"]["harness"], "claude");
    let report = &bundle["routing"]["route_trace"];
    assert_eq!(report["limits"]["pass"], 1);
    assert_eq!(
        report["limits"]["harness_order"]["values"],
        json!(["claude", "pi"])
    );
    let passed_over = &report["model_attempts"][0]["passed_over"];
    assert_eq!(passed_over["setting"], "harness_order");
    assert_eq!(passed_over["outside"], "codex");
    assert!(passed_over["file"].as_str().unwrap().ends_with("mars.toml"));
    assert_eq!(report["model_attempts"].as_array().unwrap().len(), 2);
}

#[test]
fn when_every_entry_is_outside_the_first_one_that_runs_does() {
    let agent = "---\nname: reviewer\nmodels: [codexish]\n---\nReview changes.";
    let bundle = bundle("harness_order = [\"claude\"]", agent, &[]);
    assert_eq!(bundle["routing"]["harness"], "codex");
    let report = &bundle["routing"]["route_trace"];
    assert_eq!(report["limits"]["pass"], 2);
    assert_eq!(report["model_attempts"].as_array().unwrap().len(), 1);
    assert_eq!(
        report["model_attempts"][0]["passed_over"]["outside"],
        "codex"
    );
}

#[test]
fn a_model_asked_for_runs_though_its_harness_is_unlisted() {
    let bundle = bundle(
        "harness_order = [\"claude\"]",
        AGENT,
        &["--model", "codexish"],
    );
    assert_eq!(bundle["routing"]["model_token"], "codexish");
    assert_eq!(bundle["routing"]["harness"], "codex");
    assert_eq!(bundle["routing"]["route_trace"]["limits"]["pass"], 2);
}

#[test]
fn an_unlisted_default_harness_is_skipped() {
    let agent = "---\nname: reviewer\nmodel: claude-opus-4-6\n---\nReview changes.";
    let bundle = bundle(
        "harness_order = [\"pi\", \"claude\"]\ndefault_harness = \"codex\"",
        agent,
        &[],
    );
    let tried = bundle["provenance"]["candidates_tried"].as_str().unwrap();
    assert!(!tried.contains("codex"), "{tried}");
}

#[test]
fn a_provider_outside_catalog_providers_is_passed_over_and_asked_for_runs() {
    let settings = "catalog_providers = [\"anthropic\"]";
    let listed = bundle(settings, AGENT, &[]);
    assert_eq!(listed["routing"]["model_token"], "claude-opus-4-6");
    let outside = &listed["routing"]["route_trace"]["model_attempts"][0]["passed_over"];
    assert_eq!(outside["setting"], "catalog_providers");
    assert_eq!(outside["outside"], "openai");

    let asked = bundle(settings, AGENT, &["--model", "codexish"]);
    assert_eq!(asked["routing"]["model_token"], "codexish");
    assert_eq!(asked["routing"]["route_trace"]["limits"]["pass"], 2);
}

#[test]
fn a_pattern_alias_outside_the_provider_set_runs_when_asked() {
    let bundle = bundle(
        "catalog_providers = [\"anthropic\"]",
        AGENT,
        &["--model", "autoopenai"],
    );
    assert_eq!(bundle["routing"]["model"], "gpt-5");
    assert_eq!(bundle["routing"]["route_trace"]["limits"]["pass"], 2);
}
