use super::common::{install_fake_harnesses, replace_path_with, setup_bundle_project};
use crate::test_common::{API_PATH, configure_assert_cmd, mars, mars_cmd, sample_catalog_json};
use assert_fs::TempDir;
use assert_fs::prelude::*;
use httpmock::MockServer;
use httpmock::prelude::*;
use serde_json::Value;

fn assert_field_absent_or_null(bundle: &Value, field: &str) {
    assert!(
        bundle.get(field).is_none() || bundle[field].is_null(),
        "{field} should be absent or null"
    );
}

#[test]
fn build_launch_bundle_outputs_schema_and_slot_placeholders() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
skills: [planning]
tools:
  Bash: allow
  Write: allow
  mcp(plugin:context7:context7): allow
  Agent: deny
---

Review code changes.
"#;
    let skill_content =
        "---\nname: planning\ndescription: Plan tasks\n---\nUse this skill to plan.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[("planning", skill_content)],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "codex",
        "--model",
        "gpt-5",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let stdout = String::from_utf8(output.stdout).unwrap();

    let bundle: Value = serde_json::from_str(&stdout).expect("launch-bundle should emit JSON");

    assert_eq!(
        bundle["version"],
        mars_schema::launch_bundle::LAUNCH_BUNDLE_VERSION
    );
    assert_eq!(bundle["agent"].as_str(), Some("reviewer"));
    assert_eq!(
        bundle["agent_body"].as_str(),
        Some("\nReview code changes.\n")
    );
    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");
    assert!(system_instruction.contains("# Agent Profile\n\nReview code changes.\n\n"));
    assert!(!system_instruction.contains("# Agent Profile\n\n\nReview code changes.\n\n"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert!(bundle["routing"]["selection_kind"].is_string());
    assert!(bundle["routing"]["match_evidence"].is_string());
    assert!(bundle["routing"]["harness_model"].is_string());
    assert!(bundle["routing"]["harness_model_source"].is_string());
    assert!(bundle["routing"]["harness_model_confidence"].is_string());
    assert_eq!(
        bundle["routing"]["route_trace"]["version"].as_u64(),
        Some(3)
    );
    assert!(bundle["provenance"]["selection_kind"].is_string());
    assert!(bundle["provenance"]["match_evidence"].is_string());
    assert!(bundle["provenance"]["candidates_tried"].is_string());
    assert_eq!(
        bundle["execution_policy"]["network"],
        serde_json::json!({"mode": null, "allow": [], "deny": []})
    );
    assert_eq!(
        bundle["tools"]["allowed"],
        serde_json::json!(["exec_command", "apply_patch"])
    );
    assert_eq!(
        bundle["tools"]["disallowed"],
        serde_json::json!([
            "spawn_agent",
            "send_input",
            "resume_agent",
            "wait_agent",
            "close_agent",
            "send_message",
            "followup_task",
            "interrupt_agent",
            "list_agents"
        ])
    );
    assert_eq!(bundle["tools"]["mcp"], serde_json::json!([]));
    assert_eq!(
        bundle["tools"]["capability_natives"],
        serde_json::json!({
            "agent": {
                "native": [
                    "spawn_agent", "send_input", "resume_agent", "wait_agent", "close_agent",
                    "send_message", "followup_task", "interrupt_agent", "list_agents"
                ],
                "native_status": "known"
            },
            "task": { "native": ["update_plan"], "native_status": "known" }
        })
    );
    // The MCP ref Codex cannot represent is a gap in its rule, not a launch warning.
    assert!(
        bundle["tools"]["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .any(|rule| rule["capability"] == "mcp" && rule["native_status"] == "unknown")
    );
    assert_eq!(bundle["warnings"], serde_json::json!([]));
    assert!(bundle["provenance"]["harness_stability"].is_null());

    for slot in [
        "completion_contract",
        "context_prompt",
        "user_prompt_file",
        "context_files",
        "prior_session_context",
        "spawn_metadata",
    ] {
        assert_eq!(bundle["scaffold_slots"][slot].as_str(), Some("###SLOT###"));
    }
}

#[test]
fn build_launch_bundle_supports_ad_hoc_mode_with_model_override() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
skills: [planning]
tools:
  Bash: allow
  Write: allow
---
Review code changes."#;
    let skill_content =
        "---\nname: planning\ndescription: Plan tasks\n---\nUse this skill to plan.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[("planning", skill_content)],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.args(["build", "launch-bundle", "--model", "gpt-5"]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        bundle["version"],
        mars_schema::launch_bundle::LAUNCH_BUNDLE_VERSION
    );
    assert!(bundle["agent"].is_null());
    assert_field_absent_or_null(&bundle, "agent_body");
    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("gpt-5"));
    assert!(bundle["routing"]["harness"].is_string());
    assert_eq!(bundle["tools"]["allowed"], serde_json::json!([]));
    assert_eq!(bundle["tools"]["disallowed"], serde_json::json!([]));
    assert_eq!(bundle["tools"]["mcp"], serde_json::json!([]));
    assert_eq!(bundle["skills"]["loaded"], serde_json::json!([]));
    assert_eq!(bundle["skills"]["available"], serde_json::json!([]));
    assert_eq!(bundle["skills"]["missing"], serde_json::json!([]));
    assert_eq!(
        bundle["prompt_surface"]["supplemental_documents"],
        serde_json::json!(Vec::<Value>::new())
    );
}

