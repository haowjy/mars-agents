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
fn a_retired_key_has_no_effect_and_names_its_replacement() {
    let dir = TempDir::new().unwrap();
    let project = project(
        &dir,
        &format!("{TARGETS}agent_emission = \"never\"\n"),
        Some("[settings.meridian.agent_copy]\nharnesses = [\"claude\"]\n"),
    );
    let stderr = sync(&project, &[]);
    for replacement in [
        "native_agents = { harnesses = [], every_agent = false }",
        "native_agents = { harnesses = [\"claude\"] }",
    ] {
        assert!(stderr.contains(replacement), "{stderr}");
    }
    assert!(!stderr.contains("unknown key"), "{stderr}");
    assert!(has(&project, ".claude/agents/lead.md"));
    assert!(has(&project, ".codex/agents/coder.toml"));
}

/// Mars before 0.54 let two agents with one `name` write one native file and recorded it for both.
#[test]
fn upgrading_a_native_file_two_agents_recorded_gives_each_its_own() {
    for (shared, other, on_disk, edited) in [
        ("aaa", "zzz", "aaa", false),
        ("aaa", "zzz", "zzz", false),
        ("zzz", "aaa", "aaa", false),
        ("zzz", "aaa", "zzz", false),
        ("aaa", "zzz", "zzz", true),
    ] {
        let dir = TempDir::new().unwrap();
        let project = dir.child("project");
        project.child("mars.toml").write_str(TARGETS).unwrap();
        for name in [shared, other] {
            project
                .child(format!(".mars-src/agents/{name}.md"))
                .write_str(&format!(
                    "---\nname: {name}\ndescription: d\n---\nBody of {name}\n"
                ))
                .unwrap();
        }
        sync(&project, &[]);

        let native = |name: &str| project.child(format!(".claude/agents/{name}.md"));
        let read = |name: &str| std::fs::read_to_string(native(name).path()).unwrap();
        let mut written = read(on_disk);
        if edited {
            written.push_str("mine\n");
        }
        std::fs::remove_file(native(other).path()).unwrap();
        native(shared).write_str(&written).unwrap();
        let lock = project.child("mars.lock");
        let record =
            |name: &str| format!("target_root = \".claude\"\ndest_path = \"agents/{name}.md\"");
        let text = std::fs::read_to_string(lock.path()).unwrap();
        assert!(text.contains(&record(other)), "{text}");
        lock.write_str(&text.replace(&record(other), &record(shared)))
            .unwrap();
        // That Mars kept no full record in `.mars/machine.lock`.
        std::fs::remove_file(project.child(".mars/machine.lock").path()).unwrap();

        sync(&project, &[]);
        assert!(read(other).contains(&format!("Body of {other}")));
        if edited {
            assert_eq!(read(shared), written);
        } else {
            assert!(read(shared).contains(&format!("Body of {shared}")));
        }
    }
}
