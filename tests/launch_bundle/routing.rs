use super::common::{selected_attempt, setup_bundle_project};
use crate::test_common::{API_PATH, fresh_fetched_at, mars_cmd, write_cache};
use assert_fs::TempDir;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn build_launch_bundle_cli_model_does_not_override_harness_precedence() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
harness: claude
---
Review code changes."#;

    let extra_toml = r#"[models.bundlealias]
model = "openai/gpt-5"
harness = "codex""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "bundlealias",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        bundle["routing"]["model_token"].as_str(),
        Some("bundlealias")
    );
    assert_eq!(bundle["routing"]["model"].as_str(), Some("openai/gpt-5"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
}

#[test]
fn build_launch_bundle_cli_model_override_uses_provider_harness_before_profile_harness() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
harness: claude
---
Review code changes."#;

    let extra_toml = r#"[models.openai_alias]
model = "gpt-5""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "openai_alias",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        bundle["routing"]["model_token"].as_str(),
        Some("openai_alias")
    );
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex")
    );
}

#[test]
fn build_launch_bundle_uses_provider_harness_for_openai_model_when_alias_has_no_harness() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
model: openai_alias
---
Review code changes."#;

    let extra_toml = r#"[models.openai_alias]
model = "gpt-5""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(bundle["routing"]["harness_model"].as_str(), Some("gpt-5"));
    assert_eq!(
        bundle["routing"]["harness_model_source"].as_str(),
        Some("provider-match")
    );
    assert_eq!(
        bundle["routing"]["harness_model_confidence"].as_str(),
        Some("likely")
    );
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex")
    );
}

#[test]
fn build_launch_bundle_uses_alias_provider_when_auto_resolve_misses_model_cache() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex", "pi"]);
    let agent_content = r#"---
name: reviewer
model: openai_alias
---
Review code changes."#;

    let extra_toml = r#"[models.openai_alias]
provider = "openai"
match = ["definitely-not-a-cached-openai-model-*"]"#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(stderr.contains("model fallback candidates exhausted for `openai_alias`"));
}

#[test]
fn build_launch_bundle_default_harness_cannot_bypass_installation() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &[]);
    let agent_content = r#"---
name: reviewer
model: unknown-model-token
---
Review code changes."#;

    let extra_toml = r#"[settings]
default_harness = "pi""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("model fallback candidates exhausted"),
        "{stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "no launch bundle may be fabricated"
    );
}

#[test]
fn build_launch_bundle_cli_direct_model_id_prefers_provider_harness_over_profile() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
harness: claude
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "gpt-5",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("gpt-5"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(bundle["provenance"]["model_source"].as_str(), Some("cli"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
}

#[test]
fn build_launch_bundle_uses_settings_default_model_when_profile_and_cli_missing() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
---
Review code changes."#;

    let extra_toml = r#"[settings]
default_model = "gpt-5""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("gpt-5"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("project")
    );
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
}

#[test]
fn build_launch_bundle_cli_model_override_beats_settings_default_model() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
---
Review code changes."#;

    let extra_toml = r#"[settings]
default_model = "gpt-5.4-mini""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "gpt-5",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("gpt-5"));
    assert_eq!(bundle["provenance"]["model_source"].as_str(), Some("cli"));
}

#[test]
fn build_launch_bundle_profile_model_beats_settings_default_model() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let extra_toml = r#"[settings]
default_model = "gpt-5.4-mini""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        bundle["routing"]["model_token"].as_str(),
        Some("claude-opus-4-6")
    );
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("profile")
    );
}

#[test]
fn build_launch_bundle_invalid_settings_default_harness_warns_and_falls_back_to_default() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let extra_toml = r#"[settings]
default_harness = "invalid-harness""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex")
    );
    let warnings = bundle["warnings"]
        .as_array()
        .expect("warnings should be an array");
    assert!(warnings.iter().any(|warning| {
        warning
            .as_str()
            .unwrap_or_default()
            .contains("settings.default_harness")
    }));
}

#[test]
fn build_launch_bundle_uses_settings_harness_order_before_default_harness() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["pi", "opencode", "codex"]
default_harness = "claude""#;
    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs(),
        json!({
            "providers": { "openai": true },
            "model_slugs": ["openai/gpt-5"],
            "provider_probe_success": true,
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("opencode"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["harness_order_position"].as_str(),
        Some("1")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("pi,opencode,codex")
    );
    assert!(bundle["routing"]["route_trace"].is_object());
    assert_eq!(
        selected_attempt(&bundle)["harness"].as_str(),
        Some("opencode")
    );
    let assessments = selected_attempt(&bundle)["assessments"]
        .as_array()
        .expect("route_trace.assessments should be array");
    let opencode_assessment = assessments
        .iter()
        .find(|assessment| assessment["harness"].as_str() == Some("opencode"))
        .expect("opencode assessment should exist");
    assert_eq!(
        opencode_assessment["chosen_slug"].as_str(),
        Some("openai/gpt-5")
    );
}

#[test]
fn build_launch_bundle_local_settings_harness_order_overrides_project_order() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi", "codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["pi", "codex"]"#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);
    fs::write(
        project_root.join("mars.local.toml"),
        r#"[settings]
harness_order = ["codex", "pi"]"#,
    )
    .expect("failed to write mars.local.toml");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["harness_order_position"].as_str(),
        Some("0")
    );
    let candidates_tried = bundle["provenance"]["candidates_tried"]
        .as_str()
        .expect("candidates_tried provenance should be present");
    assert!(
        candidates_tried.starts_with("codex"),
        "local harness_order should try codex first, got {candidates_tried}"
    );
}

#[test]
fn build_launch_bundle_fails_when_local_settings_cannot_parse() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");
    fs::write(
        project_root.join("mars.local.toml"),
        "[settings]\nharness_order = 1\n",
    )
    .expect("failed to write invalid mars.local.toml");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).expect("stderr should be utf-8");
    assert!(
        stderr.contains("parse error"),
        "expected parse error for invalid local settings, stderr:\n{stderr}"
    );
}

