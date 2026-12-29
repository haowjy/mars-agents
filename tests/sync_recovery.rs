mod common;

use assert_fs::{TempDir, prelude::*};
use common::*;
use mars_agents::lock;
use std::{fs, path::Path};

fn sync(root: &Path) -> assert_cmd::Command {
    let mut cmd = offline_mars(root);
    cmd.args([
        "sync",
        "--no-refresh-models",
        "--no-upgrade-hint",
        "--root",
        root.to_str().unwrap(),
    ]);
    cmd
}

#[test]
fn retry_recovers_canonical_writes_after_a_later_apply_error() {
    for established in [false, true] {
        let dir = TempDir::new().unwrap();
        dir.child("mars.toml").write_str(
            "[package]\nname='demo'\nversion='1.0.0'\nschema=1\n[settings]\ntargets=['.codex']\nnative_agents = { harnesses = [], every_agent = false }\n",
        ).unwrap();
        if established {
            dir.child("agents/existing.md")
                .write_str("---\n---\n# Existing\n")
                .unwrap();
            sync(dir.path()).assert().success();
        }
        let old_lock = fs::read(dir.path().join("mars.lock")).ok();
        dir.child("agents/muse.md")
            .write_str("---\n---\n# Muse\n")
            .unwrap();
        dir.child("skills/craft/SKILL.md")
            .write_str("# Craft\n")
            .unwrap();
        dir.child("skills/craft/resources/example.txt")
            .write_str("resource\n")
            .unwrap();
        dir.child(".mars/skills")
            .write_str("unowned obstruction\n")
            .unwrap();

        sync(dir.path()).assert().failure();
        assert_eq!(fs::read(dir.path().join("mars.lock")).ok(), old_lock);
        assert_eq!(
            fs::read_to_string(dir.path().join(".mars/agents/muse.md")).unwrap(),
            "---\n---\n# Muse\n"
        );
        fs::rename(
            dir.path().join(".mars/skills"),
            dir.path().join("preserved-obstruction"),
        )
        .unwrap();

        // No force, lock edits, or manual relocation of the completed output.
        sync(dir.path()).assert().success();
        let recovered = lock::load(&mars_agents::layout::Layout::project(dir.path()))
            .unwrap()
            .installed;
        assert!(recovered.contains_output(".mars", "agents/muse.md"));
        assert!(recovered.contains_output(".mars", "skills/craft"));
        assert!(recovered.contains_output(".codex", "skills/craft"));
        if established {
            assert!(recovered.contains_output(".mars", "agents/existing.md"));
        }
        assert_eq!(
            fs::read_to_string(dir.path().join(".codex/skills/craft/resources/example.txt"))
                .unwrap(),
            "resource\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("preserved-obstruction")).unwrap(),
            "unowned obstruction\n"
        );
        let lock_path = dir.path().join("mars.lock");
        let bytes = fs::read(&lock_path).unwrap();
        let modified = fs::metadata(&lock_path).unwrap().modified().unwrap();
        sync(dir.path()).assert().success();
        assert_eq!(fs::read(&lock_path).unwrap(), bytes);
        assert_eq!(
            fs::metadata(&lock_path).unwrap().modified().unwrap(),
            modified
        );
    }
}

fn interrupted_package() -> TempDir {
    let dir = TempDir::new().unwrap();
    dir.child("mars.toml").write_str(
        "[package]\nname='demo'\nversion='1.0.0'\nschema=1\n[settings]\ntargets=[]\nnative_agents = { harnesses = [], every_agent = false }\n",
    ).unwrap();
    dir.child("agents/muse.md")
        .write_str("---\n---\n# Muse\n")
        .unwrap();
    dir.child("skills/craft/SKILL.md")
        .write_str("# Craft\n")
        .unwrap();
    dir.child(".mars/skills")
        .write_str("obstruction\n")
        .unwrap();
    sync(dir.path()).assert().failure();
    assert!(dir.path().join(".mars/agents/muse.md").is_file());
    dir
}

