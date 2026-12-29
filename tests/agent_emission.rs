mod common;

use assert_fs::TempDir;
use assert_fs::prelude::*;

use common::*;

const CLAUDE_AGENT: &str = r#"---
name: coder
description: Writes code
harness: claude
---
# Coder
You write code.
"#;

fn setup_project(
    dir: &TempDir,
    settings: Option<&str>,
    meridian_managed: Option<&str>,
) -> assert_fs::fixture::ChildPath {
    let source = create_source(dir, "src", &[("coder", CLAUDE_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();

    let settings = settings.unwrap_or("");
    let toml = format!(
        r#"{settings}
[dependencies.src]
path = "{}"
"#,
        source.display().to_string().replace('\\', "/")
    );
    project.child("mars.toml").write_str(&toml).unwrap();

    let mut cmd = offline_mars(project.path());
    cmd.args(["sync", "--root", project.path().to_str().unwrap()]);
    match meridian_managed {
        Some(value) => {
            cmd.env("MERIDIAN_MANAGED", value);
        }
        None => {
            cmd.env_remove("MERIDIAN_MANAGED");
        }
    }
    cmd.assert().success();

    project
}

fn assert_canonical_agent_exists(project: &assert_fs::fixture::ChildPath) {
    assert!(
        project
            .child(".mars")
            .child("agents")
            .child("coder.md")
            .exists(),
        "canonical .mars agent should always be emitted"
    );
}

fn native_agent_path(project: &assert_fs::fixture::ChildPath) -> std::path::PathBuf {
    project
        .child(".claude")
        .child("agents")
        .child("coder.md")
        .path()
        .to_path_buf()
}

fn sync_project(project: &assert_fs::fixture::ChildPath, meridian_managed: Option<&str>) {
    let mut cmd = offline_mars(project.path());
    cmd.args(["sync", "--root", project.path().to_str().unwrap()]);
    match meridian_managed {
        Some(value) => {
            cmd.env("MERIDIAN_MANAGED", value);
        }
        None => {
            cmd.env_remove("MERIDIAN_MANAGED");
        }
    }
    cmd.assert().success();
}

#[test]
fn default_standalone_emits_native_agent() {
    let dir = TempDir::new().unwrap();
    let project = setup_project(&dir, Some("[settings]\ntargets = [\".claude\"]\n"), None);

    assert_canonical_agent_exists(&project);
    assert!(
        native_agent_path(&project).exists(),
        "a standalone sync should emit native harness agent"
    );
}

#[test]
fn default_meridian_managed_suppresses_native_agent() {
    let dir = TempDir::new().unwrap();
    let project = setup_project(
        &dir,
        Some("[settings]\ntargets = [\".claude\"]\n"),
        Some("1"),
    );

    assert_canonical_agent_exists(&project);
    assert!(
        !native_agent_path(&project).exists(),
        "MERIDIAN_MANAGED=1 should suppress native harness agent"
    );
    let lock = mars_agents::lock::load(&mars_agents::layout::Layout::project(project.path()))
        .unwrap()
        .installed;
    assert!(!lock.contains_output(".claude", "agents/coder.md"));
}

#[test]
fn every_agent_meridian_managed_still_emits_native_agent() {
    let dir = TempDir::new().unwrap();
    let project = setup_project(
        &dir,
        Some(
            "[settings]\nnative_agents = { harnesses = [\"claude\"], every_agent = true }\ntargets = [\".claude\"]\n",
        ),
        Some("1"),
    );

    assert_canonical_agent_exists(&project);
    assert!(
        native_agent_path(&project).exists(),
        "every_agent should emit native harness agent even under Meridian"
    );
}

#[test]
fn no_harnesses_suppresses_native_agent() {
    let dir = TempDir::new().unwrap();
    let project = setup_project(
        &dir,
        Some(
            "[settings]\nnative_agents = { harnesses = [], every_agent = false }\ntargets = [\".claude\"]\n",
        ),
        None,
    );

    assert_canonical_agent_exists(&project);
    assert!(
        !native_agent_path(&project).exists(),
        "harnesses = [] should suppress native harness agent"
    );
    let lock = mars_agents::lock::load(&mars_agents::layout::Layout::project(project.path()))
        .unwrap()
        .installed;
    assert!(!lock.contains_output(".claude", "agents/coder.md"));
}

#[test]
fn switching_between_standalone_and_meridian_managed_converges() {
    let dir = TempDir::new().unwrap();
    let project = setup_project(&dir, Some("[settings]\ntargets = [\".claude\"]\n"), None);
    assert!(
        native_agent_path(&project).exists(),
        "standalone sync should emit native harness agent"
    );

    sync_project(&project, Some("1"));
    assert_canonical_agent_exists(&project);
    assert!(
        !native_agent_path(&project).exists(),
        "MERIDIAN_MANAGED sync should remove stale native harness agent"
    );

    sync_project(&project, None);
    assert_canonical_agent_exists(&project);
    assert!(
        native_agent_path(&project).exists(),
        "returning to standalone sync should re-emit native harness agent"
    );
}

#[test]
#[cfg(unix)]
fn failed_native_agent_removal_tombstone_does_not_reclaim_canonical_path() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    struct RestoreDirPerms {
        path: std::path::PathBuf,
    }

    impl Drop for RestoreDirPerms {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o755));
        }
    }

    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("coder", CLAUDE_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".codex\"]\n\n[dependencies.src]\npath = \"{}\"\n",
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, None);

    let native_parent = project.child(".codex/agents");
    let native = native_parent.child("coder.toml");
    native.assert(predicates::path::is_file());
    fs::set_permissions(native_parent.path(), fs::Permissions::from_mode(0o555)).unwrap();
    let _restore_native_parent = RestoreDirPerms {
        path: native_parent.path().to_path_buf(),
    };
    fs::remove_file(source.join("agents/coder.md")).unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .code(3)
        .stderr(predicates::str::contains("could not remove"));

    let lock = mars_agents::lock::load(&mars_agents::layout::Layout::project(project.path()))
        .unwrap()
        .installed;
    assert!(
        lock.contains_output(".codex", "agents/coder.toml"),
        "failed native removal must leave retry authority"
    );
    let retained = lock
        .items
        .values()
        .flat_map(|item| &item.outputs)
        .find(|output| {
            output.target_root == ".codex" && output.dest_path.as_str() == "agents/coder.toml"
        })
        .expect("retry authority record");
    assert!(matches!(
        retained.state,
        mars_agents::lock::OutputState::PendingDeletion
    ));
    assert!(
        !lock.contains_output(".mars", "agents/coder.md"),
        "retry tombstone must not resurrect canonical ownership"
    );

    let canonical = project.child(".mars/agents/coder.md");
    canonical.create_dir_all().unwrap();
    canonical.child("user.txt").write_str("unmanaged").unwrap();
    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .code(3)
        .stderr(predicates::str::contains("could not remove"));
    canonical
        .child("user.txt")
        .assert(predicates::str::contains("unmanaged"));

    fs::set_permissions(native_parent.path(), fs::Permissions::from_mode(0o755)).unwrap();
    sync_project(&project, None);
    native.assert(predicates::path::missing());
    canonical
        .child("user.txt")
        .assert(predicates::str::contains("unmanaged"));
    let lock = mars_agents::lock::load(&mars_agents::layout::Layout::project(project.path()))
        .unwrap()
        .installed;
    assert!(
        !lock.contains_output(".codex", "agents/coder.toml"),
        "successful retry must clear the linked-output tombstone"
    );
}