#[test]
fn build_launch_bundle_rejects_legacy_lock_missing_dependency_alias_authority() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");
    fs::write(
        project_root.join("mars.lock"),
        r#"version = 3

[dependencies.base]
url = "https://github.com/org/base.git"
version = "v1.0.0"
commit = "abc123"
"#,
    )
    .expect("failed to write legacy lock fixture");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).expect("stderr should be utf-8");
    assert!(
        stderr.contains("missing `dependency_model_aliases`"),
        "expected missing dependency alias authority error, stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("mars repair`") || stderr.contains("mars sync`"),
        "expected repair/sync remediation hint, stderr:\n{stderr}"
    );
}

#[test]
fn build_launch_bundle_provider_order_prefers_configured_provider_over_first_seen_slug() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses_with_custom_opencode_models(
        &temp,
        &["opencode"],
        &["openrouter/gpt-5.4-mini", "openai/gpt-5.4-mini"],
    );
    let agent_content = r#"---
name: reviewer
model: gptmini
---
Review code changes."#;

    let extra_toml = r#"[settings]
provider_order = ["openai"]

[models.gptmini]
model = "gpt-5.4-mini""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("opencode"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("openai/gpt-5.4-mini")
    );

    let assessments = selected_attempt(&bundle)["assessments"]
        .as_array()
        .expect("route_trace.assessments should be array");
    let opencode_assessment = assessments
        .iter()
        .find(|assessment| assessment["harness"].as_str() == Some("opencode"))
        .expect("opencode assessment should exist");
    let candidate_slugs = opencode_assessment["candidate_slugs"]
        .as_array()
        .expect("candidate_slugs should be array");
    assert!(
        candidate_slugs
            .iter()
            .any(|slug| slug.as_str() == Some("openrouter/gpt-5.4-mini"))
    );
    assert!(
        candidate_slugs
            .iter()
            .any(|slug| slug.as_str() == Some("openai/gpt-5.4-mini"))
    );
    assert_eq!(
        opencode_assessment["chosen_slug"].as_str(),
        Some("openai/gpt-5.4-mini")
    );
}

#[test]
fn build_launch_bundle_nested_slug_model_id_does_not_flatten_into_bare_match() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: gptmini
---
Review code changes."#;

    let extra_toml = r#"[models.gptmini]
model = "gpt-5.4-mini""#;

    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs(),
        json!({
            "model_slugs": [
                "openrouter/openai/gpt-5.4-mini",
                "openai/gpt-5.4-mini"
            ],
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("opencode"));
    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("openai/gpt-5.4-mini")
    );

    let assessments = selected_attempt(&bundle)["assessments"]
        .as_array()
        .expect("route_trace.assessments should be array");
    let opencode_assessment = assessments
        .iter()
        .find(|assessment| assessment["harness"].as_str() == Some("opencode"))
        .expect("opencode assessment should exist");
    let candidate_slugs = opencode_assessment["candidate_slugs"]
        .as_array()
        .expect("candidate_slugs should be array");
    assert!(
        !candidate_slugs
            .iter()
            .any(|slug| slug.as_str() == Some("openrouter/openai/gpt-5.4-mini")),
        "nested slug model id should not match bare gpt-5.4-mini"
    );
    assert_eq!(
        opencode_assessment["chosen_slug"].as_str(),
        Some("openai/gpt-5.4-mini")
    );
}

#[test]
fn build_launch_bundle_cli_harness_override_beats_settings_harness_order() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi", "opencode", "codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["pi", "opencode"]"#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "codex",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(bundle["provenance"]["harness_source"].as_str(), Some("cli"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        selected_attempt(&bundle)["selection_kind"].as_str(),
        Some("fixed")
    );
    assert_eq!(
        selected_attempt(&bundle)["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("codex")
    );
    assert!(bundle["provenance"]["harness_order_position"].is_null());

    let warnings = bundle["warnings"]
        .as_array()
        .expect("warnings should be an array");
    assert!(!warnings.iter().any(|warning| {
        warning
            .as_str()
            .unwrap_or_default()
            .contains("settings.harness_order is set but none")
    }));
}

#[test]
fn build_launch_bundle_profile_harness_outside_harness_order_runs_in_pass_two() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude", "codex", "opencode"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
harness: claude
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["codex", "opencode"]"#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("profile")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        selected_attempt(&bundle)["selection_kind"].as_str(),
        Some("auto")
    );
    assert_eq!(
        selected_attempt(&bundle)["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        selected_attempt(&bundle)["candidates_tried"],
        json!(["claude"])
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude")
    );
    assert!(bundle["provenance"]["harness_order_position"].is_null());
    // `claude` is not in `harness_order`: the only entry is passed over, then runs with no limit.
    let report = &bundle["routing"]["route_trace"];
    assert_eq!(report["limits"]["pass"], 2);
    assert_eq!(
        report["model_attempts"][0]["passed_over"]["outside"],
        "claude"
    );
}

#[test]
fn build_launch_bundle_unavailable_profile_harness_retains_unverified_route() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex", "opencode"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
harness: claude
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_OFFLINE", "1");

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["model"], "claude-opus-4-6");
    assert_eq!(bundle["routing"]["harness"], "opencode");
    let assessments = selected_attempt(&bundle)["assessments"].as_array().unwrap();
    let selected = assessments
        .iter()
        .find(|a| a["harness"] == "opencode")
        .unwrap();
    assert_eq!(selected["verdict"], "unverified");
}

#[test]
fn build_launch_bundle_without_installed_harnesses_fails() {
    let temp = TempDir::new().unwrap();
    let bin_dir = temp.path().join("empty-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
harness: claude
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("model fallback candidates exhausted"),
        "{stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "no launch bundle may be fabricated"
    );
}

#[test]
fn build_launch_bundle_unavailable_cli_harness_errors_without_pivoting() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex", "opencode"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "claude",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(stderr.contains("cli harness `claude` is not on PATH"));
    assert!(stderr.contains("Skip: claude isn't installed"));
    assert!(
        !stderr.contains("pivoting via model-policies"),
        "explicit CLI harness must not auto-pivot: {stderr}"
    );
}

