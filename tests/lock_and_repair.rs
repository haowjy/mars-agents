mod common;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use predicates::prelude::*;
use std::fs;
use toml::Value;

use common::*;

#[test]
fn add_second_source_preserves_first_source_items_in_lock() {
    let dir = TempDir::new().unwrap();
    let source_one = create_source(&dir, "base1", &[("coder", "# Coder from base1")], &[]);
    let source_two = create_source(&dir, "base2", &[("reviewer", "# Reviewer from base2")], &[]);

    let _agents_dir = dir.child("project").child(".agents");
    mars()
        .args([
            "init",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source_one.to_str().unwrap(),
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source_two.to_str().unwrap(),
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let lock_content = fs::read_to_string(dir.child("project/.mars/machine.lock").path()).unwrap();
    let lock: Value = toml::from_str(&lock_content).unwrap();
    let items = lock["items"].as_table().unwrap();

    assert!(
        items.contains_key("agent/coder"),
        "expected first source item to remain after second add; lock:\n{lock_content}"
    );
    assert!(
        items.contains_key("agent/reviewer"),
        "expected second source item in lock; lock:\n{lock_content}"
    );

    assert_eq!(
        items["agent/coder"]["source"].as_str(),
        Some("base1"),
        "first source ownership should be preserved"
    );
    assert_eq!(
        items["agent/reviewer"]["source"].as_str(),
        Some("base2"),
        "second source ownership should be present"
    );
}

#[test]
fn sync_errors_when_lock_is_corrupt() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[("coder", "# Coder")], &[]);

    let _agents_dir = dir.child("project").child(".agents");
    mars()
        .args([
            "init",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    fs::write(dir.child("project").child("mars.lock").path(), "INVALID").unwrap();

    mars()
        .args([
            "sync",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("lock file corrupt"))
        .stderr(predicate::str::contains("mars repair`"));
}

#[test]
fn repair_recovers_from_corrupt_lock() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[("coder", "# Coder")], &[]);

    let mars_dir = dir.child("project").child(".mars");
    mars()
        .args([
            "init",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    fs::write(dir.child("project").child("mars.lock").path(), "INVALID").unwrap();

    mars()
        .args([
            "repair",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains("lock is corrupt, rebuilding"));

    let repaired_lock = fs::read_to_string(dir.child("project").child("mars.lock").path()).unwrap();
    let lock_value: Value = toml::from_str(&repaired_lock).unwrap();
    assert!(
        lock_value["dependencies"]
            .as_table()
            .unwrap()
            .contains_key("base")
    );
    let machine_lock = fs::read_to_string(mars_dir.child("machine.lock").path()).unwrap();
    let machine_lock: Value = toml::from_str(&machine_lock).unwrap();
    assert!(
        machine_lock["items"]
            .as_table()
            .unwrap()
            .contains_key("agent/coder")
    );

    assert!(mars_dir.child("agents").child("coder.md").exists());
}

fn mars_in(root: &std::path::Path, args: &[&str]) -> assert_cmd::Command {
    let mut cmd = offline_mars(root);
    cmd.args(args).arg("--root").arg(root);
    cmd
}

/// Two clones of one project with a path package, both synced at version one; then the first
/// syncs version two and the second gets the files `git` would bring it.
#[test]
fn a_pulled_upgrade_installs_under_frozen_in_the_other_clone() {
    let dir = TempDir::new().unwrap();
    let skill = |clone: &str, text: &str| {
        dir.child(clone)
            .child("pkg/skills/plan/SKILL.md")
            .write_str(text)
            .unwrap();
    };
    for clone in ["a", "b"] {
        dir.child(clone)
            .child("mars.toml")
            .write_str("[dependencies.pkg]\npath = \"pkg\"\n[settings]\ntargets = [\".claude\"]\n")
            .unwrap();
        skill(clone, "# one\n");
        mars_in(dir.child(clone).path(), &["sync"])
            .assert()
            .success();
    }

    skill("a", "# two\n");
    mars_in(dir.child("a").path(), &["sync"]).assert().success();
    skill("b", "# two\n");
    fs::copy(
        dir.child("a/mars.lock").path(),
        dir.child("b/mars.lock").path(),
    )
    .unwrap();

    mars_in(dir.child("b").path(), &["sync", "--frozen"])
        .assert()
        .success();
    for installed in [
        "b/.mars/skills/plan/SKILL.md",
        "b/.claude/skills/plan/SKILL.md",
    ] {
        dir.child(installed).assert("# two\n");
    }
}

/// A clone of a project that commits `.claude/`, before its first sync: only `mars.lock` says the
/// skill there is Mars's.
#[test]
fn unlink_keeps_a_git_ignored_file_in_a_pulled_skill() {
    let dir = TempDir::new().unwrap();
    let skill = dir.child(".mars-src/skills/plan");
    skill.child("SKILL.md").write_str("# Plan\n").unwrap();
    skill.child(".gitignore").write_str("*.local\n").unwrap();
    dir.child("mars.toml")
        .write_str("[settings]\ntargets = [\".claude\"]\n")
        .unwrap();
    mars_in(dir.path(), &["sync"]).assert().success();
    fs::remove_dir_all(dir.child(".mars").path()).unwrap();
    let notes = dir.child(".claude/skills/plan/notes.local");
    notes.write_str("mine").unwrap();

    mars_in(dir.path(), &["unlink", ".claude"])
        .assert()
        .success();

    notes.assert("mine");
    dir.child(".claude/skills/plan/SKILL.md")
        .assert(predicate::path::missing());
}

/// The project at version two and its `mars.lock` arrive with a pull, while `.claude/` still holds
/// version one and a file the hook's `.gitignore` covers.
#[test]
fn a_git_ignored_file_in_a_hook_directory_survives_a_pulled_upgrade_and_unlink() {
    let dir = TempDir::new().unwrap();
    let script = |clone: &str, text: &str| {
        dir.child(clone)
            .child(".mars-src/hooks/audit/run.sh")
            .write_str(text)
            .unwrap();
    };
    for clone in ["a", "b"] {
        let root = dir.child(clone);
        root.child("mars.toml")
            .write_str("[settings]\ntargets = [\".claude\"]\n")
            .unwrap();
        let hook = root.child(".mars-src/hooks/audit");
        hook.child(".gitignore").write_str("*.local\n").unwrap();
        hook.child("hook.toml")
            .write_str(
                "[[hooks.Stop]]\n[[hooks.Stop.hooks]]\ntype = \"command\"\n\
                 command = \"sh ${MARS_HOOK_DIR}/run.sh\"\n",
            )
            .unwrap();
        script(clone, "echo one\n");
        mars_in(root.path(), &["sync"]).assert().success();
    }
    let installed = dir.child("b/.claude/hooks/audit");
    installed.child("notes.local").write_str("mine").unwrap();

    script("a", "echo two\n");
    mars_in(dir.child("a").path(), &["sync"]).assert().success();
    script("b", "echo two\n");
    fs::copy(
        dir.child("a/mars.lock").path(),
        dir.child("b/mars.lock").path(),
    )
    .unwrap();
    mars_in(dir.child("b").path(), &["sync"]).assert().success();
    installed.child("run.sh").assert("echo two\n");
    installed.child("notes.local").assert("mine");

    let conflicts = dir.child("b/.mars/conflicts");
    conflicts.write_str("in the way").unwrap();
    for args in [&["unlink", ".claude"][..], &["sync"]] {
        mars_in(dir.child("b").path(), args)
            .assert()
            .failure()
            .stderr(predicate::str::contains("hooks/audit"));
        installed.child("notes.local").assert("mine");
    }
    fs::remove_file(conflicts.path()).unwrap();
    mars_in(dir.child("b").path(), &["sync"]).assert().success();
    installed.assert(predicate::path::missing());
    let saved: Vec<_> = fs::read_dir(conflicts.path())
        .unwrap()
        .map(|folder| folder.unwrap().path())
        .collect();
    assert_eq!(saved.len(), 1);
    assert_eq!(
        fs::read_to_string(saved[0].join(".claude/hooks/audit/notes.local")).unwrap(),
        "mine"
    );
}
