use assert_fs::TempDir;
use serde_json::Value;

use super::common::{install_fake_harnesses, replace_path_with, setup_bundle_project};
use crate::test_common::{API_PATH, mars_cmd};

#[test]
fn inherited_execution_fields_rank_below_profile_and_above_settings_and_config_effort() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
approval: confirm
model-policies:
  - match: {model: gpt-5}
    override: {effort: high}
---
Review code changes."#;
    let extra_toml = r#"[[settings.model-policies]]
match = {model = "claude-opus-4-6"}
override = {sandbox = "workspace-write"}"#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    // Non-matching model: profile approval wins; inherited effort beats --config-effort;
    // inherited sandbox beats [[settings.model-policies]].
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-model",
        "claude-opus-4-6",
        "--inherited-effort",
        "medium",
        "--config-effort",
        "low",
        "--inherited-approval",
        "never",
        "--inherited-sandbox",
        "read-only",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("claude-opus-4-6"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("inherited")
    );
    assert_eq!(
        bundle["execution_policy"]["effort"].as_str(),
        Some("medium")
    );
    assert_eq!(
        bundle["provenance"]["effort_source"].as_str(),
        Some("inherited")
    );
    assert_eq!(
        bundle["execution_policy"]["approval"].as_str(),
        Some("confirm")
    );
    assert_eq!(
        bundle["provenance"]["approval_source"].as_str(),
        Some("profile")
    );
    assert_eq!(
        bundle["execution_policy"]["sandbox"].as_str(),
        Some("read-only")
    );
    assert_eq!(
        bundle["provenance"]["sandbox_source"].as_str(),
        Some("inherited")
    );

    // Matching profile model-policy beats inherited effort.
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-model",
        "gpt-5",
        "--inherited-effort",
        "medium",
        "--config-effort",
        "low",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["execution_policy"]["effort"].as_str(), Some("high"));
    assert_eq!(
        bundle["provenance"]["effort_source"].as_str(),
        Some("profile-model-policy")
    );
}

#[test]
fn inherited_model_loses_to_profile_default_and_wins_over_settings_default() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);

    // Profile declares its own model: --inherited-model is ignored.
    let agent_with_model = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;
    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source-a", agent_with_model, &[], "");
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-model",
        "gpt-5",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("claude-opus-4-6"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("profile")
    );

    // Profile has no model; [settings] default_model is set: --inherited-model wins.
    let temp2 = TempDir::new().unwrap();
    let bin_dir2 = install_fake_harnesses(temp2.path(), &["claude", "codex"]);
    let agent_no_model = r#"---
name: reviewer
---
Review code changes."#;
    let extra_toml = r#"[settings]
default_model = "claude-opus-4-6""#;
    let (server2, project_root2) =
        setup_bundle_project(&temp2, "bundle-source-b", agent_no_model, &[], extra_toml);
    let mut cmd = mars_cmd(&project_root2, temp2.path(), &server2.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-model",
        "gpt-5",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir2));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("inherited")
    );
}

#[test]
fn inherited_model_respects_agent_harness_and_falls_back_with_warning() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
harness: codex
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    // Claude-only inherited model must not hijack harness: codex onto claude, and must not fail.
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-model",
        "claude-opus-4-6",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some(""));
    assert_eq!(
        bundle["provenance"]["model_fallback_applied"].as_str(),
        Some("true")
    );
    assert_eq!(
        bundle["provenance"]["model_fallback_from"].as_str(),
        Some("claude-opus-4-6")
    );
    let warnings = bundle["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| {
            let text = w.as_str().unwrap_or("");
            text.contains("skipped inherited model `claude-opus-4-6`")
                && text.contains("the agent's `harness: codex` can't run it")
        }),
        "expected cross-harness inherited fallback warning, got: {warnings:?}"
    );

    // With the agent's harness out of reach, its own models route elsewhere, and so does the
    // inherited one.
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--exclude-harness",
        "codex",
        "--inherited-model",
        "claude-opus-4-6",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some("claude-opus-4-6"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("inherited")
    );

    // Codex-compatible inherited model succeeds on codex without fallback.
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-model",
        "gpt-5",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("inherited")
    );
    assert_eq!(
        bundle["provenance"]["harness_source"].as_str(),
        Some("profile")
    );
    assert_eq!(
        bundle["provenance"]["model_fallback_applied"].as_str(),
        Some("false")
    );
}

#[test]
fn inherited_model_participates_in_cross_family_lab_check() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
cross-family: [lab]
model-policies:
  - match: {model: gpt-5}
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    // Spawner is Anthropic (claude-opus-4-6); inherited claude-opus-4-6 is same lab,
    // so cross-family: [lab] prefers the OpenAI backup (gpt-5).
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--spawner-model",
        "claude-opus-4-6",
        "--inherited-model",
        "claude-opus-4-6",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["provenance"]["model_fallback_applied"].as_str(),
        Some("true")
    );
    assert_eq!(
        bundle["provenance"]["model_fallback_reason"].as_str(),
        Some("cross_family_lab")
    );
}