#[test]
fn build_launch_bundle_cli_harness_rejects_profile_model_without_clearing() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs(),
        json!({
            "providers": { "openai": true },
            "model_slugs": ["openai/gpt-5"],
            "provider_probe_success": true,
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "opencode",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("model fallback candidates exhausted"),
        "{stderr}"
    );
    assert!(stderr.contains("no_model_match"), "{stderr}");
    assert!(
        output.stdout.is_empty(),
        "no default-model launch may be fabricated"
    );
}

#[test]
fn build_launch_bundle_alias_harness_outside_harness_order_runs_in_pass_two() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi", "opencode", "codex"]);
    let agent_content = r#"---
name: reviewer
model: bundlealias
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["pi", "opencode"]

[models.bundlealias]
model = "gpt-5"
harness = "codex""#;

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
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("alias")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        selected_attempt(&bundle)["selection_kind"].as_str(),
        Some("auto")
    );
    assert_eq!(
        selected_attempt(&bundle)["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        selected_attempt(&bundle)["candidates_tried"],
        json!(["codex"])
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("codex")
    );
    assert!(bundle["provenance"]["harness_order_position"].is_null());
    let report = &bundle["routing"]["route_trace"];
    assert_eq!(report["limits"]["pass"], 2);
    assert_eq!(
        report["model_attempts"][0]["passed_over"]["outside"],
        "codex"
    );
}

#[test]
fn build_launch_bundle_cli_model_checks_profile_preference_before_settings_order() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude", "opencode"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
harness: claude
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["pi", "opencode"]"#;
    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs(),
        json!({
            "providers": { "openai": true },
            "model_slugs": ["openai/gpt-5"],
            "provider_probe_success": true,
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "gpt-5",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("opencode"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["harness_order_position"].as_str(),
        Some("1")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,pi,opencode,codex")
    );
}

#[test]
fn build_launch_bundle_all_invalid_harness_order_warns_and_falls_through_to_default_harness() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["bad-one", "bad-two"]
default_harness = "pi""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config")
    );

    let warnings = bundle["warnings"]
        .as_array()
        .expect("warnings should be an array");
    assert!(warnings.iter().any(|warning| {
        let message = warning.as_str().unwrap_or_default();
        message.contains("settings.harness_order contains unrecognized harness")
            && message.contains("bad-one")
    }));
    assert!(warnings.iter().any(|warning| {
        let message = warning.as_str().unwrap_or_default();
        message.contains("settings.harness_order contains unrecognized harness")
            && message.contains("bad-two")
    }));
    assert!(
        !warnings
            .iter()
            .any(|warning| { warning.as_str().unwrap_or_default().contains("none of [") })
    );
}

#[test]
fn build_launch_bundle_harness_order_can_use_remaining_permitted_harness() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["pi", "opencode"]
default_harness = "claude""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    let assessments = selected_attempt(&bundle)["assessments"].as_array().unwrap();
    for harness in ["pi", "opencode", "claude"] {
        let rejected = assessments
            .iter()
            .find(|assessment| assessment["harness"] == harness)
            .unwrap();
        assert_eq!(rejected["skip_reason"], "not_installed");
    }
    assert_eq!(assessments.last().unwrap()["harness"], "codex");
}

#[test]
fn build_launch_bundle_resolves_harness_model_from_cached_opencode_probe() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;
    let extra_toml = r#"[models.gpt55]
model = "gpt-5.5""#;

    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs(),
        json!({
            "providers": { "openai": true },
            "model_slugs": ["openai/gpt-5.5", "openai/gpt-5"],
            "provider_probe_success": true,
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "gpt55",
        "--harness",
        "opencode",
    ]);
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5.5"));
    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("openai/gpt-5.5")
    );
    assert_eq!(
        bundle["routing"]["harness_model_source"].as_str(),
        Some("cached-probe")
    );
    assert_eq!(
        bundle["routing"]["harness_model_confidence"].as_str(),
        Some("confirmed")
    );
}

#[test]
fn build_launch_bundle_openai_falls_back_to_pi_when_codex_missing() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex,pi")
    );
}

#[test]
fn build_launch_bundle_openai_falls_back_to_pi_when_codex_auth_fails() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses_with_auth_failures(&temp, &["codex", "pi"], &["codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex,pi")
    );
}

#[test]
fn build_launch_bundle_anthropic_falls_back_to_pi_when_claude_auth_fails() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses_with_auth_failures(&temp, &["claude", "pi"], &["claude"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex,pi")
    );
}

#[test]
fn build_launch_bundle_google_model_prefers_pi_and_never_gemini_harness() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi", "gemini"]);
    let agent_content = r#"---
name: reviewer
model: gemini-2.5-pro
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_ne!(bundle["routing"]["harness"].as_str(), Some("gemini"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex,pi")
    );
}

#[test]
fn build_launch_bundle_builtin_gemini_model_alias_resolves_to_google_model_and_pi_harness() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi", "gemini"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");
    write_cache(
        &project_root,
        vec![json!({
            "id": "gemini-2.5-pro",
            "provider": "Google",
            "release_date": "2026-01-01"
        })],
        &fresh_fetched_at(),
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "gemini",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("gemini"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gemini-2.5-pro"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_ne!(bundle["routing"]["harness"].as_str(), Some("gemini"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("constrained")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex,pi")
    );
}