#[test]
fn interrupted_output_changed_by_user_is_not_adopted_even_with_force() {
    let dir = interrupted_package();
    dir.child(".mars/agents/muse.md")
        .write_str("# User edits\n")
        .unwrap();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    for force in [false, true] {
        let mut command = sync(dir.path());
        if force {
            command.arg("--force");
        }
        command.assert().failure();
        assert_eq!(
            fs::read_to_string(dir.path().join(".mars/agents/muse.md")).unwrap(),
            "# User edits\n"
        );
        assert!(!dir.path().join("mars.lock").exists());
    }
    fs::rename(
        dir.path().join(".mars/agents/muse.md"),
        dir.path().join("preserved-muse.md"),
    )
    .unwrap();
    sync(dir.path()).assert().success();
    assert_eq!(
        fs::read_to_string(dir.path().join("preserved-muse.md")).unwrap(),
        "# User edits\n"
    );
}

#[test]
fn recovery_dry_run_does_not_publish_ownership() {
    let dir = interrupted_package();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    let path = dir.path().join(".mars/agents/muse.md");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    sync(dir.path()).arg("--diff").assert().success();
    assert!(!dir.path().join("mars.lock").exists());
    assert!(!dir.path().join(".mars/skills/craft").exists());
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    sync(dir.path()).assert().success();
}

const INTENT: &str = ".mars/pending-canonical.json";

#[test]
fn pending_intent_is_preserved_on_dry_run_and_removed_only_after_commit() {
    let dir = interrupted_package();
    let path = dir.path().join(INTENT);
    let intent = fs::read(&path).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    sync(dir.path()).arg("--diff").assert().success();
    assert_eq!(fs::read(&path).unwrap(), intent);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    sync(dir.path()).assert().success();
    assert!(!path.exists());

    // Simulate death after final lock rename but before journal removal.
    fs::write(&path, intent).unwrap();
    let old_lock = fs::read(dir.path().join("mars.lock")).unwrap();
    sync(dir.path()).assert().success();
    assert!(!path.exists());
    assert_eq!(fs::read(dir.path().join("mars.lock")).unwrap(), old_lock);
}

#[test]
fn corrupt_intent_does_not_claim_unowned_outputs() {
    let dir = interrupted_package();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    dir.child(INTENT).write_str("{broken").unwrap();
    let lock_before = fs::read(dir.path().join("mars.lock")).ok();
    let intent_before = fs::read(dir.path().join(INTENT)).unwrap();
    sync(dir.path()).assert().failure();
    offline_mars(dir.path())
        .args(["repair", "--root", dir.path().to_str().unwrap()])
        .assert()
        .failure();
    assert_eq!(fs::read(dir.path().join("mars.lock")).ok(), lock_before);
    assert_eq!(fs::read(dir.path().join(INTENT)).unwrap(), intent_before);
    assert_eq!(
        fs::read_to_string(dir.path().join(".mars/agents/muse.md")).unwrap(),
        "---\n---\n# Muse\n"
    );
}

#[test]
fn replaced_lock_still_recovers_matching_outputs() {
    let dir = interrupted_package();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    // A pull or merge replaces the lock the journal was written under.
    lock::write(
        &mars_agents::layout::Layout::project(dir.path()),
        &lock::LockFile::default(),
        &lock::SharedLock::Records(Default::default()),
    )
    .unwrap();
    sync(dir.path()).assert().success();
    assert!(!dir.path().join(INTENT).exists());
    assert!(
        lock::load(&mars_agents::layout::Layout::project(dir.path()))
            .unwrap()
            .installed
            .contains_output(".mars", "agents/muse.md")
    );
}