#[test]
fn build_launch_bundle_ad_hoc_without_mars_toml() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path(API_PATH);
        then.status(200).json_body(sample_catalog_json());
    });
    let bin_dir = install_fake_harnesses(temp.path(), &["pi"]);
    let project = temp.child("plain-project");
    project.create_dir_all().unwrap();

    let mut cmd = mars();
    configure_assert_cmd(&mut cmd, temp.path(), &server.url(API_PATH));
    cmd.current_dir(project.path())
        .env("PATH", replace_path_with(&bin_dir))
        .args([
            "build",
            "launch-bundle",
            "--model",
            "gpt-5.4-mini",
            "--harness",
            "pi",
        ]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert!(bundle["agent"].is_null());
    assert_field_absent_or_null(&bundle, "agent_body");
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(
        bundle["routing"]["harness_model_source"].as_str(),
        Some("cached-probe")
    );
    assert_eq!(bundle["warnings"], serde_json::json!([]));
    assert_eq!(
        bundle["tools"]["capability_natives"],
        serde_json::json!({
            "agent": { "native": [], "native_status": "absent" },
            "task": { "native": [], "native_status": "absent" }
        })
    );
}

#[test]
fn ad_hoc_launch_bundle_refreshes_stale_catalog_without_mars_toml() {
    use crate::test_common::{sample_cached_models, stale_fetched_at, write_cache};
    use std::fs;
    use std::time::{Duration, Instant};

    let temp = TempDir::new().unwrap();
    let server = MockServer::start();
    let refresh = server.mock(|when, then| {
        when.method(GET).path(API_PATH);
        then.status(200).json_body(sample_catalog_json());
    });
    let bin_dir = install_fake_harnesses(temp.path(), &["pi"]);
    let project = temp.child("plain-project");
    project.create_dir_all().unwrap();
    write_cache(project.path(), sample_cached_models(), &stale_fetched_at());
    let before = fs::read(crate::test_common::cache_path(project.path())).unwrap();

    let mut cmd = mars();
    configure_assert_cmd(&mut cmd, temp.path(), &server.url(API_PATH));
    cmd.current_dir(project.path())
        .env("PATH", replace_path_with(&bin_dir))
        .args([
            "build",
            "launch-bundle",
            "--model",
            "gpt-5.4-mini",
            "--harness",
            "pi",
        ]);
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    // A refresh on its way loses nothing, so a launch bundle does not carry it.
    assert!(
        !bundle["warnings"]
            .to_string()
            .contains("background refresh started")
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while fs::read(crate::test_common::cache_path(project.path())).unwrap() == before {
        assert!(
            Instant::now() < deadline,
            "project-less worker did not update cache"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(refresh.hits(), 1);
    assert!(!project.child("mars.toml").exists());
}

#[test]
fn build_launch_bundle_ad_hoc_supports_skills_missing_metadata_and_execution_overrides() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;
    let skill_content =
        "---\nname: planning\ndescription: Plan tasks\n---\nUse this skill to plan.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[("planning", skill_content)],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--model",
        "gpt-5",
        "--skill",
        "planning,missing_skill",
        "--effort",
        "high",
        "--approval",
        "auto",
        "--sandbox",
        "workspace-write",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert!(bundle["agent"].is_null());
    assert_eq!(
        bundle["skills"]["loaded"][0]["name"].as_str(),
        Some("planning")
    );
    assert_eq!(bundle["skills"]["available"], serde_json::json!([]));
    assert_eq!(
        bundle["skills"]["missing"],
        serde_json::json!(["missing_skill"])
    );

    let docs = bundle["prompt_surface"]["supplemental_documents"]
        .as_array()
        .expect("supplemental_documents should be an array");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["name"].as_str(), Some("planning"));

    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");
    assert!(system_instruction.contains("# Skill: planning"));
    assert!(!system_instruction.contains("Review code changes."));

    assert_eq!(bundle["execution_policy"]["effort"].as_str(), Some("high"));
    assert_eq!(
        bundle["execution_policy"]["approval"].as_str(),
        Some("auto")
    );
    assert_eq!(
        bundle["execution_policy"]["sandbox"].as_str(),
        Some("workspace-write")
    );
    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("gpt-5"));
    assert!(bundle["routing"]["harness"].is_string());
    assert!(bundle["routing"]["selection_kind"].is_string());
    assert!(bundle["routing"]["match_evidence"].is_string());
    assert!(bundle["routing"]["harness_model"].is_string());
}