#[test]
fn build_launch_bundle_openai_falls_back_to_opencode_with_cached_capability_evidence() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5.4-mini
---
Review code changes."#;

    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs(),
        json!({
            "providers": { "openai": true },
            "model_slugs": ["openai/gpt-5.4-mini"],
            "provider_probe_success": true,
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("opencode"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex,pi,opencode")
    );
}

#[test]
fn build_launch_bundle_prefers_pi_over_opencode_even_with_positive_opencode_cache() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi", "opencode"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5.4-mini
---
Review code changes."#;

    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs(),
        json!({
            "providers": { "openai": true },
            "model_slugs": ["openai/gpt-5.4-mini"],
            "provider_probe_success": true,
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("claude,codex,pi")
    );
    let selected = selected_attempt(&bundle)["assessments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|assessment| assessment["harness"] == bundle["routing"]["harness"])
        .unwrap();
    assert_eq!(selected["verdict"], "eligible", "{selected}");
}

#[test]
fn build_launch_bundle_no_refresh_uses_stale_probe_without_spawning_refresh() {
    let temp = TempDir::new().unwrap();
    let marker_path = temp.path().join("refresh-probe-spawned");
    let bin_dir = install_opencode_probe_harness(&temp, "openai/gpt-5.5", Some(&marker_path));
    let agent_content = r#"---
name: reviewer
model: gpt-5.4-mini
---
Review code changes."#;

    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs().saturating_sub(120),
        json!({
            "providers": { "openai": true },
            "model_slugs": ["openai/gpt-5.4-mini"],
            "provider_probe_success": true,
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--no-refresh-models",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("opencode"));
    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("openai/gpt-5.4-mini")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert!(
        !marker_path.exists(),
        "--no-refresh-models should not spawn __refresh-probe or run the harness probe"
    );
}

#[test]
fn build_launch_bundle_refresh_models_sync_probe_updates_stale_routing() {
    let temp = TempDir::new().unwrap();
    let marker_path = temp.path().join("sync-probe-ran");
    let bin_dir = install_opencode_probe_harness(&temp, "openai/gpt-5.5", Some(&marker_path));
    let agent_content = r#"---
name: reviewer
model: gpt-5.5
---
Review code changes."#;

    let cache_root = temp.path().join("mars-cache");
    write_opencode_probe_cache(
        &cache_root,
        now_unix_secs().saturating_sub(120),
        json!({
            "providers": { "openai": true },
            "model_slugs": ["openai/gpt-5.4-mini"],
            "provider_probe_success": true,
            "model_probe_success": true,
            "error": null
        }),
    );

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--refresh-models",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("opencode"));
    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("openai/gpt-5.5")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert!(
        marker_path.exists(),
        "--refresh-models should run the stale probe refresh synchronously"
    );
}

#[test]
fn build_launch_bundle_unknown_model_without_passthrough_harness_errors() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: third-party-model-123
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(stderr.contains("model fallback candidates exhausted for `third-party-model-123`"));
}

#[test]
fn build_launch_bundle_settings_harness_order_runs_gate_checks_before_selection() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses_with_custom_opencode_models(
        &temp,
        &["opencode", "pi"],
        &["anthropic/claude-opus-4-7"],
    );
    let agent_content = r#"---
name: reviewer
model: gpt-5.4-mini
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = ["opencode", "pi"]"#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config-order")
    );
    assert_eq!(
        bundle["provenance"]["harness_order_position"].as_str(),
        Some("1")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["candidates_tried"].as_str(),
        Some("opencode,pi")
    );
}

#[test]
fn build_launch_bundle_link_constraints_block_unrelated_default_fallbacks() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let extra_toml = r#"[settings]
targets = [".claude"]
default_harness = "pi""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_ne!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("default")
    );
    let warnings = bundle["warnings"]
        .as_array()
        .expect("warnings should be an array");
    assert!(warnings.iter().any(|warning| {
        warning
            .as_str()
            .unwrap_or_default()
            .contains("settings.default_harness is excluded by known linked harness constraints")
    }));
}

#[test]
fn build_launch_bundle_model_policy_fallback_uses_linked_harness() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agent_content = r#"---
name: reviewer
model: gpt55
model-policies:
  - match:
      alias: gpt55
  - match:
      alias: sonnet
---
Review code changes."#;

    let extra_toml = r#"[settings]
targets = [".claude"]

[models.gpt55]
model = "gpt-5"

[models.sonnet]
model = "claude-opus-4-6""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("sonnet"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some("claude-opus-4-6"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(
        bundle["provenance"]["model_fallback_applied"].as_str(),
        Some("true")
    );
    assert_eq!(
        bundle["provenance"]["model_fallback_from"].as_str(),
        Some("gpt55")
    );
    assert_eq!(
        bundle["provenance"]["model_fallback_to"].as_str(),
        Some("sonnet")
    );
    let warnings = bundle["warnings"]
        .as_array()
        .expect("warnings should be an array");
    assert!(warnings.iter().any(|warning| {
        warning
            .as_str()
            .unwrap_or_default()
            .contains("fell back to `sonnet` on `claude`")
    }));
}

#[test]
fn build_launch_bundle_model_policy_fallback_walks_chain() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agent_content = r#"---
name: reviewer
model: gpt55
model-policies:
  - match:
      alias: gpt55
  - match:
      alias: gptmini
  - match:
      alias: sonnet
---
Review code changes."#;

    let extra_toml = r#"[settings]
targets = [".claude"]

[models.gpt55]
model = "gpt-5"

[models.gptmini]
model = "gpt-5.4-mini"

[models.sonnet]
model = "claude-opus-4-6""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("sonnet"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(
        bundle["provenance"]["model_fallback_to"].as_str(),
        Some("sonnet")
    );
}

#[test]
fn build_launch_bundle_model_policy_fallback_exhaustion_errors() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agent_content = r#"---
name: reviewer
model: gpt55
model-policies:
  - match:
      alias: gpt55
  - match:
      alias: gptmini
---
Review code changes."#;

    let extra_toml = r#"[settings]
targets = [".claude"]

[models.gpt55]
model = "gpt-5"

[models.gptmini]
model = "gpt-5.4-mini""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(stderr.contains("model fallback candidates exhausted for `gpt55`"));
    assert!(stderr.contains("Model: gpt55 ("), "{stderr}");
    assert!(stderr.find("Model: gpt55 (").unwrap() < stderr.find("gptmini (").unwrap());
}

#[test]
fn build_launch_bundle_model_policy_fallback_skips_no_fallback_rules() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agent_content = r#"---
name: reviewer
model: gpt55
model-policies:
  - match:
      alias: gpt55
  - match:
      alias: gptmini
    no-fallback: true
  - match:
      alias: sonnet
---
Review code changes."#;

    let extra_toml = r#"[settings]
targets = [".claude"]

[models.gpt55]
model = "gpt-5"