#[test]
fn resolution_failure_does_not_publish_recovered_ownership() {
    let dir = interrupted_package();
    let intent = fs::read(dir.path().join(INTENT)).unwrap();
    dir.child("mars.toml")
        .write_str(
            "[package]\nname='demo'\nversion='1.0.0'\nschema=1\n[dependencies.bad]\npath='./missing'\n",
        )
        .unwrap();
    sync(dir.path()).assert().failure();
    assert!(!dir.path().join("mars.lock").exists());
    assert_eq!(fs::read(dir.path().join(INTENT)).unwrap(), intent);
}

#[cfg(unix)]
#[test]
fn pending_output_and_parent_symlinks_never_authorize_referent_mutation() {
    for parent in [false, true] {
        let dir = interrupted_package();
        fs::remove_file(dir.path().join(".mars/skills")).unwrap();
        let referent = dir.path().join("authored-copy");
        fs::create_dir(&referent).unwrap();
        fs::write(referent.join("muse.md"), "# Muse\n").unwrap();
        fs::remove_file(dir.path().join(".mars/agents/muse.md")).unwrap();
        if parent {
            fs::remove_dir(dir.path().join(".mars/agents")).unwrap();
            std::os::unix::fs::symlink(&referent, dir.path().join(".mars/agents")).unwrap();
        } else {
            std::os::unix::fs::symlink(
                referent.join("muse.md"),
                dir.path().join(".mars/agents/muse.md"),
            )
            .unwrap();
        }
        sync(dir.path()).arg("--force").assert().failure();
        assert!(!dir.path().join("mars.lock").exists());
        assert_eq!(
            fs::read_to_string(referent.join("muse.md")).unwrap(),
            "# Muse\n"
        );
    }
}

#[test]
fn failed_repair_keeps_corrupt_lock_evidence_across_recovery_attempts() {
    let dir = TempDir::new().unwrap();
    dir.child("mars.toml").write_str(
        "[package]\nname='demo'\nversion='1.0.0'\nschema=1\n[settings]\ntargets=[]\nnative_agents = { harnesses = [], every_agent = false }\n",
    ).unwrap();
    dir.child("mars.lock")
        .write_str("preserve this corrupt lock\n")
        .unwrap();
    dir.child("agents/muse.md")
        .write_str("---\n---\n# Muse\n")
        .unwrap();
    dir.child("skills/craft/SKILL.md")
        .write_str("# Craft\n")
        .unwrap();
    dir.child(".mars/skills")
        .write_str("obstruction\n")
        .unwrap();
    for text in [
        "---\n---\n# Muse\n",
        "---\n---\n# Revised\n",
        "---\n---\n# Revised again\n",
    ] {
        dir.child("agents/muse.md").write_str(text).unwrap();
        offline_mars(dir.path())
            .args(["repair", "--root", dir.path().to_str().unwrap()])
            .env("MARS_OFFLINE", "1")
            .assert()
            .failure();
        assert_eq!(
            fs::read_to_string(dir.path().join("mars.lock")).unwrap(),
            "preserve this corrupt lock\n"
        );
    }
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    offline_mars(dir.path())
        .args(["repair", "--root", dir.path().to_str().unwrap()])
        .env("MARS_OFFLINE", "1")
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(dir.path().join(".mars/agents/muse.md")).unwrap(),
        "---\n---\n# Revised again\n"
    );
    assert!(
        lock::load(&mars_agents::layout::Layout::project(dir.path()))
            .unwrap()
            .installed
            .contains_output(".mars", "agents/muse.md")
    );
}

#[test]
fn frozen_sync_does_not_publish_pending_ownership_even_when_bytes_are_complete() {
    let dir = interrupted_package();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    fs::remove_dir_all(dir.path().join("skills")).unwrap();
    let intent = fs::read(dir.path().join(INTENT)).unwrap();
    sync(dir.path()).arg("--frozen").assert().failure();
    assert!(!dir.path().join("mars.lock").exists());
    assert_eq!(fs::read(dir.path().join(INTENT)).unwrap(), intent);
    sync(dir.path()).assert().success();
}

