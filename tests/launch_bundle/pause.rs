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

/// A synced project with fake harnesses; `user` is the user's config, `local` `mars.local.toml`.
struct Project {
    temp: TempDir,
    server: httpmock::MockServer,
    root: std::path::PathBuf,
    bin_dir: std::path::PathBuf,
}

impl Project {
    fn new(settings: &str, agent: &str, user: &str, local: &str) -> Self {
        let temp = TempDir::new().unwrap();
        let bin_dir = install_fake_harnesses(&temp, &["claude", "codex", "pi"]);
        let config = format!(
            "[settings]\n{settings}\n\n[models.codexish]\nmodel = \"gpt-5\"\nprovider = \"openai\"\nharness = \"codex\"\n\n[models.agyish]\nmodel = \"gpt-5\"\nprovider = \"openai\"\nharness = \"agy\"\n\n[models.autoopenai]\nprovider = \"openai\"\nmatch = [\"gpt-5\"]\n\n[models.kimiy]\nprovider = \"kimi\"\nmatch = [\"kimi\"]\n\n[models.nowhere]\nmatch = [\"zzz\"]\n"
        );
        let home = temp.path().join("mars-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), user).unwrap();
        // The local file is read by the first sync too, as it is by every later command.
        let (server, root) = setup_bundle_project_with_local(&temp, agent, &config, local);
        Self {
            temp,
            server,
            root,
            bin_dir,
        }
    }

    /// Syncs as Meridian does, which writes a native copy only where a spawn runs the agent.
    fn sync_as_meridian(&self) {
        let mut cmd = mars_cmd(&self.root, self.temp.path(), &self.server.url(API_PATH));
        cmd.arg("sync").env("MERIDIAN_MANAGED", "1");
        cmd.env("PATH", replace_path_with(&self.bin_dir));
        cmd.assert().success();
    }

    fn mars(&self, args: &[&str]) -> Value {
        let mut cmd = mars_cmd(&self.root, self.temp.path(), &self.server.url(API_PATH));
        cmd.args(args);
        cmd.env("PATH", replace_path_with(&self.bin_dir));
        let output = cmd.assert().success().get_output().clone();
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn setup_bundle_project_with_local(
    temp: &TempDir,
    agent: &str,
    config: &str,
    local: &str,
) -> (httpmock::MockServer, std::path::PathBuf) {
    let root = temp.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("mars.local.toml"), local).unwrap();
    setup_bundle_project(temp, "bundle-source", agent, &[], config)
}

fn bundle(settings: &str, agent: &str, extra_args: &[&str]) -> Value {
    let project = Project::new(settings, agent, "", "");
    let mut args = vec!["build", "launch-bundle", "--agent", "reviewer"];
    args.extend(extra_args);
    project.mars(&args)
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

#[test]
fn a_pattern_alias_that_matches_nothing_is_no_pause_unless_catalog_providers_is_set() {
    let agent = "---\nname: reviewer\nmodels: [kimiy, claude-opus-4-6]\n---\nReview changes.";
    for settings in ["", "harness_order = [\"claude\", \"pi\"]"] {
        let bundle = bundle(settings, agent, &[]);
        let report = &bundle["routing"]["route_trace"];
        assert!(report.get("limits").is_none(), "{settings}: {report}");
        assert!(report["model_attempts"][0].get("passed_over").is_none());
    }
}

#[test]
fn a_pattern_alias_that_matches_nothing_anywhere_has_its_own_reason_once_catalog_providers_is_set()
{
    let agent = "---\nname: reviewer\nmodels: [nowhere, claude-opus-4-6]\n---\nReview changes.";
    let project = Project::new("catalog_providers = [\"anthropic\"]", agent, "", "");
    let show = project.mars(&["agents", "show", "reviewer", "--json"]);
    let row = &show["models"][0];
    assert_eq!(row["runs"], false);
    assert_eq!(row["reason"]["code"], "no_catalog_match");
    assert_eq!(show["selected"]["model"], "claude-opus-4-6");
}

#[test]
fn a_project_list_that_cancels_the_users_pause_is_reported_with_what_it_replaced() {
    let agent = "---\nname: reviewer\nmodels: [codexish]\n---\nReview changes.";
    let project = Project::new(
        "",
        agent,
        "[settings]\nharness_order = [\"claude\", \"pi\"]\n",
        "[settings]\nharness_order = [\"codex\", \"claude\"]\n",
    );
    let bundle = project.mars(&["build", "launch-bundle", "--agent", "reviewer"]);
    assert_eq!(bundle["routing"]["harness"], "codex");
    let list = &bundle["routing"]["route_trace"]["limits"]["harness_order"];
    assert!(list["file"].as_str().unwrap().ends_with("mars.local.toml"));
    assert!(list["replaces"].as_str().unwrap().ends_with("config.toml"));
}

#[test]
fn agents_show_keeps_why_an_entry_was_passed_over_even_when_pass_two_ran_it() {
    let project = Project::new("harness_order = [\"claude\"]", AGENT, "", "");
    let show = project.mars(&["agents", "show", "reviewer", "--json"]);
    let rows = show["models"].as_array().unwrap();
    assert_eq!(rows[0]["runs"], false);
    assert_eq!(rows[0]["reason"]["code"], "passed_over");
    assert_eq!(rows[0]["reason"]["passed_over"]["outside"], "codex");
    assert_eq!(rows[1]["runs"], true);

    let all_outside = "---\nname: reviewer\nmodels: [codexish]\n---\nReview changes.";
    let project = Project::new("harness_order = [\"claude\"]", all_outside, "", "");
    let show = project.mars(&["agents", "show", "reviewer", "--json"]);
    let row = &show["models"][0];
    assert_eq!(row["runs"], true);
    assert_eq!(row["reason"]["code"], "passed_over");
}

/// An entry on a harness Meridian never launches gets a row like any other, so the entries after
/// it keep their place in the report.
#[test]
fn an_entry_pinned_to_agy_keeps_the_report_and_views_whole_under_harness_order() {
    let agent = "---\nname: reviewer\nmodels: [agyish, claude-opus-4-6]\n---\nReview changes.";
    let project = Project::new("harness_order = [\"claude\", \"pi\"]", agent, "", "");
    let bundle = project.mars(&["build", "launch-bundle", "--agent", "reviewer"]);
    assert_eq!(bundle["routing"]["model_token"], "claude-opus-4-6");
    let attempts = bundle["routing"]["route_trace"]["model_attempts"]
        .as_array()
        .unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["model_token"], "agyish");
    assert_eq!(attempts[1]["model_token"], "claude-opus-4-6");

    let show = project.mars(&["agents", "show", "reviewer", "--json"]);
    assert_eq!(show["models"][0]["runs"], false);
    assert_eq!(show["models"][0]["reason"]["code"], "not_launched");
    assert_eq!(show["selected"]["model"], "claude-opus-4-6");

    let list = project.mars(&["agents", "list", "--json"]);
    assert_eq!(list["agents"][0]["default"]["model"], "claude-opus-4-6");
}

#[test]
fn a_native_copy_is_what_a_spawn_runs_under_a_pause() {
    let project = Project::new(
        "targets = [\".claude\", \".codex\"]\nharness_order = [\"claude\"]\n\n[settings.meridian.agent_copy]\nharnesses = [\"claude\", \"codex\"]",
        AGENT,
        "",
        "",
    );
    project.sync_as_meridian();
    let copy = std::fs::read_to_string(project.root.join(".claude/agents/reviewer.md")).unwrap();
    assert!(copy.contains("model: claude-opus-4-6"), "{copy}");
    // The default (codex) is passed over, so a spawn runs the claude backup: no codex copy.
    assert!(!project.root.join(".codex/agents/reviewer.toml").exists());
}

#[test]
fn a_pattern_alias_only_pass_two_resolves_gets_its_native_copy() {
    let agent = "---\nname: reviewer\nmodels: [autoopenai]\n---\nReview changes.";
    let project = Project::new(
        "targets = [\".codex\"]\ncatalog_providers = [\"anthropic\"]\n\n[settings.meridian.agent_copy]\nharnesses = [\"codex\"]",
        agent,
        "",
        "",
    );
    project.sync_as_meridian();
    let copy = std::fs::read_to_string(project.root.join(".codex/agents/reviewer.toml")).unwrap();
    assert!(copy.contains("gpt-5"), "{copy}");
}

#[test]
fn sync_and_the_model_views_say_what_catalog_providers_leaves_out() {
    let project = Project::new("catalog_providers = [\"anthropic\"]", AGENT, "", "");
    let mut cmd = mars_cmd(
        &project.root,
        project.temp.path(),
        &project.server.url(API_PATH),
    );
    cmd.arg("sync");
    let output = cmd.assert().success().get_output().clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("model alias `codexish` is on openai, which catalog_providers"),
        "{stderr}"
    );

    let mut cmd = mars_cmd(
        &project.root,
        project.temp.path(),
        &project.server.url(API_PATH),
    );
    cmd.args(["models", "aliases"]);
    let output = cmd.assert().success().get_output().clone();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("aliases left out: their provider is outside catalog_providers"),
        "{stdout}"
    );
}