[models.gptmini]
model = "gpt-5.4-mini"

[models.sonnet]
model = "claude-opus-4-6""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        bundle["provenance"]["model_fallback_to"].as_str(),
        Some("sonnet")
    );
    assert_ne!(
        bundle["provenance"]["model_fallback_to"].as_str(),
        Some("gptmini")
    );
}

#[test]
fn build_launch_bundle_skips_a_backup_that_names_an_alias_with_no_model() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agent_content = r#"---
name: reviewer
models: [gpt55, ghost, sonnet]
---
Review code changes."#;

    let extra_toml = r#"[settings]
targets = [".claude"]

[models.gpt55]
model = "gpt-5"

[models.ghost]
note = "routes nowhere"

[models.sonnet]
model = "claude-opus-4-6""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        bundle["provenance"]["model_fallback_to"].as_str(),
        Some("sonnet")
    );

    // Asked for by name, the same alias is an error that says why.
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "ghost",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().failure().get_output().clone();
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("alias `ghost` has no model"), "{text}");
}

#[test]
fn build_launch_bundle_cli_model_override_does_not_apply_model_policy_fallback() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["claude"]);
    let agent_content = r#"---
name: reviewer
model: sonnet
model-policies:
  - match:
      alias: gpt55
  - match:
      alias: sonnet
---
Review code changes."#;

    let extra_toml = r#"[settings]
targets = [".claude"]

[models.gpt55]
model = "gpt-5"

[models.sonnet]
model = "claude-opus-4-6""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "gpt55",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(stderr.contains("model fallback candidates exhausted for `gpt55`"));
    assert!(!stderr.contains("fell back to `sonnet`"));
}

#[test]
fn build_launch_bundle_settings_default_harness_accepts_case_insensitive_name() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
---
Review code changes."#;

    let extra_toml = r#"[settings]
harness_order = []
default_harness = "Pi""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("config")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
    assert_eq!(
        bundle["provenance"]["match_evidence"].as_str(),
        Some("confirmed")
    );
}

#[test]
fn build_launch_bundle_synthesizes_opencode_model_when_cache_missing() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: gpt5
---
Review code changes."#;
    let extra_toml = r#"[models.gpt5]
model = "gpt-5""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "opencode",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("openai/gpt-5")
    );
    assert_eq!(
        bundle["routing"]["harness_model_source"].as_str(),
        Some("cached-probe")
    );
    assert_eq!(
        bundle["routing"]["harness_model_confidence"].as_str(),
        Some("confirmed")
    );

    let warnings = bundle["warnings"]
        .as_array()
        .expect("warnings should be an array");
    assert!(
        warnings.is_empty(),
        "explicit harness passthrough path is intentional and should stay quiet: {warnings:?}"
    );
}

#[test]
fn build_launch_bundle_pi_harness_resolves_qualified_harness_model() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "gpt-5.4-mini",
        "--harness",
        "pi",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("pi"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5.4-mini"));
    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("openai-codex/gpt-5.4-mini")
    );
    assert_eq!(
        bundle["routing"]["harness_model_source"].as_str(),
        Some("cached-probe")
    );
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("confirmed")
    );
}

#[test]
fn build_launch_bundle_pi_harness_preserves_qualified_model_token() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "openai-codex/gpt-5.4-mini",
        "--harness",
        "pi",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5.4-mini"));
    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("openai-codex/gpt-5.4-mini")
    );
    assert_eq!(
        bundle["routing"]["harness_model_source"].as_str(),
        Some("cached-probe")
    );
}

#[test]
fn build_launch_bundle_explicit_unknown_harness_model_path_rejects_without_clearing() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["opencode"]);
    let agent_content = r#"---
name: reviewer
model: unknown-model-token
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "opencode",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("model fallback candidates exhausted"),
        "{stderr}"
    );
    assert!(stderr.contains("no_model_match"), "{stderr}");
    assert!(
        output.stdout.is_empty(),
        "no default-model launch may be fabricated"
    );
}

#[test]
fn build_launch_bundle_alias_fixed_native_harness_rejects_mismatched_provider_constraint() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
model: badnative
---
Review code changes."#;

    let extra_toml = r#"[models.badnative]
model = "gpt-5"
provider = "anthropic"
harness = "codex""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().failure().code(2).get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("model fallback candidates exhausted"));
    assert!(stderr.contains("can't serve the provider the model needs"));
    assert!(output.stdout.is_empty());
}

#[test]
fn build_launch_bundle_alias_fixed_native_harness_accepts_provider_variant_and_marks_provider_match()
 {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
model: openai_variant
---
Review code changes."#;

    let extra_toml = r#"[models.openai_variant]
model = "gpt-5"
provider = "openai-codex"
harness = "codex""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["routing"]["match_evidence"].as_str(),
        Some("constrained")
    );
    assert_eq!(bundle["routing"]["harness_model"].as_str(), Some("gpt-5"));
    assert_eq!(
        bundle["routing"]["harness_model_source"].as_str(),
        Some("provider-match")
    );
    assert_eq!(
        bundle["routing"]["harness_model_confidence"].as_str(),
        Some("likely")
    );
}

#[test]
fn build_launch_bundle_overlay_model_overrides_profile_model() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let extra_toml = r#"[models.gpt55]
model = "gpt-5"
harness = "codex"

[agents.reviewer]
model = "gpt55""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("gpt55"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("overlay")
    );
}

