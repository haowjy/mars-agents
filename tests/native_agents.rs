mod common;

use assert_fs::TempDir;
use assert_fs::prelude::*;

use common::*;

const CODER: &str = r#"---
name: coder
description: Writes code
harness: claude
model: claude-opus-4-6
---
# Coder
"#;

const LEAD: &str = r#"---
name: lead
description: Leads
mode: primary
harness: claude
model: claude-opus-4-6
---
# Lead
"#;

const TARGETS: &str = "[settings]\ntargets = [\".claude\", \".codex\", \".agy\"]\n";

/// A project with a subagent (`coder`) and a primary (`lead`), both routed to Claude.
fn project(dir: &TempDir, settings: &str, local: Option<&str>) -> assert_fs::fixture::ChildPath {
    let source = create_source(dir, "src", &[("coder", CODER), ("lead", LEAD)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "{settings}\n[dependencies.src]\npath = \"{}\"\n",
            portable_path(&source)
        ))
        .unwrap();
    if let Some(local) = local {
        project.child("mars.local.toml").write_str(local).unwrap();
    }
    project
}

/// Syncs with `env` set (and the Meridian variables otherwise unset); returns stderr.
fn sync(project: &assert_fs::fixture::ChildPath, env: &[(&str, &str)]) -> String {
    let mut cmd = mars();
    cmd.args(["sync", "--root", project.path().to_str().unwrap()])
        .env_remove("MERIDIAN_MANAGED")
        .env_remove("MERIDIAN_DELIVERS_AGENTS");
    for (key, value) in env {
        cmd.env(key, value);
    }
    let output = cmd.assert().success().get_output().clone();
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn has(project: &assert_fs::fixture::ChildPath, path: &str) -> bool {
    project.child(path).path().exists()
}

#[test]
fn explicit_harnesses_apply_outside_meridian() {
    let dir = TempDir::new().unwrap();
    let project = project(
        &dir,
        &format!("{TARGETS}\n[settings.native_agents]\nharnesses = [\"claude\"]\n"),
        None,
    );
    sync(&project, &[]);

    // Outside Meridian `every_agent` defaults to true: primaries too.
    assert!(has(&project, ".claude/agents/coder.md"));
    assert!(has(&project, ".claude/agents/lead.md"));
    assert!(!has(&project, ".codex/agents/coder.toml"));
    // Agy needs its agents whatever `harnesses` says.
    assert!(has(&project, ".agy/agents/coder.md"));
    assert!(has(&project, ".agy/agents/lead.md"));
}

#[test]
fn every_agent_merges_from_the_local_file_under_meridian() {
    let dir = TempDir::new().unwrap();
    let project = project(
        &dir,
        &format!("{TARGETS}\n[settings.native-agents]\nharnesses = [\"claude\"]\n"),
        None,
    );
    sync(&project, &[("MERIDIAN_MANAGED", "1")]);
    assert!(has(&project, ".claude/agents/coder.md"));
    assert!(
        !has(&project, ".claude/agents/lead.md"),
        "a selective copy skips primaries"
    );
    assert!(has(&project, ".agy/agents/lead.md"));

    project
        .child("mars.local.toml")
        .write_str("[settings.native_agents]\nevery_agent = true\n")
        .unwrap();
    sync(&project, &[("MERIDIAN_MANAGED", "1")]);
    assert!(
        has(&project, ".claude/agents/lead.md"),
        "every_agent from mars.local.toml keeps mars.toml's harnesses"
    );
    assert!(!has(&project, ".codex/agents/lead.toml"));
}

#[test]
fn delivered_agy_follows_harnesses() {
    let dir = TempDir::new().unwrap();
    let project = project(
        &dir,
        &format!("{TARGETS}\n[settings.native_agents]\nharnesses = [\"claude\"]\n"),
        None,
    );
    sync(
        &project,
        &[
            ("MERIDIAN_MANAGED", "1"),
            ("MERIDIAN_DELIVERS_AGENTS", "agy"),
        ],
    );
    assert!(has(&project, ".claude/agents/coder.md"));
    assert!(!has(&project, ".agy/agents/coder.md"));
}

#[test]
fn old_keys_are_ignored_when_any_file_sets_the_new_table() {
    let dir = TempDir::new().unwrap();
    let project = project(
        &dir,
        &format!("{TARGETS}agent_emission = \"always\"\n"),
        Some("[settings.native_agents]\nharnesses = [\"claude\"]\n"),
    );
    let stderr = sync(&project, &[("MERIDIAN_MANAGED", "1")]);
    assert!(
        stderr.contains(
            "settings.agent_emission is deprecated (removed in Mars 0.53) and ignored because \
             [settings.native_agents] is set"
        ),
        "{stderr}"
    );
    assert!(has(&project, ".claude/agents/coder.md"));
    assert!(!has(&project, ".claude/agents/lead.md"));
    assert!(!has(&project, ".codex/agents/coder.toml"));
}

#[test]
fn old_keys_merge_across_files_then_convert() {
    let dir = TempDir::new().unwrap();
    let project = project(
        &dir,
        &format!("{TARGETS}agent_emission = \"never\"\n"),
        Some("[settings.meridian.agent_copy]\nharnesses = [\"claude\"]\n"),
    );
    let stderr = sync(&project, &[]);
    assert!(
        stderr.contains(
            "settings.agent_emission and mars.local.toml: settings.meridian.agent_copy are \
             deprecated and will be removed in Mars 0.53; replace them with \
             [settings.native_agents] harnesses = [\"claude\"] and every_agent = false."
        ),
        "{stderr}"
    );
    assert!(has(&project, ".claude/agents/coder.md"));
    assert!(!has(&project, ".claude/agents/lead.md"));
    assert!(!has(&project, ".codex/agents/coder.toml"));
    assert!(has(&project, ".agy/agents/lead.md"));
}