#[test]
fn malformed_intent_identity_cannot_replace_another_items_ownership() {
    let dir = TempDir::new().unwrap();
    dir.child("mars.toml").write_str("[package]\nname='demo'\nversion='1.0.0'\nschema=1\n[settings]\ntargets=[]\nnative_agents = { harnesses = [], every_agent = false }\n").unwrap();
    dir.child("agents/existing.md")
        .write_str("---\n---\n# Existing\n")
        .unwrap();
    sync(dir.path()).assert().success();
    let old_lock = fs::read(dir.path().join("mars.lock")).unwrap();
    dir.child("agents/muse.md")
        .write_str("---\n---\n# Muse\n")
        .unwrap();
    dir.child("skills/craft/SKILL.md")
        .write_str("# Craft\n")
        .unwrap();
    dir.child(".mars/skills")
        .write_str("obstruction\n")
        .unwrap();
    sync(dir.path()).assert().failure();
    let mut journal: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join(INTENT)).unwrap()).unwrap();
    let items = journal["outputs"].as_object_mut().unwrap();
    let muse = items.remove("agents/muse.md").unwrap();
    items.insert("agents/existing.md".into(), muse);
    let journal = serde_json::to_vec(&journal).unwrap();
    fs::write(dir.path().join(INTENT), &journal).unwrap();
    fs::remove_file(dir.path().join("agents/existing.md")).unwrap();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    sync(dir.path()).assert().failure();
    assert_eq!(fs::read(dir.path().join("mars.lock")).unwrap(), old_lock);
    assert_eq!(fs::read(dir.path().join(INTENT)).unwrap(), journal);
    assert_eq!(
        fs::read_to_string(dir.path().join(".mars/agents/existing.md")).unwrap(),
        "---\n---\n# Existing\n"
    );
}

#[test]
fn recovered_install_replaces_pending_deletion_for_the_same_path() {
    let dir = TempDir::new().unwrap();
    dir.child("mars.toml").write_str("[package]\nname='demo'\nversion='1.0.0'\nschema=1\n[settings]\ntargets=[]\nnative_agents = { harnesses = [], every_agent = false }\n").unwrap();
    dir.child("agents/muse.md")
        .write_str("---\n---\n# Muse\n")
        .unwrap();
    sync(dir.path()).assert().success();
    let mut previous = lock::load(&mars_agents::layout::Layout::project(dir.path())).unwrap();
    previous
        .installed
        .items
        .get_mut("agent/muse")
        .unwrap()
        .outputs[0]
        .mark_pending_deletion();
    lock::write(
        &mars_agents::layout::Layout::project(dir.path()),
        &previous,
        &lock::SharedLock::Records(Box::new(previous.installed.clone())),
    )
    .unwrap();
    fs::remove_file(dir.path().join(".mars/agents/muse.md")).unwrap();
    dir.child("skills/craft/SKILL.md")
        .write_str("# Craft\n")
        .unwrap();
    dir.child(".mars/skills")
        .write_str("obstruction\n")
        .unwrap();
    sync(dir.path()).assert().failure();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    sync(dir.path()).assert().success();
    let recovered = lock::load(&mars_agents::layout::Layout::project(dir.path()))
        .unwrap()
        .installed;
    let outputs = &recovered.items["agent/muse"].outputs;
    assert_eq!(outputs.len(), 1);
    assert!(outputs[0].installed_checksum().is_some());
}