#[test]
fn build_launch_bundle_local_overlay_merges_with_base_field_by_field() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["codex", "pi"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let extra_toml = r#"[models.gpt55]
model = "gpt-5"
harness = "codex"

[models.gptmini]
model = "gpt-5.4-mini"
harness = "pi"

[agents.reviewer]
model = "gpt55"
harness = "codex"
effort = "high""#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);
    fs::write(
        project_root.join("mars.local.toml"),
        r#"[agents.reviewer]
model = "gptmini""#,
    )
    .unwrap();

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    // The local block sets only `model`: the project's `harness` and `effort` still apply.
    assert_eq!(bundle["routing"]["model_token"].as_str(), Some("gptmini"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("overlay")
    );
    assert_eq!(selected_attempt(&bundle)["candidates_tried"][0], "codex");
    assert_eq!(bundle["execution_policy"]["effort"].as_str(), Some("high"));
}

#[test]
fn overlay_pi_preference_stops_before_native_auth() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["pi", "codex"]);
    let agent_content = "---\nname: reviewer\nmodel: gpt-5\n---\nReview code changes.";
    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");
    fs::write(
        project_root.join("mars.local.toml"),
        "[agents.reviewer]\nharness = \"pi\"\n",
    )
    .unwrap();

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["harness"], "pi");
    assert_eq!(bundle["provenance"]["harness_source"], "overlay");
    assert_eq!(selected_attempt(&bundle)["candidates_tried"], json!(["pi"]));
    assert_eq!(
        selected_attempt(&bundle)["assessments"][0]["verdict"],
        "eligible"
    );
}

#[test]
fn preferred_opencode_primary_beats_eligible_backup_model() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses_with_custom_opencode_models(
        &temp,
        &["opencode", "codex"],
        &["openai/gpt-5.4-mini"],
    );
    let agent_content = r#"---
name: reviewer
model: gptmini
harness: opencode
model-policies:
  - match:
      alias: gptmini
  - match:
      alias: gpt55
---
Review code changes."#;
    let extra_toml = r#"[models.gptmini]
model = "gpt-5.4-mini"
provider = "openai"