#[test]
fn build_launch_bundle_uses_installed_harness_default_when_no_model_available() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["codex"]);
    let agent_content = r#"---
name: reviewer
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model_token"].as_str(), Some(""));
    assert_eq!(bundle["routing"]["model"].as_str(), Some(""));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(bundle["routing"]["harness_model"].as_str(), Some(""));
    assert_eq!(
        bundle["routing"]["harness_model_source"].as_str(),
        Some("passthrough")
    );
    assert_eq!(bundle["provenance"]["model_source"].as_str(), Some("unset"));
}

#[test]
fn build_launch_bundle_ad_hoc_without_model_uses_installed_harness_default() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude"]);
    let project = temp.child("plain-project");
    project.create_dir_all().unwrap();

    let mut cmd = mars();
    configure_assert_cmd(&mut cmd, temp.path(), &server.url(API_PATH));
    cmd.current_dir(project.path())
        .env("PATH", replace_path_with(&bin_dir));
    cmd.args(["build", "launch-bundle"]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert!(bundle["agent"].is_null());
    assert_field_absent_or_null(&bundle, "agent_body");
    assert_eq!(bundle["routing"]["model_token"].as_str(), Some(""));
    assert_eq!(bundle["routing"]["model"].as_str(), Some(""));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(bundle["routing"]["harness_model"].as_str(), Some(""));
    assert_eq!(bundle["provenance"]["model_source"].as_str(), Some("unset"));
}

#[test]
fn build_launch_bundle_resolves_model_alias_from_consumer_config() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["codex"]);
    let agent_content = r#"---
name: reviewer
model: bundlealias
---
Review code changes."#;

    let extra_toml = r#"[models.bundlealias]
model = "openai/gpt-5"
harness = "codex"
default_effort = "high"
autocompact = 24000
autocompact_pct = 70"#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        bundle["routing"]["model_token"].as_str(),
        Some("bundlealias")
    );
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(bundle["execution_policy"]["effort"].as_str(), Some("high"));
    assert_eq!(
        bundle["execution_policy"]["autocompact"].as_u64(),
        Some(24000)
    );
    assert_eq!(
        bundle["execution_policy"]["autocompact_pct"].as_u64(),
        Some(70)
    );
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("alias")
    );
}

#[test]
fn build_launch_bundle_round_trips_through_schema_reader() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
skills: [planning]
append-instructions: Follow the house style.
network: allowlist
network-allow: [docs.example]
network-deny: [blocked.example]
tools:
  Bash: allow
  Edit: deny
  Write: allow
  Agent: ask
  CustomTool: allow
  ApplyPatch: deny
  "bash(:*)": ask
  mcp(plugin:context7:context7): allow
---
Review code changes."#;
    let skills = [
        (
            "planning",
            "---\nname: planning\ndescription: Plan tasks\n---\nUse this skill to plan.",
        ),
        (
            "helper",
            "---\nname: helper\ndescription: Help tasks\n---\nUse this skill to help.",
        ),
    ];
    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &skills, "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "opencode",
        "--skill",
        "missing_skill",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    // The deprecated name raises a notice, which the printer adds as `diagnostics`.
    cmd.env("MARS_CONFIG_DIR", temp.path().join("renamed"));
    let output = cmd.assert().success().get_output().clone();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let original: Value = serde_json::from_str(&stdout).unwrap();
    assert!(original["diagnostics"].is_array());

    let bundle = mars_schema::launch_bundle::read(&stdout).expect("bundle should read");
    assert_eq!(
        bundle.version,
        mars_schema::launch_bundle::LAUNCH_BUNDLE_VERSION
    );
    assert_eq!(serde_json::to_value(&bundle).unwrap(), original);

    let mut with_extra = original.clone();
    with_extra["future_field"] = serde_json::json!({"note": "ignored"});
    let reread = mars_schema::launch_bundle::read(&with_extra.to_string()).unwrap();
    assert_eq!(serde_json::to_value(&reread).unwrap(), original);
}

#[test]
fn launch_bundle_reader_refuses_another_version_before_reading_fields() {
    let error = mars_schema::launch_bundle::read(r#"{"version": 6}"#).unwrap_err();
    assert!(matches!(
        error,
        mars_schema::launch_bundle::LaunchBundleError::UnsupportedVersion {
            found: 6,
            supported: 5,
        }
    ));
    assert_eq!(
        error.to_string(),
        "unsupported launch bundle version 6; this reader supports version 5"
    );
}