#[test]
fn an_edited_lock_cannot_have_a_sync_remove_the_recovery_journal() {
    for reserved in [
        "pending-canonical.json",
        "PENDING-CANONICAL.JSON",
        "pending-targets.json",
    ] {
        let dir = interrupted_package();
        fs::remove_file(dir.path().join(".mars/skills")).unwrap();
        sync(dir.path()).assert().success();
        let lock_path = dir.path().join(".mars/machine.lock");
        let edited = fs::read_to_string(&lock_path)
            .unwrap()
            .replace("agents/muse.md", reserved);
        assert!(edited.contains(reserved));
        fs::write(&lock_path, &edited).unwrap();
        fs::remove_file(dir.path().join(".mars/agents/muse.md")).unwrap();
        for args in [&["--diff"][..], &[], &["--force"]] {
            sync(dir.path())
                .args(args)
                .assert()
                .failure()
                .stderr(predicates::str::contains("reserved recovery state"));
            assert_eq!(fs::read_to_string(&lock_path).unwrap(), edited);
            assert!(!dir.path().join(".mars/agents/muse.md").exists());
        }
    }
}

#[test]
fn invalid_write_record_shapes_preserve_recovery_evidence() {
    // Characterization of the journal decoding boundary, not a new recovery rule.
    for shape in ["empty", "multiple", "native", "deletion"] {
        let dir = interrupted_package();
        let path = dir.path().join(INTENT);
        let mut intent: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let outputs = intent["outputs"]["agents/muse.md"][0]["outputs"]
            .as_array_mut()
            .unwrap();
        match shape {
            "empty" => outputs.clear(),
            "multiple" => outputs.push(outputs[0].clone()),
            "native" => outputs[0]["target_root"] = ".codex".into(),
            "deletion" => {
                outputs[0]["state"] = "pending-deletion".into();
                outputs[0]
                    .as_object_mut()
                    .unwrap()
                    .remove("installed_checksum");
            }
            _ => unreachable!(),
        }
        let intent = serde_json::to_vec(&intent).unwrap();
        fs::write(&path, &intent).unwrap();
        let lock_before = fs::read(dir.path().join("mars.lock")).ok();
        let muse = dir.path().join(".mars/agents/muse.md");
        let bytes_before = fs::read(&muse).unwrap();
        fs::remove_file(dir.path().join(".mars/skills")).unwrap();
        sync(dir.path()).arg("--force").assert().failure();
        assert_eq!(fs::read(&path).unwrap(), intent);
        assert_eq!(fs::read(dir.path().join("mars.lock")).ok(), lock_before);
        assert_eq!(fs::read(&muse).unwrap(), bytes_before);
    }
}

#[test]
fn recovery_survives_multiple_failures_and_source_changes() {
    let dir = interrupted_package();
    dir.child("agents/new.md")
        .write_str("---\n---\n# New\n")
        .unwrap();
    sync(dir.path()).assert().failure();
    assert!(dir.path().join(".mars/agents/new.md").is_file());
    dir.child("agents/muse.md")
        .write_str("---\n---\n# Revised\n")
        .unwrap();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    sync(dir.path()).assert().success();
    assert_eq!(
        fs::read_to_string(dir.path().join(".mars/agents/muse.md")).unwrap(),
        "---\n---\n# Revised\n"
    );
    let lock = lock::load(&mars_agents::layout::Layout::project(dir.path()))
        .unwrap()
        .installed;
    assert!(lock.contains_output(".mars", "agents/new.md"));
    assert!(lock.contains_output(".mars", "agents/muse.md"));
}

#[test]
fn recovered_output_is_pruned_when_source_was_removed() {
    let dir = interrupted_package();
    fs::remove_file(dir.path().join("agents/muse.md")).unwrap();
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    sync(dir.path()).assert().success();
    assert!(!dir.path().join(".mars/agents/muse.md").exists());
    assert!(
        !lock::load(&mars_agents::layout::Layout::project(dir.path()))
            .unwrap()
            .installed
            .contains_output(".mars", "agents/muse.md")
    );
}