#[test]
fn inherited_harness_does_not_hijack_profile_model_and_unknown_inherited_model_falls_back() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "opencode"]);
    let agent_with_model = r#"---
name: reviewer
model: claude-opus-4-6
---
Review code changes."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_with_model, &[], "");

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-harness",
        "opencode",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("claude-opus-4-6"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));

    // Unknown inherited model on an agent without a default falls back instead of failing.
    let temp2 = TempDir::new().unwrap();
    let bin_dir2 = install_fake_harnesses(temp2.path(), &["claude"]);
    let agent_no_model = r#"---
name: reviewer
---
Review code changes."#;
    let (server2, project_root2) =
        setup_bundle_project(&temp2, "bundle-source-b", agent_no_model, &[], "");
    let mut cmd = mars_cmd(&project_root2, temp2.path(), &server2.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-model",
        "nonexistent-alias-xyz",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir2));
    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(bundle["routing"]["model"].as_str(), Some(""));
    let warnings = bundle["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| {
            w.as_str()
                .unwrap_or("")
                .contains("skipped inherited model `nonexistent-alias-xyz`")
        }),
        "expected skipped inherited model warning, got: {warnings:?}"
    );
}

#[test]
fn above_profile_inherited_settings_outrank_profile_and_overlay_and_lose_to_cli() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
harness: claude
model: claude-opus-4-6
effort: low
approval: confirm
sandbox: read-only
---
Write code."#;
    let extra_toml = r#"[agents.reviewer]
effort = "medium"
approval = "auto"
sandbox = "workspace-write"
"#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], extra_toml);

    // Without any --inherited-* flags, --inherited-rank above-profile produces the exact same
    // launch as the default (no inherited flags).
    let mut base_cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    base_cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);
    base_cmd.env("PATH", replace_path_with(&bin_dir));
    let base_bundle: Value =
        serde_json::from_slice(&base_cmd.assert().success().get_output().stdout).unwrap();

    let mut noop_cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    noop_cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-rank",
        "above-profile",
    ]);
    noop_cmd.env("PATH", replace_path_with(&bin_dir));
    let noop_bundle: Value =
        serde_json::from_slice(&noop_cmd.assert().success().get_output().stdout).unwrap();
    assert_eq!(base_bundle["routing"], noop_bundle["routing"]);
    assert_eq!(
        base_bundle["execution_policy"],
        noop_bundle["execution_policy"]
    );
    assert_eq!(base_bundle["provenance"], noop_bundle["provenance"]);

    // With --inherited-rank above-profile, inherited model (even on another harness than the
    // profile's `harness: claude`) and inherited effort/approval/sandbox beat profile & overlay.
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-rank",
        "above-profile",
        "--inherited-model",
        "gpt-5",
        "--inherited-effort",
        "high",
        "--inherited-approval",
        "never",
        "--inherited-sandbox",
        "danger-full-access",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));
    let bundle: Value =
        serde_json::from_slice(&cmd.assert().success().get_output().stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("gpt-5"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("codex"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("inherited")
    );
    assert_eq!(bundle["execution_policy"]["effort"].as_str(), Some("high"));
    assert_eq!(
        bundle["provenance"]["effort_source"].as_str(),
        Some("inherited")
    );
    assert_eq!(
        bundle["execution_policy"]["approval"].as_str(),
        Some("never")
    );
    assert_eq!(
        bundle["provenance"]["approval_source"].as_str(),
        Some("inherited")
    );
    assert_eq!(
        bundle["execution_policy"]["sandbox"].as_str(),
        Some("danger-full-access")
    );
    assert_eq!(
        bundle["provenance"]["sandbox_source"].as_str(),
        Some("inherited")
    );

    // Explicit CLI flags still beat above-profile inherited settings.
    let mut cli_cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cli_cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-rank",
        "above-profile",
        "--inherited-model",
        "gpt-5",
        "--inherited-harness",
        "codex",
        "--inherited-effort",
        "high",
        "--model",
        "claude-opus-4-6",
        "--effort",
        "low",
    ]);
    cli_cmd.env("PATH", replace_path_with(&bin_dir));
    let cli_bundle: Value =
        serde_json::from_slice(&cli_cmd.assert().success().get_output().stdout).unwrap();
    assert_eq!(
        cli_bundle["routing"]["model"].as_str(),
        Some("claude-opus-4-6")
    );
    assert_eq!(cli_bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(
        cli_bundle["provenance"]["model_source"].as_str(),
        Some("cli")
    );
    assert_eq!(
        cli_bundle["execution_policy"]["effort"].as_str(),
        Some("low")
    );
    assert_eq!(
        cli_bundle["provenance"]["effort_source"].as_str(),
        Some("cli")
    );
}