#[test]
fn a_model_that_changes_harness_under_a_pause_says_so() {
    let agent = "---\nname: reviewer\nmodel: gpt-5\n---\nReview changes.";
    let project = Project::new("harness_order = [\"claude\", \"pi\"]", agent, "", "");
    // The paused harness is broken or out of quota: the launch must not run it to say so.
    let calls = project.temp.path().join("codex-calls");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let codex = project.bin_dir.join("codex");
        std::fs::write(
            &codex,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 0\n", calls.display()),
        )
        .unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let bundle = project.mars(&["build", "launch-bundle", "--agent", "reviewer"]);
    assert!(
        !calls.exists(),
        "{}",
        std::fs::read_to_string(&calls).unwrap_or_default()
    );
    assert_eq!(bundle["routing"]["harness"], "pi");
    let warnings = bundle["warnings"].to_string();
    assert!(
        warnings.contains("`gpt-5`: codex is outside harness_order")
            && warnings.contains("running it on `pi`"),
        "{warnings}"
    );

    let show = project.mars(&["agents", "show", "reviewer", "--json"]);
    assert_eq!(show["selected"]["harness"], "pi");
    assert!(
        show["selected"]["harness_moved"]
            .as_str()
            .unwrap()
            .contains("codex is outside harness_order"),
        "{show}"
    );
}