#[test]
fn interrupted_destination_move_preserves_old_claim_until_removal() {
    let dir = TempDir::new().unwrap();
    let config = |dest: &str| {
        format!(
            "[settings]\ntargets=[]\nnative_agents = {{ harnesses = [], every_agent = false }}\n[dependencies.dep]\npath='./source'\nrename={{muse='agents/{dest}.md'}}\n"
        )
    };
    dir.child("mars.toml").write_str(&config("old")).unwrap();
    dir.child("source/mars.toml")
        .write_str("[package]\nname='dep'\nversion='1.0.0'\nschema=1\n")
        .unwrap();
    dir.child("source/agents/muse.md")
        .write_str("---\n---\n# Muse\n")
        .unwrap();
    sync(dir.path()).assert().success();
    let old_lock = fs::read(dir.path().join("mars.lock")).unwrap();
    dir.child("mars.toml").write_str(&config("new")).unwrap();
    dir.child(".mars-src/skills/craft/SKILL.md")
        .write_str("# Craft\n")
        .unwrap();
    dir.child(".mars/skills")
        .write_str("obstruction\n")
        .unwrap();
    sync(dir.path()).assert().failure();
    assert!(dir.path().join(".mars/agents/new.md").is_file());
    assert!(dir.path().join(".mars/agents/old.md").is_file());
    assert_eq!(fs::read(dir.path().join("mars.lock")).unwrap(), old_lock);
    fs::remove_file(dir.path().join(".mars/skills")).unwrap();
    sync(dir.path()).assert().success();
    assert!(!dir.path().join(".mars/agents/old.md").exists());
    let recovered = lock::load(&mars_agents::layout::Layout::project(dir.path()))
        .unwrap()
        .installed;
    assert!(recovered.contains_output(".mars", "agents/new.md"));
    assert!(!recovered.contains_output(".mars", "agents/old.md"));
    let bytes = fs::read(dir.path().join("mars.lock")).unwrap();
    sync(dir.path()).assert().success();
    assert_eq!(fs::read(dir.path().join("mars.lock")).unwrap(), bytes);
}

#[test]
fn repeated_interrupted_destination_moves_keep_every_uncommitted_path_owned() {
    for established in [false, true] {
        let dir = TempDir::new().unwrap();
        let config = |dest: &str| {
            format!(
                "[settings]\ntargets=[]\nnative_agents = {{ harnesses = [], every_agent = false }}\n[dependencies.dep]\npath='./source'\nrename={{muse='agents/{dest}.md'}}\n"
            )
        };
        dir.child("source/mars.toml")
            .write_str("[package]\nname='dep'\nversion='1.0.0'\nschema=1\n")
            .unwrap();
        dir.child("source/agents/muse.md")
            .write_str("---\n---\n# Original\n")
            .unwrap();
        if established {
            dir.child("mars.toml")
                .write_str(&config("committed"))
                .unwrap();
            sync(dir.path()).assert().success();
        }
        let old_lock = fs::read(dir.path().join("mars.lock")).ok();
        dir.child(".mars-src/skills/craft/SKILL.md")
            .write_str("# Craft\n")
            .unwrap();
        dir.child(".mars/skills")
            .write_str("obstruction\n")
            .unwrap();
        for dest in ["z-first", "a-second", "m-third"] {
            dir.child("mars.toml").write_str(&config(dest)).unwrap();
            dir.child("source/agents/muse.md")
                .write_str(&format!("---\n---\n# {dest}\n"))
                .unwrap();
            sync(dir.path()).assert().failure();
            assert!(dir.path().join(format!(".mars/agents/{dest}.md")).is_file());
            assert_eq!(fs::read(dir.path().join("mars.lock")).ok(), old_lock);
        }
        fs::remove_file(dir.path().join(".mars/skills")).unwrap();
        sync(dir.path()).assert().success();
        let recovered = lock::load(&mars_agents::layout::Layout::project(dir.path()))
            .unwrap()
            .installed;
        for dest in ["committed", "z-first", "a-second"] {
            assert!(!dir.path().join(format!(".mars/agents/{dest}.md")).exists());
            assert!(!recovered.contains_output(".mars", &format!("agents/{dest}.md")));
        }
        assert!(recovered.contains_output(".mars", "agents/m-third.md"));
        assert_eq!(
            fs::read_to_string(dir.path().join(".mars/agents/m-third.md")).unwrap(),
            "---\nname: m-third\n---\n# m-third\n"
        );
        let bytes = fs::read(dir.path().join("mars.lock")).unwrap();
        sync(dir.path()).assert().success();
        assert_eq!(fs::read(dir.path().join("mars.lock")).unwrap(), bytes);
    }
}

