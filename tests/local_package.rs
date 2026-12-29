mod common;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use predicates::prelude::*;
use std::fs;
use toml::Value;

use common::*;

#[test]
fn full_pipeline_with_local_package_and_custom_target() {
    let dir = TempDir::new().unwrap();
    let project = dir.child("project");
    project.create_dir_all().unwrap();

    mars()
        .args([
            "init",
            ".custom",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let config_content = fs::read_to_string(project.child("mars.toml").path()).unwrap();
    assert!(
        config_content.contains("[dependencies]"),
        "should have [dependencies]: {config_content}"
    );
    assert!(
        !config_content.contains("[sources]"),
        "should not have [sources]: {config_content}"
    );
    assert!(
        !config_content.contains("# created by mars"),
        "should not have init marker"
    );

    assert!(!project.child(".gitignore").exists());

    let config: Value = toml::from_str(&config_content).unwrap();
    assert_eq!(
        config["settings"]["targets"].as_array().map(Vec::len),
        Some(1),
        "target should be persisted"
    );
    assert_eq!(config["settings"]["targets"][0].as_str(), Some(".custom"));

    let mut config_str = config_content.clone();
    config_str.push_str("\n[package]\nname = \"test-project\"\nversion = \"1.0.0\"\nschema = 1\n");
    fs::write(project.child("mars.toml").path(), &config_str).unwrap();

    let local_agents = project.child(".mars-src").child("agents");
    local_agents.create_dir_all().unwrap();
    fs::write(
        local_agents.child("local-agent.md").path(),
        "---\n---\n# Local Agent\nThis is a local agent.",
    )
    .unwrap();

    let local_skill = project
        .child(".mars-src")
        .child("skills")
        .child("local-skill");
    fs::create_dir_all(local_skill.path()).unwrap();
    fs::write(
        local_skill.child("SKILL.md").path(),
        "# Local Skill\nThis is a local skill.",
    )
    .unwrap();

    let source = create_source(
        &dir,
        "ext-source",
        &[("external-agent", "# External Agent")],
        &[],
    );
    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let managed = project.child(".custom");
    let local_skill_target = managed.child("skills").child("local-skill");

    let mars_dir = project.child(".mars");
    let mars_local_agent = mars_dir.child("agents").child("local-agent.md");
    let mars_external_agent = mars_dir.child("agents").child("external-agent.md");

    assert!(
        mars_local_agent.path().exists(),
        "local agent should exist in .mars/agents/"
    );
    assert!(
        local_skill_target.path().exists(),
        "local skill should exist"
    );
    assert!(
        mars_external_agent.path().exists(),
        "external agent should exist in .mars/agents/"
    );

    assert!(
        !mars_local_agent
            .path()
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink(),
        "local agent in .mars/ should be a regular file copy"
    );

    assert!(
        !mars_external_agent
            .path()
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink(),
        "external agent should not be a symlink"
    );

    let lock_content = fs::read_to_string(project.child("mars.lock").path()).unwrap();
    assert!(
        lock_content.contains("[dependencies._self]"),
        "lock should have _self dependency: {lock_content}"
    );

    assert!(
        !lock_content.contains("[sources."),
        "lock should not have [sources.]: {lock_content}"
    );

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();
    let lock_content_after_resync = fs::read_to_string(project.child("mars.lock").path()).unwrap();
    assert!(
        lock_content_after_resync.contains("[dependencies._self]"),
        "lock should retain _self dependency after re-sync: {lock_content_after_resync}"
    );
    assert!(
        lock_content_after_resync.contains("[items.\"agent/local-agent\"]"),
        "lock should retain local _self agent after re-sync: {lock_content_after_resync}"
    );
    assert!(
        lock_content_after_resync.contains("[items.\"skill/local-skill\"]"),
        "lock should retain local _self skill after re-sync: {lock_content_after_resync}"
    );

    mars()
        .args([
            "init",
            ".custom",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let pkg_dir = dir.child("pkg-only");
    pkg_dir.create_dir_all().unwrap();
    fs::write(
        pkg_dir.child("mars.toml").path(),
        "[package]\nschema = 1\nname = \"pkg\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    mars()
        .args(["init", "--root", pkg_dir.path().to_str().unwrap()])
        .assert()
        .success();
}

#[test]
fn sync_prefers_mars_src_local_items_over_repo_root() {
    let dir = TempDir::new().unwrap();
    let project = dir.child("project");
    project.create_dir_all().unwrap();

    mars()
        .args(["init", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    fs::write(
        project.child("mars.toml").path(),
        "[dependencies]\n\n[package]\nname = \"pkg\"\nversion = \"1.0.0\"\nschema = 1\n",
    )
    .unwrap();

    let legacy_skill = project.child("skills").child("planning");
    legacy_skill.create_dir_all().unwrap();
    legacy_skill
        .child("SKILL.md")
        .write_str("# Legacy")
        .unwrap();

    let preferred_skill = project.child(".mars-src").child("skills").child("planning");
    preferred_skill.create_dir_all().unwrap();
    preferred_skill
        .child("SKILL.md")
        .write_str("# Preferred")
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("local-shadow")
                .or(predicate::str::contains("shadows package source")),
        );

    assert_eq!(
        fs::read_to_string(
            project
                .child(".mars")
                .child("skills")
                .child("planning")
                .child("SKILL.md")
                .path()
        )
        .unwrap(),
        "# Preferred"
    );
}

#[test]
fn adopt_moves_skill_into_mars_src_and_syncs_targets() {
    let dir = TempDir::new().unwrap();
    let project = dir.child("project");
    project.create_dir_all().unwrap();

    mars()
        .args([
            "init",
            ".claude",
            "--link",
            ".agents",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let unmanaged_skill = project
        .child(".claude")
        .child("skills")
        .child("local-skill");
    unmanaged_skill.create_dir_all().unwrap();
    unmanaged_skill
        .child("SKILL.md")
        .write_str("# Local skill")
        .unwrap();

    mars()
        .args([
            "adopt",
            unmanaged_skill.path().to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("adopted skill `local-skill`"));

    let local_source_skill = project
        .child(".mars-src")
        .child("skills")
        .child("local-skill")
        .child("SKILL.md");
    assert!(local_source_skill.exists());
    assert_eq!(
        fs::read_to_string(local_source_skill.path()).unwrap(),
        "# Local skill"
    );

    assert!(
        project
            .child(".claude")
            .child("skills")
            .child("local-skill")
            .child("SKILL.md")
            .exists()
    );
    assert!(
        project
            .child(".agents")
            .child("skills")
            .child("local-skill")
            .child("SKILL.md")
            .exists()
    );
    assert!(
        project
            .child(".mars")
            .child("skills")
            .child("local-skill")
            .child("SKILL.md")
            .exists()
    );

    let lock_content = fs::read_to_string(project.child("mars.lock").path()).unwrap();
    assert!(lock_content.contains("[dependencies._self]"));
    assert!(lock_content.contains("[items.\"skill/local-skill\"]"));
}

#[test]
fn adopt_preserves_original_when_dependency_resolution_fails() {
    let dir = TempDir::new().unwrap();
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(
            r#"
[settings]
targets = [".claude"]

[dependencies.missing]
path = "./does-not-exist"
"#,
        )
        .unwrap();

    project
        .child(".claude")
        .child("agents")
        .create_dir_all()
        .unwrap();
    let original = project.child(".claude").child("agents").child("local.md");
    original.write_str("# Local").unwrap();

    mars()
        .args([
            "adopt",
            original.path().to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("failed to resolve path"));

    assert_eq!(fs::read_to_string(original.path()).unwrap(), "# Local");
    assert!(
        !project
            .child(".mars-src")
            .child("agents")
            .child("local.md")
            .exists()
    );
}

#[test]
fn sync_reads_mars_src_local_items_without_package_section() {
    let dir = TempDir::new().unwrap();
    let project = dir.child("project");
    project.create_dir_all().unwrap();

    mars()
        .args([
            "init",
            ".claude",
            "--link",
            ".agents",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let local_skill = project
        .child(".mars-src")
        .child("skills")
        .child("local-only");
    local_skill.create_dir_all().unwrap();
    local_skill
        .child("SKILL.md")
        .write_str("# Local only")
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    assert!(
        project
            .child(".claude")
            .child("skills")
            .child("local-only")
            .child("SKILL.md")
            .exists()
    );
    assert!(
        project
            .child(".agents")
            .child("skills")
            .child("local-only")
            .child("SKILL.md")
            .exists()
    );
    let lock_content = fs::read_to_string(project.child("mars.lock").path()).unwrap();
    assert!(lock_content.contains("[dependencies._self]"));
    assert!(lock_content.contains("[items.\"skill/local-only\"]"));
}

#[test]
fn skill_folder_ships_only_non_ignored_files_in_sync_and_plugin_build() {
    let dir = TempDir::new().unwrap();
    let pkg = dir.child("pkg");
    let skill = pkg.child("skills").child("x");
    fs::create_dir_all(skill.child(".venv").child("bin").path()).unwrap();
    fs::create_dir_all(skill.child("node_modules").child("dep").path()).unwrap();

    pkg.child("mars.toml")
        .write_str("[package]\nname = \"demo-pkg\"\nversion = \"0.1.0\"\nschema = 1\n")
        .unwrap();
    pkg.child(".gitignore")
        .write_str(".venv/\nnode_modules/\ngenerated.txt\n*.log\n")
        .unwrap();
    skill
        .child(".gitignore")
        .write_str("local.tmp\n!keep.log\n")
        .unwrap();
    skill
        .child("SKILL.md")
        .write_str("---\nname: x\ndescription: Demo skill\n---\nHello.\n")
        .unwrap();
    skill
        .child("node_modules")
        .child("dep")
        .child("index.js")
        .write_str("dep")
        .unwrap();
    skill.child("generated.txt").write_str("gen").unwrap();
    skill.child("local.tmp").write_str("tmp").unwrap();
    skill.child("drop.log").write_str("drop").unwrap();
    skill.child("keep.log").write_str("keep").unwrap();
    skill.child("tracked.log").write_str("tracked").unwrap();

    let outside_target = dir.child("outside.txt");
    outside_target.write_str("outside").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside_target.path(),
        skill.child(".venv").child("bin").child("python").path(),
    )
    .unwrap();
    #[cfg(not(unix))]
    skill
        .child(".venv")
        .child("bin")
        .child("python")
        .write_str("stub")
        .unwrap();

    let run_git = |cwd: &std::path::Path, args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(cwd)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {:?} failed", args);
    };
    run_git(pkg.path(), &["init", "-q"]);
    run_git(pkg.path(), &["config", "user.email", "test@example.com"]);
    run_git(pkg.path(), &["config", "user.name", "Test"]);
    run_git(
        pkg.path(),
        &[
            "add",
            "mars.toml",
            ".gitignore",
            "skills/x/.gitignore",
            "skills/x/SKILL.md",
            "skills/x/keep.log",
        ],
    );
    run_git(pkg.path(), &["add", "-f", "skills/x/tracked.log"]);
    run_git(pkg.path(), &["commit", "-q", "-m", "init"]);

    // 1. Sync a consumer project referencing the dirty local-path git checkout.
    let consumer = dir.child("consumer");
    consumer.create_dir_all().unwrap();
    let pkg_path = pkg.path().to_string_lossy().replace('\\', "/");
    consumer
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".claude\"]\n\n[dependencies.demo-pkg]\npath = \"{pkg_path}\"\n"
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", consumer.path().to_str().unwrap()])
        .assert()
        .success();

    for root in [
        consumer.child(".mars").child("skills").child("x"),
        consumer.child(".claude").child("skills").child("x"),
    ] {
        assert!(root.child("SKILL.md").exists());
        assert!(root.child("tracked.log").exists());
        assert!(root.child("keep.log").exists());
        assert!(root.child(".gitignore").exists());
        assert!(!root.child(".venv").exists());
        assert!(!root.child("node_modules").exists());
        assert!(!root.child("generated.txt").exists());
        assert!(!root.child("local.tmp").exists());
        assert!(!root.child("drop.log").exists());
    }

    // 2. Plugin build sentinel matches a clean git clone.
    let out_dirty = dir.child("out-dirty");
    mars()
        .args([
            "build",
            "plugin",
            pkg.path().to_str().unwrap(),
            "--out",
            out_dirty.path().to_str().unwrap(),
        ])
        .assert()
        .success();
    let built_skill = out_dirty.child("claude").child("skills").child("x");
    assert!(built_skill.child("SKILL.md").exists());
    assert!(built_skill.child("tracked.log").exists());
    assert!(built_skill.child("keep.log").exists());
    assert!(!built_skill.child(".venv").exists());
    assert!(!built_skill.child("node_modules").exists());
    assert!(!built_skill.child("generated.txt").exists());

    let clean_clone = dir.child("clean-clone");
    run_git(
        dir.path(),
        &[
            "clone",
            "-q",
            pkg.path().to_str().unwrap(),
            clean_clone.path().to_str().unwrap(),
        ],
    );
    let out_clean = dir.child("out-clean");
    mars()
        .args([
            "build",
            "plugin",
            clean_clone.path().to_str().unwrap(),
            "--out",
            out_clean.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let dirty_sentinel: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out_dirty.child(".mars-plugin.json")).unwrap())
            .unwrap();
    let clean_sentinel: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out_clean.child(".mars-plugin.json")).unwrap())
            .unwrap();
    assert_eq!(
        dirty_sentinel["inputs_hash"], clean_sentinel["inputs_hash"],
        "dirty work tree and clean clone must produce identical plugin inputs_hash"
    );

    // 3. Same package outside git still follows `.gitignore` (with no built-in default skip list).
    fs::remove_dir_all(pkg.child(".git").path()).unwrap();
    // `dist/run.js` is not in `.gitignore`, so it ships even outside git.
    pkg.child("skills/x/dist/run.js")
        .write_str("console.log('ok');\n")
        .unwrap();
    // A skill named like a common build directory keeps its files.
    let target_skill = pkg.child("skills").child("target");
    target_skill
        .child("SKILL.md")
        .write_str("---\nname: target\ndescription: Named like a build dir\n---\nHi.\n")
        .unwrap();
    target_skill.child("ref.md").write_str("ref").unwrap();
    let consumer_nogit = dir.child("consumer-nogit");
    consumer_nogit.create_dir_all().unwrap();
    consumer_nogit
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".claude\"]\n\n[dependencies.demo-pkg]\npath = \"{pkg_path}\"\n"
        ))
        .unwrap();
    mars()
        .args(["sync", "--root", consumer_nogit.path().to_str().unwrap()])
        .assert()
        .success();

    let nogit_skill = consumer_nogit.child(".mars").child("skills").child("x");
    assert!(nogit_skill.child("SKILL.md").exists());
    // Without git's index, `*.log` in `.gitignore` applies to `tracked.log`; `.venv` and
    // `node_modules` stay ignored by `.gitignore`, while `dist/run.js` (unignored) ships.
    assert!(!nogit_skill.child(".venv").exists());
    assert!(!nogit_skill.child("node_modules").exists());
    assert!(nogit_skill.child("dist/run.js").exists());
    assert!(consumer_nogit.child(".mars/skills/target/ref.md").exists());
}

#[test]
fn gitignored_local_items_still_install() {
    let dir = TempDir::new().unwrap();
    let project = dir.path();
    let run_git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(project)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {:?} failed", args);
    };
    dir.child("mars.toml")
        .write_str("[settings]\ntargets = [\".claude\"]\n")
        .unwrap();
    dir.child(".mars-src/agents/shared.md")
        .write_str("---\nname: shared\ndescription: Committed\n---\nHi.\n")
        .unwrap();
    dir.child(".mars-src/agents/mine.md")
        .write_str("---\nname: mine\ndescription: Personal\n---\nHi.\n")
        .unwrap();
    let personal = dir.child(".mars-src/skills/personal");
    personal
        .child("SKILL.md")
        .write_str("---\nname: personal\ndescription: Personal\n---\nHi.\n")
        .unwrap();
    personal.child("ref.md").write_str("ref").unwrap();
    personal
        .child("node_modules/dep.js")
        .write_str("dep")
        .unwrap();
    personal
        .child("dist/run.js")
        .write_str("console.log('ok');")
        .unwrap();
    dir.child(".gitignore")
        .write_str(".mars-src/agents/mine.md\n.mars-src/skills/personal/\nnode_modules/\n")
        .unwrap();
    run_git(&["init", "-q"]);
    run_git(&[
        "add",
        "mars.toml",
        ".gitignore",
        ".mars-src/agents/shared.md",
    ]);
    run_git(&[
        "-c",
        "user.email=test@example.com",
        "-c",
        "user.name=Test",
        "commit",
        "-q",
        "-m",
        "init",
    ]);

    mars()
        .args(["sync", "--root", project.to_str().unwrap()])
        .assert()
        .success();

    assert!(dir.child(".claude/agents/mine.md").exists());
    let installed = dir.child(".mars/skills/personal");
    assert!(installed.child("ref.md").exists());
    assert!(installed.child("dist/run.js").exists());
    assert!(!installed.child("node_modules").exists());
}

#[test]
fn submodule_skill_and_uninitialized_submodule_work() {
    let dir = TempDir::new().unwrap();
    let run_git = |cwd: &std::path::Path, args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(cwd)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {:?} in {:?} failed", args, cwd);
    };

    let sub_origin = dir.child("sub-origin");
    sub_origin
        .child("SKILL.md")
        .write_str("---\nname: subskill\ndescription: Submodule skill\n---\nHi.\n")
        .unwrap();
    sub_origin.child("guide.md").write_str("guide").unwrap();
    sub_origin
        .child(".gitignore")
        .write_str(".venv/\n")
        .unwrap();
    run_git(sub_origin.path(), &["init", "-q"]);
    run_git(
        sub_origin.path(),
        &["add", "SKILL.md", "guide.md", ".gitignore"],
    );
    run_git(
        sub_origin.path(),
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );

    let pkg = dir.child("pkg");
    pkg.child("mars.toml")
        .write_str(
            r#"[package]
name = "sub-pkg"
version = "0.1.0"
schema = 1
requires-mars = ">=0.20.0"

[plugin]
dir = "plugin"
name = "sub-pkg"
marketplace = "sub-pkg"
description = "Submodule test"
harnesses = ["claude"]
"#,
        )
        .unwrap();
    pkg.child("skills/normal/SKILL.md")
        .write_str("---\nname: normal\ndescription: Normal skill\n---\nHi.\n")
        .unwrap();
    run_git(pkg.path(), &["init", "-q"]);
    run_git(
        pkg.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub_origin.path().to_str().unwrap(),
            "skills/subskill",
        ],
    );
    run_git(pkg.path(), &["add", "mars.toml", "skills/normal/SKILL.md"]);
    run_git(
        pkg.path(),
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );

    // Put an ignored .venv with an escaping symlink inside the initialized submodule skill.
    let sub_venv = pkg.child("skills/subskill/.venv/bin");
    sub_venv.create_dir_all().unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/usr/bin/env", sub_venv.child("python").path()).unwrap();
    #[cfg(not(unix))]
    sub_venv.child("python").write_str("stub").unwrap();

    mars()
        .args(["build", "plugin", pkg.path().to_str().unwrap()])
        .assert()
        .success();
    mars()
        .args(["check", pkg.path().to_str().unwrap()])
        .assert()
        .success();
    assert!(pkg.child("plugin/claude/skills/subskill/guide.md").exists());
    assert!(!pkg.child("plugin/claude/skills/subskill/.venv").exists());

    // A clone with an uninitialized submodule must not recurse infinitely in git_tracked_paths.
    let uninit = dir.child("pkg-uninit");
    run_git(
        dir.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "clone",
            "-q",
            pkg.path().to_str().unwrap(),
            uninit.path().to_str().unwrap(),
        ],
    );
    mars()
        .args(["check", uninit.path().to_str().unwrap()])
        .assert()
        .success();
}

#[test]
fn installed_skills_follow_covering_gitignore_and_ship_tracked_files() {
    let dir = TempDir::new().unwrap();
    let run_git = |cwd: &std::path::Path, args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(cwd)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {:?} in {:?} failed", args, cwd);
    };

    // Package 1: skill with its own `.gitignore` covering `__pycache__/`, plus a second skill
    // covered by the repo root `.gitignore`, plus a skill that force-commits `dist/run.js`.
    let pkg = dir.child("pkg");
    pkg.child("mars.toml")
        .write_str(
            r#"[package]
name = "py-pkg"
version = "0.1.0"
schema = 1
requires-mars = ">=0.20.0"

[plugin]
dir = "plugin"
name = "py-pkg"
marketplace = "py-pkg"
description = "Test package"
harnesses = ["claude"]
"#,
        )
        .unwrap();
    pkg.child(".gitignore")
        .write_str("__pycache__/\ndist/\n")
        .unwrap();
    pkg.child("skills/ai-checker/SKILL.md")
        .write_str("---\nname: ai-checker\ndescription: Checks prose\n---\nHi.\n")
        .unwrap();
    pkg.child("skills/ai-checker/.gitignore")
        .write_str("__pycache__/\n*.pyc\n")
        .unwrap();
    pkg.child("skills/ai-checker/scripts/backends/check.py")
        .write_str("print(1)\n")
        .unwrap();
    pkg.child("skills/ancestor-covered/SKILL.md")
        .write_str(
            "---\nname: ancestor-covered\ndescription: Covered by repo root gitignore\n---\nHi.\n",
        )
        .unwrap();
    pkg.child("skills/ancestor-covered/scripts/run.py")
        .write_str("print(2)\n")
        .unwrap();
    pkg.child("skills/shipped-dist/SKILL.md")
        .write_str("---\nname: shipped-dist\ndescription: Force-commits dist/run.js\n---\nHi.\n")
        .unwrap();
    pkg.child("skills/shipped-dist/dist/run.js")
        .write_str("console.log('shipped');\n")
        .unwrap();
    pkg.child("hooks/py-hook/hook.toml")
        .write_str("schema = 1\nname = \"py-hook\"\nevent = \"session-start\"\ncommand = \"python3 ${MARS_HOOK_DIR}/run.py\"\n")
        .unwrap();
    pkg.child("hooks/py-hook/run.py")
        .write_str("print('hook')\n")
        .unwrap();

    run_git(pkg.path(), &["init", "-q"]);
    run_git(
        pkg.path(),
        &[
            "add",
            "mars.toml",
            ".gitignore",
            "skills/ai-checker",
            "skills/ancestor-covered",
            "skills/shipped-dist/SKILL.md",
            "hooks/py-hook",
        ],
    );
    run_git(
        pkg.path(),
        &["add", "-f", "skills/shipped-dist/dist/run.js"],
    );
    run_git(
        pkg.path(),
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );

    // Package 2 (outside git): skill with NO `.gitignore` initially.
    let pkg_noignore = dir.child("pkg-noignore");
    pkg_noignore
        .child("mars.toml")
        .write_str("[package]\nname = \"plain-pkg\"\nversion = \"0.1.0\"\nschema = 1\n")
        .unwrap();
    pkg_noignore
        .child("skills/no-ignore/SKILL.md")
        .write_str("---\nname: no-ignore\ndescription: No gitignore\n---\nHi.\n")
        .unwrap();
    pkg_noignore
        .child("skills/no-ignore/scripts/backends/run.py")
        .write_str("print(3)\n")
        .unwrap();

    // Consumer installs both packages, plus a third package inside a gitignored `vendor/` folder.
    let consumer = dir.child("consumer");
    consumer.child(".gitignore").write_str("vendor/\n").unwrap();
    consumer
        .child("vendor/vendored-pkg/mars.toml")
        .write_str("[package]\nname = \"vendored-pkg\"\nversion = \"0.1.0\"\nschema = 1\n")
        .unwrap();
    consumer
        .child("vendor/vendored-pkg/skills/vendored-skill/SKILL.md")
        .write_str("---\nname: vendored-skill\ndescription: Inside gitignored vendor/\n---\nHi.\n")
        .unwrap();
    run_git(consumer.path(), &["init", "-q"]);
    run_git(consumer.path(), &["add", ".gitignore"]);
    run_git(
        consumer.path(),
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "commit",
            "-q",
            "-m",
            "init consumer",
        ],
    );

    // Publish / build plugin keeps force-committed `dist/run.js`.
    let out_plugin = dir.child("out-plugin");
    mars()
        .args([
            "build",
            "plugin",
            pkg.path().to_str().unwrap(),
            "--out",
            out_plugin.path().to_str().unwrap(),
        ])
        .assert()
        .success();
    assert!(
        out_plugin
            .child("claude/skills/shipped-dist/dist/run.js")
            .exists(),
        "force-committed dist/run.js must publish"
    );

    let pkg_path = pkg.path().to_str().unwrap().replace('\\', "/");
    let pkg_noignore_path = pkg_noignore.path().to_str().unwrap().replace('\\', "/");
    consumer
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".claude\", \".agy\"]\n\n\
             [dependencies.py-pkg]\npath = \"{pkg_path}\"\n\n\
             [dependencies.plain-pkg]\npath = \"{pkg_noignore_path}\"\n\n\
             [dependencies.vendored-pkg]\npath = \"./vendor/vendored-pkg\"\n"
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", consumer.path().to_str().unwrap()])
        .assert()
        .success();

    assert!(
        consumer
            .child(".claude/skills/vendored-skill/SKILL.md")
            .exists(),
        "a path dependency inside a gitignored vendor/ directory must still install"
    );

    assert!(
        consumer
            .child(".mars/skills/shipped-dist/dist/run.js")
            .exists(),
        "force-committed dist/run.js must install into .mars"
    );
    assert!(
        consumer
            .child(".claude/skills/shipped-dist/dist/run.js")
            .exists(),
        "force-committed dist/run.js must project into .claude"
    );

    // 1. Runtime `__pycache__/*.pyc` inside covered skills (`ai-checker` via skill `.gitignore`,
    //    `ancestor-covered` via repo root `.gitignore`) and unshipped `dist/tmp.js` in
    //    `shipped-dist` produce zero warnings and are never copied to targets.
    consumer
        .child(".mars/skills/ai-checker/scripts/backends/__pycache__/check.cpython-312.pyc")
        .write_str("pyc")
        .unwrap();
    consumer
        .child(".mars/skills/ancestor-covered/scripts/__pycache__/run.cpython-312.pyc")
        .write_str("pyc")
        .unwrap();
    consumer
        .child(".mars/skills/shipped-dist/dist/tmp.js")
        .write_str("tmp")
        .unwrap();
    // Runtime `__pycache__/*.pyc` inside the linked target's hook copy stays clean too.
    consumer
        .child(".claude/hooks/py-hook/__pycache__/run.cpython-312.pyc")
        .write_str("pyc")
        .unwrap();

    let output = mars()
        .args(["sync", "--root", consumer.path().to_str().unwrap()])
        .assert()
        .success()
        .get_output()
        .clone();
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !combined.contains("warning:"),
        "covered runtime files (skills and hook targets) must produce no warnings, got:\n{combined}"
    );
    let doctor_out = mars()
        .args(["doctor", "--root", consumer.path().to_str().unwrap()])
        .assert()
        .success()
        .get_output()
        .clone();
    let doctor_combined = format!(
        "{}{}",
        String::from_utf8_lossy(&doctor_out.stdout),
        String::from_utf8_lossy(&doctor_out.stderr)
    );
    assert!(
        !doctor_combined.contains("divergent"),
        "mars doctor must ignore covered __pycache__ in .claude/hooks/py-hook, got:\n{doctor_combined}"
    );
    assert!(
        !consumer
            .child(".claude/skills/ai-checker/scripts/backends/__pycache__")
            .exists(),
        "ignored __pycache__ must not copy into .claude"
    );
    assert!(
        !consumer
            .child(".agy/skills/ai-checker/scripts/backends/__pycache__")
            .exists(),
        "ignored __pycache__ must not copy into .agy"
    );

    // 2. Same runtime `__pycache__/*.pyc` inside a skill with NO `.gitignore` produces exactly
    //    ONE warning naming `scripts/backends/__pycache__/` and the `__pycache__/` line to add.
    consumer
        .child(".mars/skills/no-ignore/scripts/backends/__pycache__/run.cpython-312.pyc")
        .write_str("pyc")
        .unwrap();
    let output = mars()
        .args(["sync", "--root", consumer.path().to_str().unwrap()])
        .assert()
        .success()
        .get_output()
        .clone();
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let warning_lines: Vec<&str> = combined
        .lines()
        .filter(|line| line.contains("warning:"))
        .collect();
    assert_eq!(
        warning_lines.len(),
        1,
        "expected exactly one warning across .mars, .claude, and .agy; got:\n{combined}"
    );
    assert!(
        warning_lines[0].contains("scripts/backends/__pycache__/")
            && warning_lines[0].contains("`__pycache__/`")
            && warning_lines[0].contains(".gitignore"),
        "warning must name the path and the .gitignore line to add; got: {}",
        warning_lines[0]
    );
    assert!(
        !consumer
            .child(".claude/skills/no-ignore/scripts/backends/__pycache__")
            .exists(),
        "diverged .mars/ files must not copy into .claude"
    );

    // 2b. A skill with a stray unignored file in `.mars/` still installs into a newly linked
    //     target and restores if deleted from `.claude`, without leaking the unshipped `.pyc`.
    std::fs::remove_dir_all(consumer.child(".claude/skills/no-ignore").path()).unwrap();
    mars()
        .args([
            "link",
            ".opencode",
            "--root",
            consumer.path().to_str().unwrap(),
        ])
        .assert()
        .success();
    assert!(
        consumer.child(".claude/skills/no-ignore/SKILL.md").exists(),
        "deleted target copy of a locally modified skill must be restored on sync"
    );
    assert!(
        consumer
            .child(".opencode/skills/no-ignore/SKILL.md")
            .exists(),
        "mars link must install a locally modified skill into the new target"
    );
    assert!(
        !consumer
            .child(".opencode/skills/no-ignore/scripts/backends/__pycache__")
            .exists(),
        "unshipped __pycache__ must not leak into the newly linked target"
    );

    // 2c. If a shipped file (`SKILL.md`) is also edited alongside `__pycache__/`, the warning
    //     names both and does not falsely promise adding `.gitignore` stops the warning.
    let orig_skill_md =
        std::fs::read_to_string(consumer.child(".mars/skills/no-ignore/SKILL.md").path()).unwrap();
    consumer
        .child(".mars/skills/no-ignore/SKILL.md")
        .write_str(&format!("{orig_skill_md}\nLocal edit.\n"))
        .unwrap();
    let both_out = mars()
        .args(["sync", "--root", consumer.path().to_str().unwrap()])
        .assert()
        .success()
        .get_output()
        .clone();
    let both_combined = format!(
        "{}{}",
        String::from_utf8_lossy(&both_out.stdout),
        String::from_utf8_lossy(&both_out.stderr)
    );
    assert!(
        both_combined.contains("`SKILL.md` changed")
            && both_combined.contains("scripts/backends/__pycache__/")
            && !both_combined.contains("to stop this warning"),
        "combined edit + addition warning must name both without promising .gitignore stops it; got:\n{both_combined}"
    );
    consumer
        .child(".mars/skills/no-ignore/SKILL.md")
        .write_str(&orig_skill_md)
        .unwrap();

    // 2d. Adding the suggested `__pycache__/` line to the non-git package's root `.gitignore`
    //     immediately silences the warning on the next sync without `--force`, and also filters
    //     hooks outside git.
    pkg_noignore
        .child(".gitignore")
        .write_str("__pycache__/\n")
        .unwrap();
    pkg_noignore
        .child("hooks/plain-hook/hook.toml")
        .write_str("schema = 1\nname = \"plain-hook\"\nevent = \"session-start\"\ncommand = \"python3 ${MARS_HOOK_DIR}/run.py\"\n")
        .unwrap();
    pkg_noignore
        .child("hooks/plain-hook/run.py")
        .write_str("print('plain')\n")
        .unwrap();
    pkg_noignore
        .child("hooks/plain-hook/__pycache__/stale.pyc")
        .write_str("pyc")
        .unwrap();
    let fixed_out = mars()
        .args(["sync", "--root", consumer.path().to_str().unwrap()])
        .assert()
        .success()
        .get_output()
        .clone();
    let fixed_combined = format!(
        "{}{}",
        String::from_utf8_lossy(&fixed_out.stdout),
        String::from_utf8_lossy(&fixed_out.stderr)
    );
    assert!(
        !fixed_combined.contains("warning:"),
        "adding __pycache__/ to non-git package .gitignore must silence the warning immediately; got:\n{fixed_combined}"
    );
    assert!(
        !consumer
            .child(".claude/hooks/plain-hook/__pycache__")
            .exists(),
        "root .gitignore outside git must exclude hooks/__pycache__ during staging"
    );

    // 3. Editing the force-shipped `dist/run.js` IS detected as a local edit.
    consumer
        .child(".mars/skills/shipped-dist/dist/run.js")
        .write_str("console.log('edited');\n")
        .unwrap();
    let list_out = mars()
        .args([
            "list",
            "--status",
            "--json",
            "--root",
            consumer.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let entries: serde_json::Value = serde_json::from_slice(&list_out).unwrap();
    let status_of = |item: &str| {
        entries
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["item"] == item)
            .and_then(|e| e["status"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    assert_eq!(status_of("skills/ai-checker"), "ok");
    assert_eq!(status_of("skills/ancestor-covered"), "ok");
    assert_eq!(status_of("skills/no-ignore"), "ok");
    assert_eq!(status_of("skills/shipped-dist"), "modified");
}

/// Every reader of a package follows one rule for links (`PackageRoot`).
#[cfg(unix)]
#[test]
fn package_links_install_inside_the_package_and_are_refused_outside_it() {
    let dir = TempDir::new().unwrap();
    dir.child("outside.txt").write_str("outside").unwrap();
    let pkg = dir.child("pkg");
    pkg.child("mars.toml")
        .write_str("[package]\nname = \"demo\"\nversion = \"1.0.0\"\nschema = 1\n")
        .unwrap();
    pkg.child("shared/inside.txt").write_str("inside").unwrap();
    pkg.child("bootstrap/setup/BOOTSTRAP.md")
        .write_str("Set up.\n")
        .unwrap();
    let hidden = pkg.child("bootstrap/setup/.assets");
    hidden.create_dir_all().unwrap();
    std::os::unix::fs::symlink("../../../shared", hidden.child("folder").path()).unwrap();
    std::os::unix::fs::symlink("folder/inside.txt", hidden.child("chain").path()).unwrap();
    let project = dir.child("project");
    project
        .child("mars.toml")
        .write_str("[settings]\ntargets = [\".claude\"]\n\n[dependencies.dep]\npath = \"../pkg\"\n")
        .unwrap();
    let sync = || {
        offline_mars(dir.path())
            .args(["sync", "--root", project.path().to_str().unwrap()])
            .assert()
    };

    sync().success();
    let installed = project.child(".mars/bootstrap/setup/.assets");
    installed.child("folder/inside.txt").assert("inside");
    installed.child("chain").assert("inside");

    std::os::unix::fs::symlink(
        dir.child("outside.txt").path(),
        hidden.child("escape").path(),
    )
    .unwrap();
    sync().code(2).stderr(
        predicate::str::contains("package `dep`: `bootstrap/setup/.assets/escape`")
            .and(predicate::str::contains("outside the package")),
    );
    installed.child("escape").assert(predicate::path::missing());
}

#[cfg(unix)]
#[test]
fn path_source_warns_only_for_a_link_it_installs_nothing_for() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().unwrap();
    let package = dir.child("package");
    package
        .child("skills/a/SKILL.md")
        .write_str("---\nname: a\ndescription: d\n---\n")
        .unwrap();
    package.child(".gitignore").write_str("built.md\n").unwrap();
    package.child("built.md").write_str("built").unwrap();
    symlink("../../built.md", package.child("skills/a/built").path()).unwrap();
    symlink("nowhere", package.child("skills/a/broken").path()).unwrap();
    let project = dir.child("project");
    project
        .child("mars.toml")
        .write_str(
            "[settings]\ntargets = [\".claude\"]\n\n[dependencies.p]\npath = \"../package\"\n",
        )
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("without `skills/a/broken`")
                .and(predicate::str::contains("skills/a/built").not()),
        );
    project.child(".claude/skills/a/built").assert("built");
}