fn sync_capture(project: &assert_fs::fixture::ChildPath, meridian_managed: Option<&str>) -> String {
    let mut cmd = offline_mars(project.path());
    cmd.args(["sync", "--root", project.path().to_str().unwrap()]);
    match meridian_managed {
        Some(value) => {
            cmd.env("MERIDIAN_MANAGED", value);
        }
        None => {
            cmd.env_remove("MERIDIAN_MANAGED");
        }
    }
    let output = cmd.output().expect("sync runs");
    assert!(output.status.success(), "sync should succeed");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn sync_summary_reports_native_emit_and_prune() {
    let dir = TempDir::new().unwrap();
    let project = create_emission_project(&dir);

    let standalone = sync_capture(&project, None);
    assert!(
        standalone.contains("emitted") && standalone.contains("native agent"),
        "standalone sync should report native emission, got:\n{standalone}"
    );
    assert!(
        !standalone.contains("already up to date"),
        "a sync that emits native agents is not up to date:\n{standalone}"
    );

    let managed = sync_capture(&project, Some("1"));
    assert!(
        managed.contains("removed") && managed.contains("native agent"),
        "managed prune should report native removal, got:\n{managed}"
    );
    assert!(
        !managed.contains("already up to date"),
        "a sync that prunes native agents must NOT say up to date:\n{managed}"
    );

    let steady = sync_capture(&project, Some("1"));
    assert!(
        steady.contains("already up to date"),
        "steady-state managed sync should be up to date, got:\n{steady}"
    );
    assert!(
        !steady.contains("native agent"),
        "steady state should not list native agent changes:\n{steady}"
    );
}

fn create_emission_project(dir: &TempDir) -> assert_fs::fixture::ChildPath {
    let source = create_source(dir, "src", &[("coder", CLAUDE_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".claude\"]\n\n[dependencies.src]\npath = \"{}\"\n",
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    project
}

fn sync_env(project: &assert_fs::fixture::ChildPath, env: &[(&str, &str)]) -> String {
    let mut cmd = offline_mars(project.path());
    cmd.args(["sync", "--root", project.path().to_str().unwrap()]);
    cmd.envs(env.iter().copied());
    let output = cmd.output().expect("sync runs");
    assert!(output.status.success(), "sync should succeed");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The contract Meridian relies on for agy: under management, a plugin-hosted harness keeps
/// its native agents unless `MERIDIAN_DELIVERS_AGENTS` names it; then Mars withholds them
/// and removes the ones it wrote, and nothing else in `.agy/` changes. Unmanaged, the
/// variable is ignored.
#[test]
fn delivered_harness_agents_are_withheld_only_under_management() {
    let dir = TempDir::new().unwrap();
    let source = create_source(
        &dir,
        "src",
        &[("coder", CLAUDE_AGENT)],
        &[(
            "planning",
            "---\nname: planning\ndescription: Plans\n---\n# Planning\n",
        )],
    );
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".agy\"]\n\n[dependencies.src]\npath = \"{}\"\n",
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    let agent = project.child(".agy/agents/coder.md");
    let mine = project.child(".agy/agents/mine.md");
    let skill = project.child(".agy/skills/planning/SKILL.md");
    let managed = [("MERIDIAN_MANAGED", "1")];
    let delivered = [
        ("MERIDIAN_MANAGED", "1"),
        ("MERIDIAN_DELIVERS_AGENTS", "agy"),
    ];

    sync_env(&project, &managed);
    agent.assert(predicates::path::is_file());
    skill.assert(predicates::path::is_file());
    let steady = sync_env(&project, &managed);
    assert!(
        steady.contains("already up to date"),
        "agy agents are not delivered by Meridian, so its agent stays put:\n{steady}"
    );

    mine.write_str("---\nname: mine\n---\n# Mine\n").unwrap();
    let pruned = sync_env(&project, &delivered);
    assert!(
        !agent.exists(),
        "a delivered harness's lock-owned agent must be removed:\n{pruned}"
    );
    mine.assert(predicates::path::is_file());
    skill.assert(predicates::path::is_file());

    sync_env(&project, &[("MERIDIAN_DELIVERS_AGENTS", "agy")]);
    agent.assert(predicates::path::is_file());
}