#[test]
fn interrupted_move_keeps_native_agent_on_the_first_successful_retry() {
    for updated in [false, true] {
        let dir = TempDir::new().unwrap();
        let config = |dest: &str| {
            format!(
                "[settings]\ntargets=['.claude']\nnative_agents = {{ every_agent = true }}\n[dependencies.dep]\npath='./source'\nrename={{muse='agents/{dest}.md'}}\n"
            )
        };
        let agent = |body: &str| format!("---\nname: muse\ndescription: Muse\n---\n{body}\n");
        dir.child("source/mars.toml")
            .write_str("[package]\nname='dep'\nversion='1.0.0'\nschema=1\n")
            .unwrap();
        dir.child("source/agents/muse.md")
            .write_str(&agent("---\n---\n# Original"))
            .unwrap();
        dir.child("mars.toml").write_str(&config("muse")).unwrap();
        sync(dir.path()).assert().success();
        let native = dir.path().join(".claude/agents/muse.md");
        assert!(native.is_file());

        dir.child("mars.toml").write_str(&config("old")).unwrap();
        if updated {
            dir.child("source/agents/muse.md")
                .write_str(&agent("---\n---\n# Intermediate"))
                .unwrap();
        }
        dir.child(".mars-src/skills/craft/SKILL.md")
            .write_str("# Craft\n")
            .unwrap();
        dir.child(".mars/skills")
            .write_str("obstruction\n")
            .unwrap();
        sync(dir.path()).assert().failure();
        assert!(dir.path().join(".mars/agents/old.md").is_file());

        dir.child("mars.toml").write_str(&config("muse")).unwrap();
        let expected = if updated { "# Final" } else { "# Original" };
        dir.child("source/agents/muse.md")
            .write_str(&agent(expected))
            .unwrap();
        fs::remove_file(dir.path().join(".mars/skills")).unwrap();
        sync(dir.path()).assert().success();
        assert!(
            native.is_file(),
            "first successful retry must retain native muse"
        );
        assert!(fs::read_to_string(&native).unwrap().contains(expected));
        assert!(!dir.path().join(".mars/agents/old.md").exists());
        let recovered = lock::load(&mars_agents::layout::Layout::project(dir.path()))
            .unwrap()
            .installed;
        assert!(recovered.contains_output(".mars", "agents/muse.md"));
        assert!(recovered.contains_output(".claude", "agents/muse.md"));
        assert!(!recovered.contains_output(".mars", "agents/old.md"));
        let before = fs::read(dir.path().join("mars.lock")).unwrap();
        sync(dir.path()).assert().success();
        assert_eq!(fs::read(dir.path().join("mars.lock")).unwrap(), before);
    }
}