#[test]
fn a_model_outside_catalog_providers_whose_harness_is_excluded_names_the_exclusion() {
    let project = Project::new("catalog_providers = [\"openai\"]", AGENT, "", "");
    let mut cmd = mars_cmd(
        &project.root,
        project.temp.path(),
        &project.server.url(API_PATH),
    );
    cmd.args([
        "build",
        "launch-bundle",
        "--model",
        "claude-opus-4-6",
        "--exclude-harness",
        "claude",
        "--exclude-harness",
        "pi",
    ])
    .env("PATH", replace_path_with(&project.bin_dir));
    let output = cmd.assert().failure().get_output().clone();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr
            .contains("exhausted for `claude-opus-4-6`; `claude` is excluded (--exclude-harness)"),
        "{stderr}"
    );
    assert!(!stderr.contains("no alias or model named"), "{stderr}");
}

#[test]
fn a_model_asked_for_outside_the_lists_says_it_runs_because_it_was_asked_for() {
    let project = Project::new("harness_order = [\"claude\"]", AGENT, "", "");
    let bundle = project.mars(&[
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--model",
        "codexish",
    ]);
    let warnings = bundle["warnings"].to_string();
    assert!(
        warnings.contains("`codexish`: codex is outside harness_order")
            && warnings.contains("running it because it was asked for"),
        "{warnings}"
    );
}

#[test]
fn models_resolve_says_when_the_lists_leave_the_route_out() {
    let project = Project::new("harness_order = [\"claude\", \"pi\"]", AGENT, "", "");
    let resolved = project.mars(&["models", "resolve", "codexish", "--json"]);
    let outside = resolved["outside_lists"].as_str().unwrap();
    assert!(
        outside.contains("codex is outside harness_order") && outside.contains("asked for"),
        "{outside}"
    );
}

#[test]
fn pass_two_does_not_repeat_the_first_entrys_warnings() {
    let agent = "---\nname: reviewer\nmodels: [\"gpt-5\"]\n---\nReview changes.";
    let project = Project::new(
        "harness_order = [\"claude\"]\n\n[models.\"gpt-5\"]\nmatch = [\"zzz\"]\nharness = \"codex\"",
        agent,
        "",
        "",
    );
    let bundle = project.mars(&["build", "launch-bundle", "--agent", "reviewer"]);
    let unresolved = bundle["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|warning| warning.as_str().unwrap().contains("did not resolve"))
        .count();
    assert_eq!(unresolved, 1, "{}", bundle["warnings"]);
}