[models.gpt55]
model = "gpt-5"
provider = "openai""#;
    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["model_token"], "gptmini");
    assert_eq!(bundle["routing"]["harness"], "opencode");
    assert_eq!(bundle["provenance"]["harness_source"], "profile");
    assert_eq!(
        selected_attempt(&bundle)["assessments"][0]["reason"],
        "auth_unchecked"
    );
    assert_eq!(
        bundle["routing"]["route_trace"]["model_attempts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

fn install_fake_harnesses(temp: &TempDir, harnesses: &[&str]) -> PathBuf {
    let bin_dir = temp.path().join("harness-bin");
    fs::create_dir_all(&bin_dir).unwrap();

    for harness in harnesses {
        #[cfg(windows)]
        {
            let script = if *harness == "pi" {
                "@echo off\r\nif \"%~1\"==\"--version\" (\r\n  echo pi 0.0.0-test\r\n  exit /b 0\r\n)\r\nif \"%~1\"==\"--help\" (\r\n  echo --mode rpc --model --append-system-prompt --session --fork --session-dir PI_CODING_AGENT_SESSION_DIR --no-extensions --no-skills --no-context-files --no-prompt-templates -e\r\n  exit /b 0\r\n)\r\nif \"%~1\"==\"--list-models\" (\r\n  echo openai-codex gpt-5.4-mini\r\n  echo openai-codex gpt-5.5\r\n  echo openai gpt-5\r\n  echo openai gpt-5.4-mini\r\n  echo openai gpt-5.5\r\n  echo anthropic claude-opus-4-6\r\n  echo anthropic claude-opus-4-7\r\n  echo google gemini-2.5-pro\r\n  exit /b 0\r\n)\r\nexit /b 0\r\n"
            } else if *harness == "opencode" {
                "@echo off\r\nif \"%~1\"==\"models\" (\r\n  echo openai/gpt-5\r\n  echo openai/gpt-5.4-mini\r\n  echo openai/gpt-5.5\r\n  echo anthropic/claude-opus-4-6\r\n  echo anthropic/claude-opus-4-7\r\n  echo google/gemini-2.5-pro\r\n  exit /b 0\r\n)\r\nexit /b 0\r\n"
            } else {
                "@echo off\r\nexit /b 0\r\n"
            };
            fs::write(bin_dir.join(format!("{harness}.bat")), script).unwrap();
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = bin_dir.join(harness);
            let script = if *harness == "pi" {
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"pi 0.0.0-test\"\n  exit 0\nfi\nif [ \"$1\" = \"--help\" ]; then\n  echo \"--mode rpc --model --append-system-prompt --session --fork --session-dir PI_CODING_AGENT_SESSION_DIR --no-extensions --no-skills --no-context-files --no-prompt-templates -e\"\n  exit 0\nfi\nif [ \"$1\" = \"--list-models\" ]; then\n  printf '%s\\n' \\\n    'openai-codex gpt-5.4-mini' \\\n    'openai-codex gpt-5.5' \\\n    'openai gpt-5' \\\n    'openai gpt-5.4-mini' \\\n    'openai gpt-5.5' \\\n    'anthropic claude-opus-4-6' \\\n    'anthropic claude-opus-4-7' \\\n    'google gemini-2.5-pro'\n  exit 0\nfi\nexit 0\n"
            } else if *harness == "opencode" {
                "#!/bin/sh\nif [ \"$1\" = \"models\" ]; then\n  printf '%s\\n' \\\n    'openai/gpt-5' \\\n    'openai/gpt-5.4-mini' \\\n    'openai/gpt-5.5' \\\n    'anthropic/claude-opus-4-6' \\\n    'anthropic/claude-opus-4-7' \\\n    'google/gemini-2.5-pro'\n  exit 0\nfi\nexit 0\n"
            } else {
                "#!/bin/sh\nexit 0\n"
            };
            fs::write(&path, script).unwrap();
            let mut perms = fs::metadata(&path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).unwrap();
        }
    }

    bin_dir
}

fn install_fake_harnesses_with_auth_failures(
    temp: &TempDir,
    harnesses: &[&str],
    auth_failures: &[&str],
) -> PathBuf {
    let bin_dir = temp.path().join("harness-bin-auth");
    fs::create_dir_all(&bin_dir).unwrap();

    for harness in harnesses {
        let fail_auth = auth_failures.contains(harness);
        #[cfg(windows)]
        {
            let script = if *harness == "pi" {
                "@echo off\r\nif \"%~1\"==\"--version\" (\r\n  echo pi 0.0.0-test\r\n  exit /b 0\r\n)\r\nif \"%~1\"==\"--help\" (\r\n  echo --mode rpc --model --append-system-prompt --session --fork --session-dir PI_CODING_AGENT_SESSION_DIR --no-extensions --no-skills --no-context-files --no-prompt-templates -e\r\n  exit /b 0\r\n)\r\nif \"%~1\"==\"--list-models\" (\r\n  echo openai-codex gpt-5.4-mini\r\n  echo openai-codex gpt-5.5\r\n  echo openai gpt-5\r\n  echo openai gpt-5.4-mini\r\n  echo openai gpt-5.5\r\n  echo anthropic claude-opus-4-6\r\n  echo anthropic claude-opus-4-7\r\n  echo google gemini-2.5-pro\r\n  exit /b 0\r\n)\r\nexit /b 0\r\n"
            } else if *harness == "opencode" {
                "@echo off\r\nif \"%~1\"==\"models\" (\r\n  echo openai/gpt-5\r\n  echo openai/gpt-5.4-mini\r\n  echo openai/gpt-5.5\r\n  echo anthropic/claude-opus-4-6\r\n  echo anthropic/claude-opus-4-7\r\n  echo google/gemini-2.5-pro\r\n  exit /b 0\r\n)\r\nexit /b 0\r\n"
            } else if fail_auth && *harness == "codex" {
                "@echo off\r\nif \"%~1 %~2\"==\"login status\" exit /b 1\r\nexit /b 0\r\n"
            } else if fail_auth && *harness == "claude" {
                "@echo off\r\nif \"%~1 %~2\"==\"auth status\" exit /b 1\r\nexit /b 0\r\n"
            } else {
                "@echo off\r\nexit /b 0\r\n"
            };
            fs::write(bin_dir.join(format!("{harness}.bat")), script).unwrap();
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let script = if *harness == "pi" {
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"pi 0.0.0-test\"\n  exit 0\nfi\nif [ \"$1\" = \"--help\" ]; then\n  echo \"--mode rpc --model --append-system-prompt --session --fork --session-dir PI_CODING_AGENT_SESSION_DIR --no-extensions --no-skills --no-context-files --no-prompt-templates -e\"\n  exit 0\nfi\nif [ \"$1\" = \"--list-models\" ]; then\n  printf '%s\\n' \\\n    'openai-codex gpt-5.4-mini' \\\n    'openai-codex gpt-5.5' \\\n    'openai gpt-5' \\\n    'openai gpt-5.4-mini' \\\n    'openai gpt-5.5' \\\n    'anthropic claude-opus-4-6' \\\n    'anthropic claude-opus-4-7' \\\n    'google gemini-2.5-pro'\n  exit 0\nfi\nexit 0\n"
            } else if *harness == "opencode" {
                "#!/bin/sh\nif [ \"$1\" = \"models\" ]; then\n  printf '%s\\n' \\\n    'openai/gpt-5' \\\n    'openai/gpt-5.4-mini' \\\n    'openai/gpt-5.5' \\\n    'anthropic/claude-opus-4-6' \\\n    'anthropic/claude-opus-4-7' \\\n    'google/gemini-2.5-pro'\n  exit 0\nfi\nexit 0\n"
            } else if fail_auth && *harness == "codex" {
                "#!/bin/sh\nif [ \"$1\" = \"login\" ] && [ \"$2\" = \"status\" ]; then\n  exit 1\nfi\nexit 0\n"
            } else if fail_auth && *harness == "claude" {
                "#!/bin/sh\nif [ \"$1\" = \"auth\" ] && [ \"$2\" = \"status\" ]; then\n  exit 1\nfi\nexit 0\n"
            } else {
                "#!/bin/sh\nexit 0\n"
            };
            let path = bin_dir.join(harness);
            fs::write(&path, script).unwrap();
            let mut perms = fs::metadata(&path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).unwrap();
        }
    }

    bin_dir
}

fn replace_path_with(bin_dir: &Path) -> String {
    bin_dir.to_string_lossy().into_owned()
}

fn install_fake_harnesses_with_custom_opencode_models(
    temp: &TempDir,
    harnesses: &[&str],
    opencode_models: &[&str],
) -> PathBuf {
    let bin_dir = install_fake_harnesses(temp, harnesses);
    if harnesses.contains(&"opencode") {
        write_opencode_models_harness(&bin_dir, opencode_models);
    }
    bin_dir
}

fn write_opencode_models_harness(bin_dir: &Path, model_slugs: &[&str]) {
    #[cfg(windows)]
    {
        let slugs = model_slugs
            .iter()
            .map(|slug| format!("  echo {slug}\r\n"))
            .collect::<String>();
        let script = format!(
            "@echo off\r\nif \"%~1\"==\"models\" (\r\n{slugs}  exit /b 0\r\n)\r\nexit /b 0\r\n"
        );
        fs::write(bin_dir.join("opencode.bat"), script).unwrap();
    }

    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;

        let slugs = model_slugs
            .iter()
            .map(|slug| format!("  printf '%s\\n' '{slug}'\n"))
            .collect::<String>();
        let script =
            format!("#!/bin/sh\nif [ \"$1\" = \"models\" ]; then\n{slugs}  exit 0\nfi\nexit 0\n");
        let path = bin_dir.join("opencode");
        fs::write(&path, script).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms).unwrap();
    }
}

fn install_opencode_probe_harness(
    temp: &TempDir,
    model_slug: &str,
    marker_path: Option<&Path>,
) -> PathBuf {
    let bin_dir = temp.path().join("harness-bin-probe");
    fs::create_dir_all(&bin_dir).unwrap();

    #[cfg(windows)]
    {
        let marker_command = marker_path
            .map(|path| format!("echo ran>\"{}\"\r\n", path.display()))
            .unwrap_or_default();
        let script = format!(
            "@echo off\r\nif \"%~1\"==\"models\" (\r\n  {marker_command}  echo {model_slug}\r\n  exit /b 0\r\n)\r\nexit /b 0\r\n"
        );
        fs::write(bin_dir.join("opencode.bat"), script).unwrap();
    }

    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;

        let marker_command = marker_path
            .map(|path| format!("printf ran > '{}'\n", path.display()))
            .unwrap_or_default();
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"models\" ]; then\n  {marker_command}  printf '%s\\n' '{model_slug}'\n  exit 0\nfi\nexit 0\n"
        );
        let path = bin_dir.join("opencode");
        fs::write(&path, script).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms).unwrap();
    }

    bin_dir
}