#[test]
fn sync_uses_ephemeral_staging_and_cleans_up_legacy_staging_dirs() {
    let dir = TempDir::new().unwrap();
    let source = interrupted_package();
    dir.child("mars.toml")
        .write_str(&format!(
            "[dependencies.pkg]\npath = \"{}\"\n\n[settings]\ntargets = [\".claude\"]\n",
            portable_path(source.path())
        ))
        .unwrap();

    // Seed legacy durable staging directories from an older Mars version.
    for legacy in [
        ".mars/staging/pkg",
        ".mars/.staging.pending/pkg",
        ".mars/.staging.old/pkg",
    ] {
        dir.child(legacy).create_dir_all().unwrap();
        dir.child(format!("{legacy}/stale.md"))
            .write_str("stale\n")
            .unwrap();
    }

    // Dry run must leave legacy staging directories untouched.
    sync(dir.path()).arg("--diff").assert().success();
    assert!(dir.path().join(".mars/staging").exists());
    assert!(dir.path().join(".mars/.staging.pending").exists());
    assert!(dir.path().join(".mars/.staging.old").exists());

    // Real sync removes legacy staging directories and never recreates them.
    sync(dir.path()).assert().success();
    assert!(!dir.path().join(".mars/staging").exists());
    assert!(!dir.path().join(".mars/.staging.pending").exists());
    assert!(!dir.path().join(".mars/.staging.old").exists());
    assert!(dir.path().join(".mars/agents/muse.md").is_file());
    assert!(dir.path().join(".claude/agents/muse.md").is_file());
}

/// A sync killed while it writes the renamed text of a skill: that text is longer than the
/// package's, and the file size limit between the two has the kernel kill it at that write.
#[cfg(unix)]
#[test]
fn a_sync_killed_while_renaming_a_skill_is_finished_by_the_next_one() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    for update in [false, true] {
        let dir = TempDir::new().unwrap();
        let skill = |version: &str| {
            let text = format!(
                "---\nname: craft\ndescription: Craft\n---\n{version}\n{}",
                "filler line\n".repeat(50_000)
            );
            dir.child("pkg/skills/craft/SKILL.md")
                .write_str(&text)
                .unwrap();
            text.len()
        };
        let new_name = "craft-under-a-name-longer-than-its-own";
        dir.child("project/mars.toml")
            .write_str(&format!(
                "[settings]\ntargets = [\".claude\"]\n[dependencies.pkg]\npath = \"../pkg\"\n\
                 [dependencies.pkg.rename]\ncraft = \"{new_name}\"\n"
            ))
            .unwrap();
        let project = dir.path().join("project");
        let mut limit = skill("one");
        if update {
            sync(&project).assert().success();
            limit = skill("two");
        }

        let fixture = sync(&project);
        let mut killed = std::process::Command::new(fixture.get_program());
        killed.args(fixture.get_args());
        for (key, value) in fixture.get_envs() {
            match value {
                Some(value) => killed.env(key, value),
                None => killed.env_remove(key),
            };
        }
        let limit = limit as libc::rlim_t + 1;
        // SAFETY: setrlimit is async-signal-safe and reads only the values passed to it.
        unsafe {
            killed.pre_exec(move || {
                for (resource, max) in [(libc::RLIMIT_CORE, 0), (libc::RLIMIT_FSIZE, limit)] {
                    let value = libc::rlimit {
                        rlim_cur: max,
                        rlim_max: max,
                    };
                    if libc::setrlimit(resource, &value) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let status = killed.status().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGXFSZ), "update: {update}");

        let retry = sync(&project).assert().success();
        let stderr = String::from_utf8_lossy(&retry.get_output().stderr);
        assert!(!stderr.contains("local modifications"), "{stderr}");
        for root in [".mars", ".claude"] {
            let installed = fs::read_to_string(
                project
                    .join(root)
                    .join("skills")
                    .join(new_name)
                    .join("SKILL.md"),
            )
            .unwrap();
            let version = if update { "\ntwo\n" } else { "\none\n" };
            assert!(installed.contains(version), "{root}, update: {update}");
        }
        assert!(
            fs::read_to_string(project.join(".mars/skills").join(new_name).join("SKILL.md"))
                .unwrap()
                .contains(&format!("name: {new_name}"))
        );
        assert!(!project.join(".mars/pending-canonical.json").exists());
        assert!(!project.join(".mars/conflicts").exists());
    }
}