#[test]
fn above_profile_unrunnable_inherited_model_or_harness_skips_with_warning() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
---
Write code."#;

    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    // 1. Unknown alias under above-profile skips with warning and falls back to profile default.
    let mut unknown_cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    unknown_cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-rank",
        "above-profile",
        "--inherited-model",
        "box-b-only-alias",
    ]);
    unknown_cmd.env("PATH", replace_path_with(&bin_dir));
    let bundle: Value =
        serde_json::from_slice(&unknown_cmd.assert().success().get_output().stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("claude-opus-4-6"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("profile")
    );
    assert_eq!(
        bundle["provenance"]["model_fallback_from"].as_str(),
        Some("box-b-only-alias")
    );
    let warnings = bundle["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| {
            w.as_str()
                .unwrap_or("")
                .contains("skipped inherited model `box-b-only-alias`")
        }),
        "expected skipped inherited model warning, got: {warnings:?}"
    );

    // 2. Excluded harness for inherited model (same mechanism as spawn --from agy, #1351):
    //    skips inherited model with warning and falls back to profile default on claude.
    let mut excluded_cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    excluded_cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-rank",
        "above-profile",
        "--inherited-model",
        "gpt-5",
        "--exclude-harness",
        "codex",
    ]);
    excluded_cmd.env("PATH", replace_path_with(&bin_dir));
    let bundle: Value =
        serde_json::from_slice(&excluded_cmd.assert().success().get_output().stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("claude-opus-4-6"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    assert_eq!(
        bundle["provenance"]["model_source"].as_str(),
        Some("profile")
    );
    let warnings = bundle["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| {
            w.as_str()
                .unwrap_or("")
                .contains("skipped inherited model `gpt-5`")
        }),
        "expected skipped inherited model warning, got: {warnings:?}"
    );

    // 3. Unavailable harness (not installed on PATH) for inherited model and inherited harness:
    //    skips instead of failing.
    let claude_only_bin =
        install_fake_harnesses(temp.path().join("claude-only").as_path(), &["claude"]);
    let mut unavail_cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    unavail_cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--inherited-rank",
        "above-profile",
        "--inherited-model",
        "gpt-5",
        "--inherited-harness",
        "codex",
    ]);
    unavail_cmd.env("PATH", replace_path_with(&claude_only_bin));
    let bundle: Value =
        serde_json::from_slice(&unavail_cmd.assert().success().get_output().stdout).unwrap();
    assert_eq!(bundle["routing"]["model"].as_str(), Some("claude-opus-4-6"));
    assert_eq!(bundle["routing"]["harness"].as_str(), Some("claude"));
    let warnings = bundle["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| {
            w.as_str()
                .unwrap_or("")
                .contains("skipped inherited model `gpt-5`")
        }),
        "expected skipped inherited model warning, got: {warnings:?}"
    );
}

#[test]
fn unrunnable_inherited_harness_falls_back_to_the_agents_harness_with_a_warning() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex", "opencode"]);
    let agent_content = r#"---
name: reviewer
harness: opencode
model: gpt-5
---
Write code."#;
    let (server, project_root) =
        setup_bundle_project(&temp, "bundle-source", agent_content, &[], "");

    // An inherited harness that is not installed, can't run the model, or is excluded gives way
    // to the agent's own `harness: opencode`, not to the configured harness order.
    for (inherited, extra, why) in [
        ("pi", None, "pi isn't installed"),
        ("claude", None, "claude doesn't offer the model"),
        (
            "codex",
            Some("codex"),
            "`codex` is excluded (--exclude-harness)",
        ),
    ] {
        let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
        cmd.args([
            "build",
            "launch-bundle",
            "--agent",
            "reviewer",
            "--inherited-rank",
            "above-profile",
            "--inherited-harness",
            inherited,
        ]);
        if let Some(excluded) = extra {
            cmd.args(["--exclude-harness", excluded]);
        }
        cmd.env("PATH", replace_path_with(&bin_dir));
        let bundle: Value =
            serde_json::from_slice(&cmd.assert().success().get_output().stdout).unwrap();
        assert_eq!(bundle["routing"]["harness"].as_str(), Some("opencode"));
        assert_eq!(
            bundle["provenance"]["harness_source"].as_str(),
            Some("profile")
        );
        let expected =
            format!("skipped inherited harness `{inherited}`: {why}; fell back to `opencode`");
        assert!(
            bundle["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str() == Some(expected.as_str())),
            "expected `{expected}`, got: {}",
            bundle["warnings"]
        );
    }
}