fn write_opencode_probe_cache(cache_root: &Path, fetched_at: u64, result: Value) {
    let cache_path = cache_root.join("availability").join("opencode-probe.json");
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let payload = json!({
        "schema_version": 1,
        "fetched_at": fetched_at,
        "last_attempt_at": fetched_at,
        "last_error": null,
        "result": result
    });
    fs::write(cache_path, serde_json::to_vec_pretty(&payload).unwrap()).unwrap();
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

const AGY_SLUGS: [&str; 7] = [
    "gemini-3.8-flash-high",
    "gemini-3.8-flash-medium",
    "gemini-3.8-flash-low",
    "gemini-4-neon-high",
    "gemini-4-argon-high",
    "gemini-pro-orchestrator-neon",
    "gpt-oss-120b-medium",
];

/// Runs `launch-bundle` against a cached `agy` listing, with `agy` and `claude` installed.
fn agy_bundle(agent_content: &str, args: &[&str]) -> (std::process::Output, Value) {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(&temp, &["agy", "claude"]);
    let cache_root = temp.path().join("mars-cache");
    let availability = cache_root.join("availability");
    fs::create_dir_all(&availability).unwrap();
    let now = now_unix_secs();
    fs::write(
        availability.join("agy-probe.json"),
        json!({
            "schema_version": 1,
            "harness": "agy",
            "fetched_at": now,
            "last_attempt_at": now,
            "last_error": null,
            "result": { "slugs": AGY_SLUGS, "model_probe_success": true, "error": null }
        })
        .to_string(),
    )
    .unwrap();
    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[],
        "[settings]\ntargets = [\".claude\", \".agy\"]",
    );
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    cmd.args(args);
    cmd.env("MARS_CACHE_DIR", &cache_root);
    cmd.env("MARS_PROBE_CACHE_TTL_SECS", "60");
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.output().unwrap();
    let bundle = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    (output, bundle)
}

#[test]
fn build_launch_bundle_never_routes_to_agy_without_a_pin() {
    let agent = "---\nname: reviewer\nmodel: gemini-3.8-flash\nharness: agy\n---\nReview.";
    let (output, _) = agy_bundle(agent, &[]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Meridian does not launch agy"), "{stderr}");
}

#[test]
fn build_launch_bundle_effort_outranks_a_tiered_model_only_from_its_own_layer_up() {
    let slug_and_warnings = |agent: &str, args: &[&str]| {
        let mut all = vec!["--harness", "agy"];
        all.extend_from_slice(args);
        let (output, bundle) = agy_bundle(agent, &all);
        assert!(output.status.success(), "{output:?}");
        (
            bundle["routing"]["harness_model"]
                .as_str()
                .unwrap()
                .to_string(),
            bundle["warnings"].to_string(),
        )
    };

    // `-m` names the tier above the profile's effort: the tier wins, and says so.
    let profile_effort = "---\nname: reviewer\neffort: high\n---\nReview.";
    let (slug, warnings) = slug_and_warnings(profile_effort, &["--model", "gemini-3.8-flash-low"]);
    assert_eq!(slug, "gemini-3.8-flash-low");
    assert!(warnings.contains("ignored"), "{warnings}");

    // The same layer names both: the effort overrides the tier.
    let both = "---\nname: reviewer\nmodel: gemini-3.8-flash-low\neffort: high\n---\nReview.";
    let (slug, warnings) = slug_and_warnings(both, &[]);
    assert_eq!(slug, "gemini-3.8-flash-high");
    assert!(warnings.contains("overrides"), "{warnings}");

    // A higher layer (`--effort`) overrides the profile's tiered model.
    let model_only = "---\nname: reviewer\nmodel: gemini-3.8-flash-low\n---\nReview.";
    let (slug, _) = slug_and_warnings(model_only, &["--effort", "high"]);
    assert_eq!(slug, "gemini-3.8-flash-high");
}

#[test]
fn build_launch_bundle_pinned_agy_resolves_effort_into_one_listed_slug() {
    let agent = "---\nname: reviewer\n---\nReview.";
    let routed = |args: &[&str]| {
        let mut all = vec!["--harness", "agy"];
        all.extend_from_slice(args);
        let (output, bundle) = agy_bundle(agent, &all);
        (output.status.success(), bundle)
    };

    let (ok, bundle) = routed(&["--model", "gemini-3.8-flash", "--effort", "high"]);
    assert!(ok);
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("agy"));
    assert_eq!(
        bundle["routing"]["harness_model"].as_str(),
        Some("gemini-3.8-flash-high")
    );
    assert_eq!(bundle["execution_policy"]["effort"].as_str(), Some("high"));

    // A prefix of several families is no listed slug or family.
    let (ok, _) = routed(&["--model", "gemini-4"]);
    assert!(!ok);
    let (ok, _) = routed(&["--model", "gemini-pro-orchestrator"]);
    assert!(!ok);
}

/// The bundle's `native_status` has three values: a pattern agy neither lists in `tools` nor
/// translates to a permission (`$` is not a plain command word) is `unknown` with the reason in
/// `note`, which is what the consumer reports.
#[test]
fn build_launch_bundle_agy_reports_a_patterned_rule_as_unknown_with_a_note() {
    let agent = "---\nname: reviewer\ntools:\n  'bash(rm -rf $HOME)': deny\n---\nReview.";
    let (output, bundle) = agy_bundle(agent, &["--harness", "agy", "--model", "gemini-3.8-flash"]);
    assert!(output.status.success(), "{output:?}");
    let rule = bundle["tools"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| rule["capability"] == "bash")
        .unwrap_or_else(|| panic!("no bash rule in {}", bundle["tools"]));
    assert_eq!(rule["native_status"], "unknown", "{rule}");
    assert!(
        rule["note"].as_str().unwrap().contains("no pattern"),
        "{rule}"
    );
    assert_eq!(rule["native"], json!([]), "{rule}");
}
