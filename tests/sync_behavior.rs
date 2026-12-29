mod common;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use predicates::prelude::*;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

use common::*;

#[test]
fn sync_ignores_dependency_manifest_consumer_visibility_settings() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "source", &[("fixture", "---\n---\n# Fixture")], &[]);
    fs::write(
        source.join("mars.toml"),
        "[package]\nschema=1\nname=\"source\"\nversion=\"0.1.0\"\n[settings]\ntargets=42\n[settings.model_visibility]\ninclude=[\"gpt-5*\"]\n",
    )
    .unwrap();
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "[dependencies.source]\npath=\"{}\"\n",
            portable_path(&source)
        ))
        .unwrap();
    offline_mars(dir.path())
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();
    assert!(project.child(".mars/agents/fixture.md").exists());
}

#[test]
fn sync_diff_does_not_modify_files() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("agent", "# Agent content")], &[]);

    let agents_dir = dir.child("project").child(".mars");
    fs::create_dir_all(dir.child("project").child(".mars").path()).unwrap();
    fs::write(
        dir.child("project").child("mars.toml").path(),
        format!(
            "[dependencies.src]\npath = \"{}\"\n",
            source.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();

    let config_before = fs::read(dir.child("project/mars.toml").path()).unwrap();
    offline_mars(dir.path())
        .args([
            "sync",
            "--diff",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    assert!(!dir.child("project/mars.lock").exists());
    assert_eq!(
        fs::read(dir.child("project/mars.toml").path()).unwrap(),
        config_before
    );

    assert!(!agents_dir.child("agents").child("agent.md").exists());
}

#[test]
fn sync_json_includes_target_outcomes() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[("coder", "# Coder")], &[]);

    mars()
        .args([
            "init",
            ".agents",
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

    let output = mars()
        .args([
            "sync",
            "--json",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();

    let targets = parsed["targets"]
        .as_array()
        .expect("sync --json should include a targets array");
    assert!(!targets.is_empty());
    assert!(targets[0].get("name").is_some());
    assert!(targets[0].get("synced").is_some());
    assert!(targets[0].get("removed").is_some());
}

#[test]
fn sync_materializes_bootstrap_docs_only_to_mars_store_and_removes_cleanly() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[("coder", "# Coder")], &[]);
    let bootstrap_dir = source.join("bootstrap/setup");
    fs::create_dir_all(&bootstrap_dir).unwrap();
    fs::write(bootstrap_dir.join("BOOTSTRAP.md"), "# Setup").unwrap();

    mars()
        .args([
            "init",
            ".claude",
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

    let project = dir.child("project");
    assert_eq!(
        fs::read_to_string(project.path().join(".mars/bootstrap/setup/BOOTSTRAP.md")).unwrap(),
        "# Setup"
    );
    assert!(
        !project
            .path()
            .join(".claude/bootstrap/setup/BOOTSTRAP.md")
            .exists(),
        "package-level bootstrap docs must not copy to native harness dirs"
    );

    fs::remove_file(source.join("bootstrap/setup/BOOTSTRAP.md")).unwrap();
    fs::remove_dir(source.join("bootstrap/setup")).unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    assert!(
        !project.path().join(".mars/bootstrap/setup").exists(),
        "removed bootstrap docs should clean up their containing directory"
    );
}

#[test]
fn sync_keeps_edited_native_skill_projection_when_canonical_is_skipped() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[], &[("planning", "# Base")]);
    let variant_dir = source.join("skills/planning/variants/claude");
    fs::create_dir_all(&variant_dir).unwrap();
    fs::write(variant_dir.join("SKILL.md"), "# Claude").unwrap();

    let project = dir.child("project");
    mars()
        .args([
            "init",
            ".claude",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let native_skill = project
        .child(".claude")
        .child("skills")
        .child("planning")
        .child("SKILL.md");
    assert_eq!(fs::read_to_string(native_skill.path()).unwrap(), "# Claude");

    fs::write(native_skill.path(), "# Locally edited native projection").unwrap();

    mars()
        .args([
            "sync",
            "--no-upgrade-hint",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "warning: target `.claude` has 1 item edited after Mars installed it: `skills/planning`",
        ));

    assert_eq!(
        fs::read_to_string(native_skill.path()).unwrap(),
        "# Locally edited native projection"
    );
}

#[cfg(unix)]
#[test]
fn sync_keeps_symlinked_native_skill_projection() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[], &[("planning", "# Planning")]);
    let project = dir.child("project");

    mars()
        .args([
            "init",
            ".claude",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();
    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let native_skill = project.path().join(".claude/skills/planning");
    let external_skill = dir.path().join("external-planning");
    fs::rename(&native_skill, &external_skill).unwrap();
    std::os::unix::fs::symlink(&external_skill, &native_skill).unwrap();

    mars()
        .args([
            "sync",
            "--no-upgrade-hint",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "warning: target `.claude` has 1 item edited after Mars installed it: `skills/planning`",
        ));

    // A directory the user swapped for a link is theirs: Mars neither writes through it nor
    // replaces it while the package leaves the skill alone.
    assert!(
        fs::symlink_metadata(&native_skill)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn conflict_flow_with_resolve() {
    let dir = TempDir::new().unwrap();
    let source = create_source(
        &dir,
        "base",
        &[("coder", "# Original\nline 2\nline 3\n")],
        &[],
    );

    mars()
        .args([
            "init",
            ".agents",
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

    let mars_installed = dir
        .child("project")
        .child(".mars")
        .child("agents")
        .child("coder.md");
    fs::write(mars_installed.path(), "# Local change\nline 2\nline 3\n").unwrap();

    fs::write(
        source.join("agents").join("coder.md"),
        "# Upstream change\nline 2\nline 3\n",
    )
    .unwrap();

    mars()
        .args([
            "sync",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stderr(predicates::str::contains("local modifications"));

    let content = fs::read_to_string(mars_installed.path()).unwrap();
    assert_eq!(
        content, "# Upstream change\nline 2\nline 3\n",
        "Expected upstream content after overwrite, got: {content}"
    );
}

#[test]
fn add_skips_unmanaged_file_collision() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[("coder", "# Managed coder")], &[]);

    mars()
        .args([
            "init",
            ".agents",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let mars_dir = dir.child("project").child(".mars");
    let user_file = mars_dir.child("agents").child("coder.md");
    fs::create_dir_all(user_file.path().parent().unwrap()).unwrap();
    fs::write(user_file.path(), "# User-authored").unwrap();

    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains("collides with 1 unmanaged path"));

    let content = fs::read_to_string(user_file.path()).unwrap();
    assert_eq!(content, "# User-authored");

    let lock_content =
        fs::read_to_string(dir.child("project").child("mars.lock").path()).unwrap_or_default();
    assert!(
        !lock_content.contains("agents/coder.md"),
        "collision path should not be added to lock: {lock_content}"
    );
}

#[test]
fn sync_force_overwrites_divergent_target() {
    let dir = TempDir::new().unwrap();
    let source = create_source(
        &dir,
        "base",
        &[("coder", "# Original\nline 2\nline 3\n")],
        &[],
    );

    mars()
        .args([
            "init",
            ".agents",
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

    let target_installed = dir
        .child("project")
        .child(".mars")
        .child("agents")
        .child("coder.md");
    fs::write(target_installed.path(), "# Hand-edited content\n").unwrap();

    mars()
        .args([
            "sync",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();
    let content = fs::read_to_string(target_installed.path()).unwrap();
    assert_eq!(
        content, "# Hand-edited content\n",
        "Normal sync should preserve local edit"
    );

    mars()
        .args([
            "sync",
            "--force",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .success();
    let content = fs::read_to_string(target_installed.path()).unwrap();
    assert_eq!(
        content, "# Original\nline 2\nline 3\n",
        "--force should restore canonical content"
    );
}

#[test]
fn sync_frozen_returns_exit_code_two() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[("coder", "# v1")], &[]);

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

    fs::write(source.join("agents").join("coder.md"), "# v2").unwrap();

    mars()
        .args([
            "sync",
            "--frozen",
            "--root",
            dir.child("project").path().to_str().unwrap(),
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--frozen"));
}

#[test]
fn sync_keeps_canonical_skill_bytes_while_native_target_lowers_invocability_fields() {
    let dir = TempDir::new().unwrap();
    let source_skill = "---\nname: planning\ndescription: base skill\nmodel-invocable: false\nuser-invocable: false\n---\n# Base\n";
    let source = create_source(&dir, "base", &[], &[("planning", source_skill)]);

    let project = dir.child("project");
    mars()
        .args(["init", ".codex", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let canonical_skill = project.child(".mars/skills/planning/SKILL.md");
    assert_eq!(
        fs::read_to_string(canonical_skill.path()).unwrap(),
        source_skill
    );

    let native_skill = project.child(".codex/skills/planning/SKILL.md");
    let native_bytes = fs::read_to_string(native_skill.path()).unwrap();
    assert!(!native_bytes.contains("allow_implicit_invocation"));
    assert!(!native_bytes.contains("user-invocable"));
    assert!(!native_bytes.contains("allowed-tools"));
    assert_ne!(native_bytes, source_skill);
}

#[test]
fn sync_mars_local_skill_overlay_overrides_mars_toml() {
    let dir = TempDir::new().unwrap();
    let source_skill = "---\nname: planning\ndescription: base\n---\n# Base\n";
    let source = create_source(&dir, "base", &[], &[("planning", source_skill)]);

    let project = dir.child("project");
    mars()
        .args(["init", ".codex", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[dependencies.base]
path = "{}"

[skills.planning]
description = "Committed overlay"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    project
        .child("mars.local.toml")
        .write_str(
            r#"
[skills.planning]
description = "Local overlay"
"#,
        )
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    let canonical = fs::read_to_string(
        project
            .child(".mars")
            .child("skills")
            .child("planning")
            .child("SKILL.md")
            .path(),
    )
    .unwrap();
    assert!(canonical.contains("description: Local overlay"));
    assert!(!canonical.contains("Committed overlay"));
}

#[test]
fn sync_codex_skill_emits_openai_yaml_sibling_for_explicit_model_invocable_false() {
    let dir = TempDir::new().unwrap();
    let source_skill =
        "---\nname: planning\ndescription: base skill\nmodel-invocable: false\n---\n# Base\n";
    let source = create_source(&dir, "base", &[], &[("planning", source_skill)]);

    let project = dir.child("project");
    mars()
        .args(["init", ".codex", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let openai_yaml = project.child(".codex/skills/planning/agents/openai.yaml");
    assert!(openai_yaml.exists(), "expected Codex agents/openai.yaml");
    let yaml_bytes = fs::read_to_string(openai_yaml.path()).unwrap();
    assert!(yaml_bytes.contains("allow_implicit_invocation: false"));

    let native_skill = project.child(".codex/skills/planning/SKILL.md");
    let native_bytes = fs::read_to_string(native_skill.path()).unwrap();
    assert!(!native_bytes.contains("allow_implicit_invocation"));

    fs::write(
        source.join("skills").join("planning").join("SKILL.md"),
        "---\nname: planning\ndescription: base skill\nmodel-invocable: true\n---\n# Base\n",
    )
    .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    assert!(
        !openai_yaml.exists(),
        "openai.yaml should be removed when model-invocable becomes true"
    );
}

/// The Agents installed decide it on every sync, both ways, with the skill's package unchanged.
#[test]
fn a_hidden_skill_is_loadable_in_a_harness_folder_while_an_agent_lists_it() {
    let dir = TempDir::new().unwrap();
    let hidden = "---\nname: hidden\ndescription: d\nmodel-invocable: false\n---\nBody\n";
    let skills = create_source(&dir, "skills", &[], &[("hidden", hidden)]);
    let project = dir.child("project");
    project
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".claude\", \".codex\", \".opencode\"]\n\
             [dependencies.skills]\npath = \"{}\"\n",
            portable_path(&skills)
        ))
        .unwrap();
    let agent = project.child(".mars-src/agents/worker.md");
    let lists = |skills: &str| {
        agent
            .write_str(&format!(
                "---\nname: worker\ndescription: d\nskills: {skills}\n---\nBody\n"
            ))
            .unwrap();
    };
    let sync = |flag: &str| {
        let mut cmd = offline_mars(dir.path());
        cmd.args(["sync", "--root", project.path().to_str().unwrap()]);
        if !flag.is_empty() {
            cmd.arg(flag);
        }
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };
    let hidden_in_harnesses = || {
        let claude = fs::read_to_string(project.child(".claude/skills/hidden/SKILL.md")).unwrap();
        let codex = project.child(".codex/skills/hidden/agents/openai.yaml");
        let hidden = claude.contains("disable-model-invocation: true");
        assert_eq!(codex.exists(), hidden);
        hidden
    };

    lists("{}");
    let first = sync("");
    assert!(hidden_in_harnesses());
    assert!(first.contains("(invocation)"), "{first}");

    for listing in ["{available: [hidden]}", "{load: [hidden]}"] {
        lists(listing);
        let flipped = sync("");
        assert!(!hidden_in_harnesses(), "{listing}");
        assert!(!flipped.contains("loadable"), "{flipped}");
        assert!(sync("").contains("already up to date"));
        let verbose = sync("--verbose");
        assert!(
            verbose.contains("because agent `worker` needs it"),
            "{verbose}"
        );
        assert!(!verbose.contains("dropped for .opencode"), "{verbose}");
        offline_mars(dir.path())
            .args(["doctor", "--root", project.path().to_str().unwrap()])
            .assert()
            .success()
            .stdout(predicate::str::contains("all checks passed"));

        lists("{}");
        sync("");
        assert!(hidden_in_harnesses(), "after {listing}");
    }
    let canonical = fs::read_to_string(project.child(".mars/skills/hidden/SKILL.md")).unwrap();
    assert_eq!(canonical, hidden);
}

#[test]
fn codex_policy_does_not_claim_a_file_the_user_added_inside_an_installed_skill() {
    let dir = TempDir::new().unwrap();
    let project = dir.child("project");
    project
        .child("mars.toml")
        .write_str("[settings]\ntargets = [\".codex\"]\n")
        .unwrap();
    let skill = project.child(".mars-src/skills/hidden/SKILL.md");
    let text = "---\nname: hidden\ndescription: d\nmodel-invocable: false\n---\nBody\n";
    skill.write_str(text).unwrap();
    let agent = project.child(".mars-src/agents/worker.md");
    agent
        .write_str("---\nname: worker\ndescription: d\nskills: {available: [hidden]}\n---\nBody\n")
        .unwrap();
    let sync = || {
        let mut cmd = offline_mars(dir.path());
        cmd.args(["sync", "--root", project.path().to_str().unwrap()]);
        cmd
    };
    sync().assert().success();

    let policy = project.child(".codex/skills/hidden/agents/openai.yaml");
    let personal = "interface:\n  display_name: Mine\n";
    policy.write_str(personal).unwrap();
    fs::remove_file(agent.path()).unwrap();
    for update in [false, true] {
        if update {
            skill.write_str(&format!("{text}Updated body\n")).unwrap();
        }
        sync()
            .assert()
            .success()
            .stderr(predicate::str::contains("skills/hidden/agents/openai.yaml"));
        assert_eq!(fs::read_to_string(policy.path()).unwrap(), personal);
    }
    // One that already says what Mars would write is no reason to hold the skill back.
    policy
        .write_str("policy:\n  allow_implicit_invocation: false\n")
        .unwrap();
    sync()
        .assert()
        .success()
        .stderr(predicate::str::contains("openai.yaml").not());
    let installed = project.child(".codex/skills/hidden/SKILL.md");
    assert!(
        fs::read_to_string(installed.path())
            .unwrap()
            .contains("Updated body")
    );
}

#[test]
fn sync_codex_projection_omits_allow_implicit_invocation_when_model_invocable_is_absent() {
    let dir = TempDir::new().unwrap();
    let source_skill = "---
name: planning
description: default skill
---
# Default
";
    let source = create_source(&dir, "base", &[], &[("planning", source_skill)]);

    let project = dir.child("project");
    mars()
        .args(["init", ".codex", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let canonical_skill = project.child(".mars/skills/planning/SKILL.md");
    assert_eq!(
        fs::read_to_string(canonical_skill.path()).unwrap(),
        source_skill
    );

    let native_skill = project.child(".codex/skills/planning/SKILL.md");
    let native_bytes = fs::read_to_string(native_skill.path()).unwrap();
    assert!(!native_bytes.contains("allow_implicit_invocation"));
    assert_eq!(native_bytes, source_skill);
}

#[test]
fn sync_native_agent_targets_emit_only_native_agent_artifacts() {
    let dir = TempDir::new().unwrap();
    let codex_agent = r#"---
name: explorer
description: |
  Explorer line one
  Explorer line two
harness: codex
model: gpt-5.3-codex
approval: never
sandbox: workspace-write
tools:
  Bash: allow
  Write: allow
  Edit: allow
---
# Explorer
Use "quotes" and backslashes \\
Keep going.
"#;
    let opencode_agent = r#"---
name: integration-tester
description: Runs integration tests
harness: opencode
model: kimi-k2
tools:
  Bash: allow
  Write: allow
  Edit: allow
  Agent: deny
---
# Integration tester
Run focused integration checks.
"#;
    let source = create_source(
        &dir,
        "base",
        &[
            ("explorer", codex_agent),
            ("integration-tester", opencode_agent),
        ],
        &[],
    );

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    write_cache(
        project.path(),
        vec![json!({
            "id": "gpt-5.5",
            "provider": "OpenAI",
            "release_date": "2026-01-01"
        })],
        &fresh_fetched_at(),
    );
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"[settings]
targets = [".codex", ".opencode"]
native_agents = {{ every_agent = true }}

[dependencies.base]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    mars_for(project.path())
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    assert!(project.child(".mars/agents/explorer.md").exists());
    assert!(project.child(".mars/agents/integration-tester.md").exists());

    let codex_agents_dir = project.child(".codex/agents");
    assert!(codex_agents_dir.exists());
    assert!(!project.child(".codex/agents/explorer.md").exists());
    assert!(
        !project
            .child(".codex/agents/integration-tester.md")
            .exists()
    );
    assert!(project.child(".codex/agents/explorer.toml").exists());
    assert!(
        project
            .child(".codex/agents/integration-tester.toml")
            .exists(),
        "every_agent = true should emit every agent to every configured harness target"
    );

    let codex_toml =
        fs::read_to_string(project.child(".codex/agents/explorer.toml").path()).unwrap();
    let parsed: toml::Value = toml::from_str(&codex_toml).expect("codex TOML should parse");
    assert!(parsed.get("agent").is_none(), "legacy [agent] table leaked");
    assert_eq!(
        parsed.get("name").and_then(|v| v.as_str()),
        Some("explorer")
    );
    assert_eq!(
        parsed.get("approval_policy").and_then(|v| v.as_str()),
        Some("never")
    );
    assert!(
        parsed
            .get("developer_instructions")
            .and_then(|v| v.as_str())
            .is_some(),
        "developer_instructions missing"
    );

    assert!(
        project
            .child(".opencode/agents/integration-tester.md")
            .exists()
    );
    assert!(
        project.child(".opencode/agents/explorer.md").exists(),
        "every_agent = true should emit explorer to opencode even when profile.harness is codex"
    );
    let opencode_native = fs::read_to_string(
        project
            .child(".opencode/agents/integration-tester.md")
            .path(),
    )
    .unwrap();
    assert!(
        !opencode_native.contains("tools:"),
        "native opencode artifact should not include canonical tool lists"
    );
}

#[test]
fn sync_keeps_edited_native_agent_output() {
    let dir = TempDir::new().unwrap();
    let source = create_source(
        &dir,
        "base",
        &[(
            "explorer",
            "---\nname: explorer\ndescription: Explore\nharness: codex\n---\n# Explorer\n",
        )],
        &[],
    );
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".codex\"]\nnative_agents = {{ every_agent = true }}\n\n[dependencies.base]\npath = \"{}\"\n",
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    mars()
        .args([
            "sync",
            "--no-upgrade-hint",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let native_agent = project.child(".codex/agents/explorer.toml");
    fs::write(native_agent.path(), "user edit").unwrap();

    mars()
        .args([
            "sync",
            "--no-upgrade-hint",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "warning: target `.codex` has 1 item edited after Mars installed it: `agents/explorer.toml`",
        ));

    assert_eq!(fs::read(native_agent.path()).unwrap(), b"user edit");
}

#[test]
fn sync_opencode_native_agent_target_emits_opencode_markdown_and_lossiness_warning() {
    let dir = TempDir::new().unwrap();
    let opencode_agent = r#"---
name: opencode-worker
description: OpenCode worker
harness: opencode
model: gpt55
tools:
  mcp(plugin:opencode): allow
model-policies:
  - match: {model: gpt-6}
    override: {effort: low}
harness-overrides:
  codex:
    codex-only: true
  opencode:
    mcp-tools: [plugin:opencode]
    native-config:
      opencode.only: true
---
# OpenCode body
Use OpenCode-native markdown.
"#;
    let source = create_source(&dir, "base", &[("opencode-worker", opencode_agent)], &[]);

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"[settings]
targets = [".opencode"]
native_agents = {{ every_agent = true }}

[dependencies.base]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    assert!(project.child(".mars/agents/opencode-worker.md").exists());
    assert!(
        project
            .child(".opencode/agents/opencode-worker.md")
            .exists()
    );
    assert!(!project.child(".pi/agents/opencode-worker.md").exists());
    assert!(!project.child(".codex/agents/opencode-worker.toml").exists());

    let opencode_native =
        fs::read_to_string(project.child(".opencode/agents/opencode-worker.md").path()).unwrap();
    assert!(opencode_native.contains("name: opencode-worker"));
    assert!(
        !opencode_native.contains("model:"),
        "with no loaded catalog Mars writes no model, and OpenCode gets no bare token: {opencode_native}"
    );
    assert!(opencode_native.contains("# OpenCode body"));
    assert!(
        opencode_native.contains("mcp-tools") && opencode_native.contains("opencode.only"),
        "the opencode override block is written to the OpenCode file: {opencode_native}"
    );
    assert!(
        !opencode_native.contains("codex-only"),
        "another harness's override block must not reach OpenCode: {opencode_native}"
    );
}

#[test]
fn sync_suppresses_dependency_model_alias_conflict_when_local_overlay_defines_alias() {
    let dir = TempDir::new().unwrap();

    let dep_a = create_source(&dir, "dep-a", &[("a", "---\n---\n# A\n")], &[]);
    fs::write(
        dep_a.join("mars.toml"),
        r#"[package]
schema = 1
name = "dep-a"
version = "0.1.0"

[models.shared]
harness = "codex"
model = "gpt-5"
"#,
    )
    .unwrap();

    let dep_b = create_source(&dir, "dep-b", &[("b", "---\n---\n# B\n")], &[]);
    fs::write(
        dep_b.join("mars.toml"),
        r#"[package]
schema = 1
name = "dep-b"
version = "0.1.0"

[models.shared]
harness = "codex"
model = "gpt-5.1"
"#,
    )
    .unwrap();

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"[dependencies.dep-a]
path = "{}"

[dependencies.dep-b]
path = "{}"
"#,
            dep_a.display().to_string().replace('\\', "/"),
            dep_b.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    project
        .child("mars.local.toml")
        .write_str(
            r#"[models.shared]
harness = "codex"
model = "gpt-5-local"
"#,
        )
        .unwrap();

    let output = mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "sync should succeed, stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        !stderr.contains("model-alias-conflict"),
        "diagnostic code should be suppressed when local overlay owns the alias: {stderr}"
    );
    assert!(
        !stderr.contains("model alias `shared` defined by both"),
        "local [models.shared] overlay should suppress dependency alias conflict diagnostics: {stderr}"
    );
}

#[test]
fn sync_persists_dependency_model_aliases_in_consumer_declaration_order() {
    let dir = TempDir::new().unwrap();
    let dep_a = create_source(&dir, "dep-a", &[("a", "---\n---\n# A\n")], &[]);
    fs::write(
        dep_a.join("mars.toml"),
        r#"[package]
schema = 1
name = "dep-a"
version = "0.1.0"

[models.shared]
harness = "codex"
model = "gpt-a"
"#,
    )
    .unwrap();
    let dep_b = create_source(&dir, "dep-b", &[("b", "---\n---\n# B\n")], &[]);
    fs::write(
        dep_b.join("mars.toml"),
        r#"[package]
schema = 1
name = "dep-b"
version = "0.1.0"

[models.shared]
harness = "codex"
model = "gpt-b"
"#,
    )
    .unwrap();

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"[dependencies.dep-b]
path = "{}"

[dependencies.dep-a]
path = "{}"
"#,
            dep_b.display().to_string().replace('\\', "/"),
            dep_a.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    mars()
        .args([
            "sync",
            "--no-refresh-models",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    write_cache(
        project.path(),
        vec![
            json!({
                "id": "gpt-a",
                "provider": "OpenAI",
                "release_date": "2026-01-01"
            }),
            json!({
                "id": "gpt-b",
                "provider": "OpenAI",
                "release_date": "2026-01-01"
            }),
        ],
        &fresh_fetched_at(),
    );
    let output = mars()
        .env("MARS_CACHE_DIR", cache_dir(project.path()))
        .args([
            "--json",
            "models",
            "aliases",
            "--no-refresh-models",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "models aliases should succeed, stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let shared = stdout["aliases"]
        .as_array()
        .expect("models aliases should include aliases")
        .iter()
        .find(|alias| alias["name"].as_str() == Some("shared"))
        .expect("shared dependency alias should be listed");
    assert_eq!(
        shared["model_id"].as_str(),
        Some("gpt-b"),
        "the dependency declared first in mars.toml should win persisted alias conflicts: {stdout}"
    );
}

#[test]
fn sync_installs_the_base_skill_when_a_dependency_variant_is_malformed() {
    let dir = TempDir::new().unwrap();
    let base_skill =
        "---\nname: planning\ndescription: base skill\nmodel-invocable: false\n---\n# Base\n";
    let source = create_source(&dir, "base", &[], &[("planning", base_skill)]);
    let malformed_variant =
        "---\nname: ignored\ndescription: malformed variant\nmetadata: [\n---\n# Claude broken\n";
    let variant_dir = source.join("skills/planning/variants/claude");
    fs::create_dir_all(&variant_dir).unwrap();
    fs::write(variant_dir.join("SKILL.md"), malformed_variant).unwrap();

    let project = dir.child("project");
    mars()
        .args([
            "init",
            ".claude",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let add_output = mars()
        .args([
            "add",
            source.to_str().unwrap(),
            "--root",
            project.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        add_output.status.success(),
        "sync with malformed skill frontmatter should still succeed"
    );

    let native_skill = project
        .child(".claude")
        .child("skills")
        .child("planning")
        .child("SKILL.md");
    assert_eq!(
        fs::read_to_string(native_skill.path()).unwrap(),
        "---\nname: planning\ndescription: base skill\ndisable-model-invocation: true\n---\n# Base\n",
        "the target gets the base skill, its restriction included, never the variant's bytes"
    );

    assert!(
        String::from_utf8(add_output.stderr)
            .unwrap()
            .contains("`variants/claude/SKILL.md` cannot be read"),
        "expected sync stderr to name the variant that was not used"
    );
}

#[test]
fn upgrade_then_sync_keeps_upgraded_transitive_lock_and_content() {
    let dir = TempDir::new().unwrap();

    let shared = create_git_package(
        &dir,
        "shared",
        &[("agents/shared.md", "# Shared v1.0.0\n")],
        "v1.0.0",
    );

    let base_manifest = format!(
        r#"[package]
schema = 1
name = "base"
version = "1.0.0"

[dependencies.shared]
url = "{shared_url}"
version = "^1.0"
"#,
        shared_url = shared.url
    );
    let base = create_git_package(
        &dir,
        "base",
        &[
            ("mars.toml", base_manifest.as_str()),
            ("agents/base.md", "---\n---\n# Base\n"),
        ],
        "v1.0.0",
    );

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"[dependencies.base]
url = "{base_url}"
version = "v1.0.0"
"#,
            base_url = base.url
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();
    assert_eq!(
        lock_dependency_version(project.path(), "shared"),
        Some("v1.0.0".to_string())
    );

    add_tagged_release(
        &shared.repo_path,
        "v1.1.0",
        &[("agents/shared.md", "# Shared v1.1.0\n")],
    );
    mars()
        .args(["upgrade", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();
    assert_eq!(
        lock_dependency_version(project.path(), "shared"),
        Some("v1.1.0".to_string()),
        "upgrade should advance transitive lock entry"
    );
    assert_eq!(
        fs::read_to_string(project.path().join(".mars/agents/shared.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "# Shared v1.1.0\n"
    );

    // Introduce a newer tag; plain sync replays the upgraded lock offline without checking remotes.
    add_tagged_release(
        &shared.repo_path,
        "v1.2.0",
        &[("agents/shared.md", "# Shared v1.2.0\n")],
    );
    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    // `mars upgrade --diff` previews the upgrade without modifying the lock or installed files.
    mars()
        .args([
            "upgrade",
            "--diff",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "would move shared v1.1.0 → v1.2.0 (transitive)",
        ));

    assert_eq!(
        lock_dependency_version(project.path(), "shared"),
        Some("v1.1.0".to_string()),
        "plain sync and upgrade --diff should retain transitive version selected by upgrade"
    );
    assert_eq!(
        fs::read_to_string(project.path().join(".mars/agents/shared.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "# Shared v1.1.0\n",
        "plain sync should keep installed content from the locked upgraded transitive version"
    );
}

#[test]
fn upgrade_bump_mutates_only_direct_mars_toml_dependencies() {
    let dir = TempDir::new().unwrap();

    let shared = create_git_package(
        &dir,
        "shared",
        &[("agents/shared.md", "# Shared v1.0.0\n")],
        "v1.0.0",
    );

    let base_manifest_v1 = format!(
        r#"[package]
schema = 1
name = "base"
version = "1.0.0"

[dependencies.shared]
url = "{shared_url}"
version = "^1.0"
"#,
        shared_url = shared.url
    );
    let base = create_git_package(
        &dir,
        "base",
        &[
            ("mars.toml", base_manifest_v1.as_str()),
            ("agents/base.md", "---\n---\n# Base v1.0.0\n"),
        ],
        "v1.0.0",
    );

    add_tagged_release(
        &shared.repo_path,
        "v1.1.0",
        &[("agents/shared.md", "# Shared v1.1.0\n")],
    );

    let base_manifest_v1_1 = format!(
        r#"[package]
schema = 1
name = "base"
version = "1.1.0"

[dependencies.shared]
url = "{shared_url}"
version = "^1.0"
"#,
        shared_url = shared.url
    );
    add_tagged_release(
        &base.repo_path,
        "v1.1.0",
        &[
            ("mars.toml", base_manifest_v1_1.as_str()),
            ("agents/base.md", "---\n---\n# Base v1.1.0\n"),
        ],
    );

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"[dependencies.base]
url = "{base_url}"
version = "v1.0.0"
"#,
            base_url = base.url
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    mars()
        .args([
            "upgrade",
            "--bump",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let mars_toml_raw = fs::read_to_string(project.path().join("mars.toml")).unwrap();
    let mars_toml: toml::Value = toml::from_str(&mars_toml_raw).unwrap();
    let dependencies = mars_toml
        .get("dependencies")
        .and_then(toml::Value::as_table)
        .expect("mars.toml should contain dependencies table");

    assert_eq!(
        dependencies
            .get("base")
            .and_then(|entry| entry.get("version"))
            .and_then(toml::Value::as_str),
        Some("v1.1.0"),
        "upgrade --bump should update direct dependency constraints to resolved tags"
    );
    assert!(
        dependencies.get("shared").is_none(),
        "upgrade --bump must not add transitive-only dependencies to mars.toml"
    );
    assert_eq!(
        lock_dependency_version(project.path(), "shared"),
        Some("v1.1.0".to_string()),
        "shared remains transitive and locked without becoming a direct mars.toml dependency"
    );
}

struct GitPackage {
    repo_path: PathBuf,
    url: String,
}

fn create_git_package(
    dir: &TempDir,
    name: &str,
    files: &[(&str, &str)],
    initial_tag: &str,
) -> GitPackage {
    let repo_path = dir.path().join(name);
    fs::create_dir_all(&repo_path).unwrap();
    run_git(&repo_path, &["init", "."]);
    run_git(&repo_path, &["config", "user.name", "Mars Test"]);
    run_git(&repo_path, &["config", "user.email", "mars@example.com"]);

    for (relative_path, content) in files {
        let file_path = repo_path.join(relative_path);
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(file_path, content).unwrap();
    }

    run_git(&repo_path, &["add", "."]);
    run_git(&repo_path, &["commit", "-m", "initial"]);
    run_git(&repo_path, &["tag", initial_tag]);

    GitPackage {
        url: file_git_url(&repo_path),
        repo_path,
    }
}

fn add_tagged_release(repo_path: &Path, tag: &str, files: &[(&str, &str)]) {
    for (relative_path, content) in files {
        let file_path = repo_path.join(relative_path);
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(file_path, content).unwrap();
    }

    run_git(repo_path, &["add", "."]);
    run_git(repo_path, &["commit", "-m", tag]);
    run_git(repo_path, &["tag", tag]);
}

fn run_git(cwd: &Path, args: &[&str]) {
    if let Err(err) = mars_agents::platform::process::run_git(args, cwd, "sync-behavior git helper")
    {
        panic!("git command failed: git {}\nerror: {err}", args.join(" "));
    }
}

fn file_git_url(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    if normalized.starts_with('/') {
        format!("file://{normalized}")
    } else {
        format!("file:///{normalized}")
    }
}

fn lock_dependency_version(project_root: &Path, source_name: &str) -> Option<String> {
    let lock_raw = fs::read_to_string(project_root.join("mars.lock")).unwrap();
    let lock: toml::Value = toml::from_str(&lock_raw).unwrap();
    lock.get("dependencies")
        .and_then(|deps| deps.get(source_name))
        .and_then(|dep| dep.get("version"))
        .and_then(toml::Value::as_str)
        .map(ToOwned::to_owned)
}

#[test]
fn sync_preserves_handwritten_opencode_agents_when_lock_only_tracks_mars() {
    let dir = TempDir::new().unwrap();
    let source = create_source(
        &dir,
        "base",
        &[("design-lead", "# Design lead from Mars")],
        &[],
    );

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"[settings]
targets = [".opencode"]
native_agents = {{ harnesses = [], every_agent = false }}

[dependencies.base]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    fs::create_dir_all(project.child(".opencode/agents").path()).unwrap();
    fs::write(
        project
            .child(".opencode/agents/opencode-only-test.md")
            .path(),
        "# custom\n",
    )
    .unwrap();
    fs::write(
        project.child(".opencode/agents/design-lead.md").path(),
        "# hand-written\n",
    )
    .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    assert!(
        project
            .child(".opencode/agents/opencode-only-test.md")
            .exists()
    );
    assert!(project.child(".opencode/agents/design-lead.md").exists());
    assert_eq!(
        fs::read_to_string(project.child(".opencode/agents/design-lead.md").path()).unwrap(),
        "# hand-written\n"
    );
}

#[test]
fn sync_preserves_handwritten_opencode_agent_that_would_get_a_native_file() {
    let dir = TempDir::new().unwrap();
    let source = create_source(
        &dir,
        "base",
        &[("design-lead", "# Design lead from Mars")],
        &[],
    );

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"[settings]
targets = [".opencode"]
native_agents = {{ every_agent = true }}

[dependencies.base]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    // A genuinely unmanaged, user-authored agent uses a name mars does not emit.
    // Under `every_agent = true`, mars owns every *source* agent name on every
    // configured target, so an edit to design-lead.md is managed drift that sync
    // restores. Unmanaged-collision protection only guards non-source names.
    fs::create_dir_all(project.child(".opencode/agents").path()).unwrap();
    fs::write(
        project.child(".opencode/agents/handwritten-only.md").path(),
        "# hand-written\n",
    )
    .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(project.child(".opencode/agents/handwritten-only.md").path()).unwrap(),
        "# hand-written\n"
    );
    assert!(project.child(".opencode/agents/design-lead.md").exists());
}

#[test]
fn link_leaves_an_unmanaged_collision_without_force() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[], &[("planning", "# Planning from Mars")]);

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "[dependencies.base]\npath = \"{}\"\n",
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    fs::create_dir_all(project.child(".agents/skills/planning").path()).unwrap();
    fs::write(
        project.child(".agents/skills/planning/SKILL.md").path(),
        "# hand-written\n",
    )
    .unwrap();

    mars()
        .args([
            "link",
            ".agents",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(project.child(".agents/skills/planning/SKILL.md").path()).unwrap(),
        "# hand-written\n"
    );
}

#[test]
fn link_force_adopts_unmanaged_collision_and_records_lock() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "base", &[], &[("planning", "# Planning from Mars")]);

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "[dependencies.base]\npath = \"{}\"\n",
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    fs::create_dir_all(project.child(".agents/skills/planning").path()).unwrap();
    fs::write(
        project.child(".agents/skills/planning/SKILL.md").path(),
        "# hand-written\n",
    )
    .unwrap();

    mars()
        .args([
            "link",
            ".agents",
            "--force",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(project.child(".agents/skills/planning/SKILL.md").path()).unwrap(),
        "# Planning from Mars"
    );

    let lock = mars_agents::lock::load(&mars_agents::layout::Layout::project(project.path()))
        .unwrap()
        .installed;
    assert!(lock.contains_output(".agents", "skills/planning"));
}

#[test]
fn sync_claude_native_agent_omits_unrecognized_tool_and_keeps_mcp_wire_identifier() {
    let dir = TempDir::new().unwrap();
    let agent = r#"---
name: custom-tools-agent
description: Agent with unknown custom tools
harness: claude
tools:
  '*': deny
  my_custom_tool: allow
  mcp__server__Tool: allow
---
# Custom tools agent
"#;
    let source = create_source(&dir, "base", &[("custom-tools-agent", agent)], &[]);

    let project = dir.child("project");
    mars()
        .args([
            "init",
            ".claude",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = [".claude"]
native_agents = {{ every_agent = true }}

[dependencies.base]
path = "{}"
dialect = "mars-native"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    let sync = mars()
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        sync.status.success(),
        "sync failed: {:?}\nstderr: {}",
        sync.status,
        String::from_utf8_lossy(&sync.stderr)
    );

    let claude_native = fs::read_to_string(
        project
            .child(".claude")
            .child("agents")
            .child("custom-tools-agent.md")
            .path(),
    )
    .unwrap();
    assert!(
        !claude_native.contains("MyCustomTool") && !claude_native.contains("my_custom_tool"),
        "claude native agent must not guess a name for an unrecognized tool: {claude_native}"
    );
    assert!(
        claude_native.contains("- mcp__server__Tool"),
        "claude native agent should preserve mcp__ wire identifier verbatim: {claude_native}"
    );
}

#[test]
fn sync_installs_only_the_token_servers_directory_and_keeps_its_entry() {
    let dir = TempDir::new().unwrap();
    let source = dir.child("source");
    source.create_dir_all().unwrap();
    source
        .child("mars.toml")
        .write_str("[package]\nschema = 1\nname = \"source\"\nversion = \"1.0.0\"\n")
        .unwrap();
    source.child("mcp/echo").create_dir_all().unwrap();
    source
        .child("mcp/echo/mcp.toml")
        .write_str(
            "visibility = \"exported\"\ncommand = \"node\"\nargs = [\"${MARS_MCP_DIR}/server.js\"]\n",
        )
        .unwrap();
    source
        .child("mcp/echo/server.js")
        .write_str("console.log(1)\n")
        .unwrap();
    source.child("mcp/plain").create_dir_all().unwrap();
    source
        .child("mcp/plain/mcp.toml")
        .write_str("visibility = \"exported\"\ncommand = \"npx\"\nargs = [\"-y\", \"plain\"]\n")
        .unwrap();

    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".claude\"]\n[dependencies.source]\npath = \"{}\"\n",
            portable_path(&source)
        ))
        .unwrap();
    let user_copy = project.child(".claude/mcp/plain/keep.txt");
    user_copy.write_str("user content").unwrap();

    offline_mars(dir.path())
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();

    let entry: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(project.child(".mcp.json").path()).unwrap())
            .unwrap();
    let installed = project.child(".claude/mcp/echo/server.js");
    // Mars canonicalizes the root; on Windows the temp dir may be an 8.3 short path.
    let canonical_installed = dunce::canonicalize(installed.path()).unwrap();
    assert_eq!(
        entry["mcpServers"]["echo"]["args"][0],
        json!(portable_path(&canonical_installed)),
        "the token server's entry must name the installed directory"
    );
    assert!(installed.exists());
    assert_eq!(
        entry["mcpServers"]["plain"]["command"], "npx",
        "a token-free server registers its entry without installing a directory"
    );

    let lock = fs::read_to_string(project.child("mars.lock").path()).unwrap();
    assert!(
        lock.contains("mcp-server/echo@claude"),
        "the token server's directory must be lock-owned per target:\n{lock}"
    );
    assert!(
        lock.contains("dest_path = \"mcp/echo\""),
        "the token server's target output must be recorded:\n{lock}"
    );

    user_copy.assert("user content");
    assert!(!project.child(".claude/mcp/plain/mcp.toml").exists());
}

/// A project with a local MCP server and hook, synced to `targets`.
fn project_with_config_entries(dir: &TempDir, targets: &str) -> assert_fs::fixture::ChildPath {
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!("[settings]\ntargets = {targets}\n"))
        .unwrap();
    project
        .child("mcp/srv/mcp.toml")
        .write_str("command = \"node\"\n")
        .unwrap();
    project
        .child("hooks/audit/hook.toml")
        .write_str("[targets.\".claude\"]\n")
        .unwrap();
    project
        .child("hooks/audit/claude.json")
        .write_str(r#"{"SessionStart":[{"hooks":[{"type":"command","command":"true"}]}]}"#)
        .unwrap();
    project
}

fn sync_project(
    dir: &TempDir,
    project: &assert_fs::fixture::ChildPath,
) -> assert_cmd::assert::Assert {
    offline_mars(dir.path())
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .assert()
        .success()
}

#[test]
fn sync_removes_what_a_target_the_config_no_longer_names_had() {
    let dir = TempDir::new().unwrap();
    let project = project_with_config_entries(&dir, "['.claude', '.opencode']");
    sync_project(&dir, &project);
    assert!(project.child(".claude/hooks/audit/hook.toml").exists());
    // The user's own keys sit beside Mars's in both shared files.
    project
        .child(".mcp.json")
        .write_str(r#"{"mcpServers":{"mine":{"command":"x"},"srv":{"command":"node","args":[]}}}"#)
        .unwrap();
    let settings = project.child(".claude/settings.local.json");
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(settings.path()).unwrap()).unwrap();
    value["theme"] = "mine".into();
    settings.write_str(&value.to_string()).unwrap();

    project
        .child("mars.toml")
        .write_str("[settings]\ntargets = ['.opencode']\n")
        .unwrap();
    sync_project(&dir, &project).stdout(predicate::str::contains(
        "what Mars installed in .claude, which `targets` no longer names",
    ));
    assert!(!project.child(".claude/hooks/audit").exists());
    let mcp = fs::read_to_string(project.child(".mcp.json").path()).unwrap();
    assert!(
        mcp.contains("\"mine\"") && !mcp.contains("\"srv\""),
        "{mcp}"
    );
    let settings = fs::read_to_string(settings.path()).unwrap();
    assert!(
        settings.contains("\"theme\"") && !settings.contains("SessionStart"),
        "{settings}"
    );
    let lock = fs::read_to_string(project.child("mars.lock").path()).unwrap();
    assert!(!lock.contains("\".claude\""), "{lock}");
    sync_project(&dir, &project).stdout(predicate::str::contains("already up to date"));
}

#[test]
fn sync_keeps_a_hook_entry_the_user_edited_in_a_dropped_target() {
    let dir = TempDir::new().unwrap();
    let project = project_with_config_entries(&dir, "['.claude', '.opencode']");
    sync_project(&dir, &project);
    let settings = project.child(".claude/settings.local.json");
    let edited = fs::read_to_string(settings.path())
        .unwrap()
        .replace("\"true\"", "\"edited\"");
    settings.write_str(&edited).unwrap();

    project
        .child("mars.toml")
        .write_str("[settings]\ntargets = ['.opencode']\n")
        .unwrap();
    sync_project(&dir, &project).stderr(predicate::str::contains("config-divergence"));
    assert_eq!(fs::read_to_string(settings.path()).unwrap(), edited);
    sync_project(&dir, &project).stdout(predicate::str::contains("already up to date"));
}

/// What 0.37 left in `.cursor`: a copy of each `.claude` skill, recorded in the lock.
fn give_cursor_the_claude_skills(project: &assert_fs::fixture::ChildPath) {
    let mut lock =
        mars_agents::lock::load(&mars_agents::layout::Layout::project(project.path())).unwrap();
    for item in lock
        .installed
        .items
        .values_mut()
        .chain(lock.shared.items.values_mut())
    {
        let claude: Vec<_> = item
            .outputs
            .iter()
            .filter(|output| output.target_root == ".claude")
            .cloned()
            .collect();
        for output in claude {
            let dest = output.dest_path.as_str().to_string();
            let from = project.path().join(".claude").join(&dest);
            let to = project.path().join(".cursor").join(&dest);
            fs::create_dir_all(&to).unwrap();
            fs::copy(from.join("SKILL.md"), to.join("SKILL.md")).unwrap();
            item.outputs
                .push(mars_agents::lock::OutputRecord::installed(
                    ".cursor".to_string(),
                    output.dest_path.clone(),
                    output.installed_checksum().unwrap().clone(),
                ));
        }
    }
    mars_agents::lock::write(&mars_agents::layout::Layout::project(project.path()), &lock).unwrap();
}

#[test]
fn a_retired_target_the_config_still_names_keeps_its_records() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    sync_project(&dir, &project);
    give_cursor_the_claude_skills(&project);
    let lock = fs::read(project.child("mars.lock").path()).unwrap();
    project
        .child("mars.toml")
        .write_str("[settings]\ntargets = ['.claude', '.cursor']\n")
        .unwrap();
    sync_project(&dir, &project).stderr(predicate::str::contains("a target Mars no longer writes"));
    assert!(project.child(".claude/skills/review/SKILL.md").exists());
    assert!(project.child(".cursor/skills/review/SKILL.md").exists());
    assert_eq!(fs::read(project.child("mars.lock").path()).unwrap(), lock);
}

#[test]
fn taking_a_retired_target_out_of_the_config_removes_what_it_had() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude', '.cursor']");
    sync_project(&dir, &project);
    give_cursor_the_claude_skills(&project);
    project
        .child("mars.toml")
        .write_str("[settings]\ntargets = ['.claude']\n")
        .unwrap();
    sync_project(&dir, &project);
    assert!(!project.child(".cursor").exists());
    assert!(project.child(".claude/skills/review/SKILL.md").exists());
    assert!(
        lock_outputs(&project)
            .iter()
            .flat_map(|(_, outputs)| outputs)
            .all(|(target, _)| target != ".cursor")
    );
}

#[test]
fn frozen_sync_refuses_to_remove_a_dropped_target() {
    let dir = TempDir::new().unwrap();
    let project = project_with_config_entries(&dir, "['.claude', '.opencode']");
    sync_project(&dir, &project);
    project
        .child("mars.toml")
        .write_str("[settings]\ntargets = ['.opencode']\n")
        .unwrap();
    offline_mars(dir.path())
        .args([
            "sync",
            "--frozen",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .failure();
    assert!(project.child(".claude/hooks/audit/hook.toml").exists());
}

#[test]
fn unlink_keeps_the_records_of_hooks_other_targets_cannot_run() {
    let dir = TempDir::new().unwrap();
    let project = dir.child("project");
    project
        .child("mars.toml")
        .write_str("[settings]\ntargets = ['.claude', '.codex', '.pi', '.opencode']\n")
        .unwrap();
    project
        .child("hooks/audit/run.sh")
        .write_str("#!/bin/sh\n")
        .unwrap();
    project
        .child("hooks/audit/hook.toml")
        .write_str(
            "[[hooks.Notification]]\n[[hooks.Notification.hooks]]\ntype = \"command\"\ncommand = \"echo n\"\n",
        )
        .unwrap();
    sync_project(&dir, &project);
    let records = |lock: &str| lock.matches("outputs = []").count();
    let before = records(&fs::read_to_string(project.child("mars.lock").path()).unwrap());
    assert!(
        before >= 2,
        "the hook only `.claude` can run leaves records"
    );

    offline_mars(dir.path())
        .args([
            "unlink",
            ".opencode",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();
    let after = records(&fs::read_to_string(project.child("mars.lock").path()).unwrap());
    assert_eq!(
        after,
        before - 1,
        "unlink drops only the unlinked target's record"
    );
}

fn lock_outputs(project: &assert_fs::fixture::ChildPath) -> Vec<(String, Vec<(String, String)>)> {
    let lock: toml::Value =
        toml::from_str(&fs::read_to_string(project.child("mars.lock").path()).unwrap()).unwrap();
    lock["items"]
        .as_table()
        .unwrap()
        .iter()
        .map(|(key, item)| {
            let outputs = item["outputs"].as_array().into_iter().flatten();
            let pairs = outputs.map(|o| {
                (
                    o["target_root"].as_str().unwrap().to_string(),
                    o["dest_path"].as_str().unwrap().to_string(),
                )
            });
            (key.clone(), pairs.collect())
        })
        .collect()
}

/// Takes `.claude` out of `mars.toml` by hand, as the first of two `targets` entries.
fn leave_claude_unmanaged(project: &assert_fs::fixture::ChildPath) {
    let path = project.child("mars.toml");
    let text = fs::read_to_string(path.path()).unwrap();
    assert!(text.contains("'.claude', "));
    path.write_str(&text.replace("'.claude', ", "")).unwrap();
}

fn project_with_skills(dir: &TempDir, targets: &str) -> assert_fs::fixture::ChildPath {
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!("[settings]\ntargets = {targets}\n"))
        .unwrap();
    for name in ["review", "extra"] {
        project
            .child(format!(".mars-src/skills/{name}/SKILL.md"))
            .write_str(&format!("---\nname: {name}\ndescription: d\n---\nBody\n"))
            .unwrap();
    }
    project
}

#[test]
fn a_deleted_item_repeats_no_warning_while_a_target_is_unmanaged() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude', '.codex']");
    project
        .child(".mars-src/agents/coder.md")
        .write_str("---\nname: coder\ndescription: d\nskills: [nosuch]\n---\nBody\n")
        .unwrap();
    sync_project(&dir, &project);
    leave_claude_unmanaged(&project);
    sync_project(&dir, &project);
    fs::remove_dir_all(project.child(".mars-src/skills/extra").path()).unwrap();
    for _ in 0..2 {
        sync_project(&dir, &project).stderr(predicate::str::contains("nosuch").not());
    }
    assert!(
        lock_outputs(&project)
            .iter()
            .all(|(_, outputs)| !outputs.is_empty()),
        "no item is left without an output"
    );
}

#[test]
fn link_drops_an_item_whose_last_output_it_removes() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude', '.codex']");
    sync_project(&dir, &project);
    leave_claude_unmanaged(&project);
    sync_project(&dir, &project);
    fs::remove_dir_all(project.child(".mars-src/skills/extra").path()).unwrap();
    sync_project(&dir, &project);

    offline_mars(dir.path())
        .args([
            "link",
            ".claude",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();
    let items = lock_outputs(&project);
    assert!(items.iter().all(|(_, o)| !o.is_empty()), "{items:?}");
    assert!(!items.iter().any(|(key, _)| key == "skill/extra"));
}

#[test]
fn doctor_skips_the_mars_copies_of_an_unmanaged_target() {
    let dir = TempDir::new().unwrap();
    let project = project_with_config_entries(&dir, "['.claude', '.opencode']");
    sync_project(&dir, &project);
    leave_claude_unmanaged(&project);
    sync_project(&dir, &project);
    for copies in [".mars/hooks", ".mars/mcp"] {
        let _ = fs::remove_dir_all(project.child(copies).path());
    }

    let out = offline_mars(dir.path())
        .args(["doctor", "--root", project.path().to_str().unwrap()])
        .assert()
        .success()
        .get_output()
        .clone();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!all.contains("item-missing"), "{all}");
}

#[test]
fn resolve_updates_the_mars_output_and_outputs_stay_sorted() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.opencode', '.claude']");
    sync_project(&dir, &project);
    for (key, outputs) in lock_outputs(&project) {
        let mut sorted = outputs.clone();
        sorted.sort();
        assert_eq!(
            outputs, sorted,
            "{key}: outputs are written in sorted order"
        );
    }
    let checksums = || {
        let lock: toml::Value =
            toml::from_str(&fs::read_to_string(project.child("mars.lock").path()).unwrap())
                .unwrap();
        lock["items"]["skill/review"]["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| {
                (
                    o["target_root"].as_str().unwrap().to_string(),
                    o["installed_checksum"].as_str().unwrap().to_string(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = checksums();

    project
        .child(".mars/skills/review/SKILL.md")
        .write_str("---\nname: review\ndescription: d\n---\nEdited\n")
        .unwrap();
    offline_mars(dir.path())
        .args(["resolve", "--root", project.path().to_str().unwrap()])
        .assert()
        .success();
    let after = checksums();
    for ((root, old), (_, new)) in before.iter().zip(&after) {
        assert_eq!(
            root != ".mars",
            old == new,
            "{root}: {before:?} -> {after:?}"
        );
    }
}

#[test]
fn a_user_level_agent_naming_a_skill_nothing_ships_warns_once_and_syncs() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    // `offline_mars` points `MARS_HOME` here.
    let user = dir.child(".mars/test-env/mars-home");
    user.child(".mars-src/agents/helper.md")
        .write_str("---\nname: helper\ndescription: d\nskills: [work__meridian]\n---\nBody\n")
        .unwrap();
    offline_mars(dir.path())
        .args(["--user", "sync"])
        .assert()
        .success();
    sync_project(&dir, &project).stderr(predicate::str::contains(
        "agent `helper` (from `user level`) references missing skill `work__meridian`",
    ));
    sync_project(&dir, &project).stderr(predicate::str::contains("work__meridian").not());
}

#[test]
fn user_level_copies_renamed_within_their_layer_still_yield_to_the_project() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    // `review` is the project's own skill; two user-level packages both ship one.
    let user = dir.child(".mars/test-env/mars-home");
    let mut deps = String::new();
    for name in ["ua", "ub"] {
        let package = dir.child(name);
        package
            .child("mars.toml")
            .write_str(&format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nschema = 1\n"
            ))
            .unwrap();
        package
            .child("skills/review/SKILL.md")
            .write_str("---\nname: review\ndescription: d\n---\nUser copy\n")
            .unwrap();
        deps.push_str(&format!(
            "[dependencies.{name}]\npath = \"{}\"\n",
            package.path().display().to_string().replace('\\', "/")
        ));
    }
    user.child("mars.toml").write_str(&deps).unwrap();
    offline_mars(dir.path())
        .args(["--user", "sync"])
        .assert()
        .success();

    sync_project(&dir, &project).stderr(
        predicate::str::contains("skill `review` from ua (user level)").or(
            predicate::str::contains("skill `review` from ub (user level)"),
        ),
    );
    let skills: Vec<String> = fs::read_dir(project.child(".claude/skills").path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        skills.iter().all(|name| !name.starts_with("review_")),
        "a renamed user-level copy reached the project: {skills:?}"
    );
}

/// Deleting `.mars/` loses the record of an agent file Mars wrote for this machine; its listing in
/// Mars's `info/exclude` block still marks it as Mars's, so the file is not adopted as the
/// project's own, and a hand edit is saved before the copy is replaced.
#[test]
fn a_listed_agent_file_without_a_record_is_not_adopted_and_its_edit_is_saved() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    run_git(project.path(), &["init", "-q"]);
    let user = dir.child(".mars/test-env/mars-home");
    user.child(".mars-src/agents/helper.md")
        .write_str("---\nname: helper\ndescription: d\n---\nUser copy\n")
        .unwrap();
    offline_mars(dir.path())
        .args(["--user", "sync"])
        .assert()
        .success();
    sync_project(&dir, &project);

    let native = project.child(".claude/agents/helper.md");
    native
        .write_str("---\nname: helper\ndescription: d\n---\nHand edit\n")
        .unwrap();
    fs::remove_dir_all(project.child(".mars").path()).unwrap();
    sync_project(&dir, &project).stderr(predicate::str::contains("local modifications"));

    let lock = fs::read_to_string(project.child("mars.lock").path()).unwrap();
    assert!(!lock.contains("helper"), "adopted into mars.lock: {lock}");
    assert!(
        fs::read_to_string(native.path())
            .unwrap()
            .contains("User copy")
    );
    let conflicts = project.child(".mars/conflicts");
    let saved: Vec<String> = fs::read_dir(conflicts.path())
        .unwrap()
        .filter_map(|run| {
            fs::read_to_string(run.unwrap().path().join(".claude/agents/helper.md")).ok()
        })
        .collect();
    assert!(
        saved.iter().any(|body| body.contains("Hand edit")),
        "{saved:?}"
    );
}

#[test]
fn a_user_level_package_brings_its_list_without_touching_the_project_lock() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    let path = |package: &str| {
        dir.child(package)
            .path()
            .display()
            .to_string()
            .replace('\\', "/")
    };
    let agent = |package: &str, name: &str| {
        dir.child(package)
            .child(format!("agents/{name}.md"))
            .write_str(&format!("---\nname: {name}\ndescription: d\n---\nBody\n"))
            .unwrap();
    };
    agent("base", "listed");
    agent("base", "projects");
    agent("base", "unlisted");
    agent("writing", "writer");
    let header =
        |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nschema = 1\n");
    dir.child("base/mars.toml")
        .write_str(&header("base"))
        .unwrap();
    dir.child("writing/mars.toml")
        .write_str(&format!(
            "{}[dependencies.base]\npath = \"{}\"\nagents = [\"listed\"]\n",
            header("writing"),
            path("base")
        ))
        .unwrap();
    dir.child(".mars/test-env/mars-home/mars.toml")
        .write_str(&format!(
            "[dependencies.writing]\npath = \"{}\"\n",
            path("writing")
        ))
        .unwrap();
    offline_mars(dir.path())
        .args(["--user", "sync"])
        .assert()
        .success();

    let manifest = project.child("mars.toml");
    let own = fs::read_to_string(manifest.path()).unwrap();
    manifest
        .write_str(&format!(
            "{own}\n[dependencies.base]\npath = \"{}\"\nagents = [\"projects\"]\n",
            path("base")
        ))
        .unwrap();
    sync_project(&dir, &project);

    for (name, installed) in [
        ("listed", true),
        ("projects", true),
        ("writer", true),
        ("unlisted", false),
    ] {
        assert_eq!(
            project
                .child(format!(".mars/agents/{name}.md"))
                .path()
                .exists(),
            installed,
            "{name}"
        );
    }
    let lock = fs::read_to_string(project.child("mars.lock").path()).unwrap();
    assert!(lock.contains("agent/projects"), "{lock}");
    assert!(!lock.contains("agent/listed"), "{lock}");
}

#[test]
fn project_version_conflict_does_not_change_user_level_package_version() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    let commit = |repo: &Path, message: &str, tag: &str| {
        run_git(repo, &["add", "-A"]);
        run_git(
            repo,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-q",
                "-m",
                message,
            ],
        );
        run_git(repo, &["tag", tag]);
    };

    let base = dir.child("repos/base");
    fs::create_dir_all(base.path()).unwrap();
    run_git(base.path(), &["init", "-q", "-b", "main"]);
    base.child("mars.toml")
        .write_str("[package]\nname = \"base\"\nversion = \"1.0.0\"\nschema = 1\n")
        .unwrap();
    base.child("skills/sbase/SKILL.md")
        .write_str("---\nname: sbase\ndescription: v1.0.0\n---\nv1.0.0\n")
        .unwrap();
    commit(base.path(), "v1.0.0", "v1.0.0");

    base.child("mars.toml")
        .write_str("[package]\nname = \"base\"\nversion = \"1.1.0\"\nschema = 1\n")
        .unwrap();
    base.child("skills/sbase/SKILL.md")
        .write_str("---\nname: sbase\ndescription: v1.1.0\n---\nv1.1.0\n")
        .unwrap();
    commit(base.path(), "v1.1.0", "v1.1.0");

    let base_url = file_git_url(base.path());
    let make_dep_repo = |name: &str, constraint: &str| {
        let repo = dir.child(format!("repos/{name}"));
        fs::create_dir_all(repo.path()).unwrap();
        run_git(repo.path(), &["init", "-q", "-b", "main"]);
        repo.child("mars.toml")
            .write_str(&format!(
                "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nschema = 1\n\n[dependencies.base]\nurl = \"{base_url}\"\nversion = \"{constraint}\"\n"
            ))
            .unwrap();
        commit(repo.path(), "v1.0.0", "v1.0.0");
        file_git_url(repo.path())
    };
    let uw_url = make_dep_repo("uw", ">=1.0.0");
    let pa_url = make_dep_repo("pa", ">=1.0.0");
    let pb_url = make_dep_repo("pb", "=1.0.0");

    let user = dir.child(".mars/test-env/mars-home");
    user.child("mars.toml")
        .write_str(&format!(
            "[dependencies.uw]\nurl = \"{uw_url}\"\nversion = \">=1.0.0\"\n"
        ))
        .unwrap();
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    offline_mars(dir.path())
        .env("PATH", &path_env)
        .args(["--user", "sync"])
        .assert()
        .success();
    assert_eq!(
        lock_dependency_version(user.path(), "base").as_deref(),
        Some("v1.1.0")
    );

    let manifest = project.child("mars.toml");
    let own = fs::read_to_string(manifest.path()).unwrap();
    manifest
        .write_str(&format!(
            "{own}\n[dependencies.pa]\nurl = \"{pa_url}\"\nversion = \">=1.0.0\"\n\n[dependencies.pb]\nurl = \"{pb_url}\"\nversion = \">=1.0.0\"\n"
        ))
        .unwrap();
    offline_mars(dir.path())
        .env("PATH", &path_env)
        .args(["sync", "--root"])
        .arg(project.path())
        .assert()
        .success();

    assert_eq!(
        lock_dependency_version(project.path(), "base").as_deref(),
        Some("v1.0.0")
    );
    let machine_raw = fs::read_to_string(project.child(".mars/machine.lock").path()).unwrap();
    let machine: toml::Value = toml::from_str(&machine_raw).unwrap();
    let user_base_version = machine
        .get("dependencies")
        .and_then(|deps| deps.get("_user-base"))
        .and_then(|dep| dep.get("version"))
        .and_then(toml::Value::as_str);
    assert_eq!(
        user_base_version,
        Some("v1.1.0"),
        "project version conflict leaked into _user-base:\n{machine_raw}"
    );
}

#[test]
fn project_agent_does_not_pull_filtered_out_skill_from_user_level_package() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    let path = |package: &str| {
        dir.child(package)
            .path()
            .display()
            .to_string()
            .replace('\\', "/")
    };

    dir.child("upkg/mars.toml")
        .write_str("[package]\nname = \"upkg\"\nversion = \"0.1.0\"\nschema = 1\n")
        .unwrap();
    dir.child("upkg/agents/u.md")
        .write_str("---\nname: u\ndescription: user agent\n---\nBody\n")
        .unwrap();
    dir.child("upkg/skills/secret/SKILL.md")
        .write_str("---\nname: secret\ndescription: secret skill\n---\nSecret\n")
        .unwrap();

    dir.child("ppkg/mars.toml")
        .write_str("[package]\nname = \"ppkg\"\nversion = \"0.1.0\"\nschema = 1\n")
        .unwrap();
    dir.child("ppkg/agents/n.md")
        .write_str("---\nname: n\ndescription: project agent\nskills: [secret]\n---\nBody\n")
        .unwrap();

    dir.child(".mars/test-env/mars-home/mars.toml")
        .write_str(&format!(
            "[dependencies.upkg]\npath = \"{}\"\nagents = [\"u\"]\n",
            path("upkg")
        ))
        .unwrap();
    offline_mars(dir.path())
        .args(["--user", "sync"])
        .assert()
        .success();

    let manifest = project.child("mars.toml");
    let own = fs::read_to_string(manifest.path()).unwrap();
    manifest
        .write_str(&format!(
            "{own}\n[dependencies.ppkg]\npath = \"{}\"\n",
            path("ppkg")
        ))
        .unwrap();
    sync_project(&dir, &project).stderr(predicate::str::contains(
        "agent `n` (from `ppkg`) references missing skill `secret`",
    ));

    assert!(
        !project.child(".mars/skills/secret").path().exists(),
        "filtered-out user skill was installed in .mars/skills"
    );
    assert!(
        !project.child(".claude/skills/secret").path().exists(),
        "filtered-out user skill was installed in .claude/skills"
    );
}

/// A skill only the user level supplies works on this machine and nowhere else, so the project's
/// agent is reported; a project copy that gives way to the user level's own is still the project's.
#[test]
fn project_agent_using_a_skill_only_the_user_level_supplies_warns() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    let user = dir.child(".mars/test-env/mars-home/.mars-src");
    user.child("skills/outlining/SKILL.md")
        .write_str("---\nname: outlining\ndescription: d\n---\nUser\n")
        .unwrap();
    user.child("agents/mine.md")
        .write_str("---\nname: mine\ndescription: d\nskills: [outlining]\n---\nBody\n")
        .unwrap();
    offline_mars(dir.path())
        .args(["--user", "sync"])
        .assert()
        .success();
    project
        .child(".mars-src/agents/editor.md")
        .write_str("---\nname: editor\ndescription: d\nskills: [outlining]\n---\nBody\n")
        .unwrap();
    sync_project(&dir, &project).stderr(
        predicate::str::contains(
            "agent `editor` uses skill `outlining`, which only your user level supplies",
        )
        .and(predicate::str::contains("agent `mine`").not()),
    );

    dir.child("ppkg/mars.toml")
        .write_str("[package]\nname = \"ppkg\"\nversion = \"0.1.0\"\nschema = 1\n")
        .unwrap();
    dir.child("ppkg/skills/outlining/SKILL.md")
        .write_str("---\nname: outlining\ndescription: d\n---\nProject\n")
        .unwrap();
    let manifest = project.child("mars.toml");
    let own = fs::read_to_string(manifest.path()).unwrap();
    manifest
        .write_str(&format!(
            "{own}\n[dependencies.ppkg]\npath = \"{}\"\n",
            dir.child("ppkg")
                .path()
                .display()
                .to_string()
                .replace('\\', "/")
        ))
        .unwrap();
    sync_project(&dir, &project);
    offline_mars(dir.path())
        .args(["validate", "--root"])
        .arg(project.path())
        .assert()
        .stderr(predicate::str::contains("which only your").not())
        .stdout(predicate::str::contains("which only your").not());

    // The user level's packages give way to the project's, until the project drops its own.
    fs::remove_dir_all(user.child("skills/outlining").path()).unwrap();
    dir.child("upkg/skills/outlining/SKILL.md")
        .write_str("---\nname: outlining\ndescription: d\n---\nUser package\n")
        .unwrap();
    let upkg = dir.child("upkg").path().display().to_string();
    dir.child(".mars/test-env/mars-home/mars.toml")
        .write_str(&format!(
            "[dependencies.upkg]\npath = \"{}\"\n",
            upkg.replace('\\', "/")
        ))
        .unwrap();
    offline_mars(dir.path())
        .args(["--user", "sync"])
        .assert()
        .success();
    sync_project(&dir, &project).stderr(predicate::str::contains("which only your").not());
    manifest.write_str(&own).unwrap();
    sync_project(&dir, &project).stderr(predicate::str::contains(
        "agent `editor` uses skill `outlining`, which only your upkg (user level) supplies",
    ));
    sync_project(&dir, &project).stderr(predicate::str::contains("which only your").not());
}

#[test]
fn user_mars_src_manifest_dependencies_are_ignored_in_project_sync() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    let z = dir.child("repos/z");
    fs::create_dir_all(z.path()).unwrap();
    run_git(z.path(), &["init", "-q", "-b", "main"]);
    z.child("skills/zs/SKILL.md")
        .write_str("---\nname: zs\ndescription: z skill\n---\nBody\n")
        .unwrap();
    run_git(z.path(), &["add", "-A"]);
    run_git(
        z.path(),
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            "v1.0.0",
        ],
    );
    run_git(z.path(), &["tag", "v1.0.0"]);

    let user = dir.child(".mars/test-env/mars-home");
    user.child("mars.toml").write_str("[settings]\n").unwrap();
    user.child(".mars-src/skills/us/SKILL.md")
        .write_str("---\nname: us\ndescription: user skill\n---\nBody\n")
        .unwrap();
    user.child(".mars-src/mars.toml")
        .write_str(&format!(
            "[package]\nschema = 1\nname = \"uself\"\nversion = \"1.0.0\"\n\n[dependencies.z]\nurl = \"{}\"\nversion = \">=1.0.0\"\n",
            file_git_url(z.path())
        ))
        .unwrap();

    let path_env = std::env::var_os("PATH").unwrap_or_default();
    offline_mars(dir.path())
        .env("PATH", &path_env)
        .args(["--user", "sync"])
        .assert()
        .success();

    offline_mars(dir.path())
        .env("PATH", &path_env)
        .args(["sync", "--root"])
        .arg(project.path())
        .assert()
        .success();

    assert!(project.child(".claude/skills/us/SKILL.md").path().is_file());
    assert!(!project.child(".claude/skills/zs").path().exists());
    assert!(!project.child(".mars/skills/zs").path().exists());
}

#[test]
fn host_bundle_manifest_dependencies_are_ignored_and_frozen_stays_frozen() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    let hd = dir.child("repos/hd");
    fs::create_dir_all(hd.path()).unwrap();
    run_git(hd.path(), &["init", "-q", "-b", "main"]);
    hd.child("agents/ha.md")
        .write_str("---\nname: ha\ndescription: v1\n---\nv1 body\n")
        .unwrap();
    run_git(hd.path(), &["add", "-A"]);
    run_git(
        hd.path(),
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            "v1.0.0",
        ],
    );
    run_git(hd.path(), &["tag", "v1.0.0"]);

    let bundle = dir.child("bundle");
    bundle
        .child("agents/hmain.md")
        .write_str("---\nname: hmain\ndescription: host agent\n---\nHost body\n")
        .unwrap();
    bundle
        .child("mars.toml")
        .write_str(&format!(
            "[package]\nschema = 1\nname = \"hbundle\"\nversion = \"1.0.0\"\n\n[dependencies.hd]\nurl = \"{}\"\nversion = \">=1.0.0\"\n",
            file_git_url(hd.path())
        ))
        .unwrap();

    let path_env = std::env::var_os("PATH").unwrap_or_default();
    offline_mars(dir.path())
        .env("PATH", &path_env)
        .args([
            "sync",
            "--provided-root",
            &format!("host@1.0={}", bundle.path().display()),
            "--root",
        ])
        .arg(project.path())
        .assert()
        .success();

    assert!(project.child(".claude/agents/hmain.md").path().is_file());
    assert!(!project.child(".claude/agents/ha.md").path().exists());

    hd.child("agents/ha.md")
        .write_str("---\nname: ha\ndescription: v2\n---\nv2 body\n")
        .unwrap();
    run_git(hd.path(), &["add", "-A"]);
    run_git(
        hd.path(),
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            "v2.0.0",
        ],
    );
    run_git(hd.path(), &["tag", "v2.0.0"]);

    offline_mars(dir.path())
        .env("PATH", &path_env)
        .args(["sync", "--frozen", "--root"])
        .arg(project.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("already up to date"));
    assert!(!project.child(".claude/agents/ha.md").path().exists());
}

#[test]
fn user_level_resolution_failure_names_user_level_without_frozen() {
    let dir = TempDir::new().unwrap();
    let project = project_with_skills(&dir, "['.claude']");
    let uw = dir.child("repos/uw");
    fs::create_dir_all(uw.path()).unwrap();
    run_git(uw.path(), &["init", "-q", "-b", "main"]);
    uw.child("mars.toml")
        .write_str(
            "[package]\nschema = 1\nname = \"uw\"\nversion = \"1.0.0\"\nrequires-mars = \">=99.0.0\"\n",
        )
        .unwrap();
    uw.child("skills/uws/SKILL.md")
        .write_str("---\nname: uws\ndescription: uw skill\n---\nBody\n")
        .unwrap();
    run_git(uw.path(), &["add", "-A"]);
    run_git(
        uw.path(),
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            "v1.0.0",
        ],
    );
    run_git(uw.path(), &["tag", "v1.0.0"]);

    let user = dir.child(".mars/test-env/mars-home");
    user.child("mars.toml")
        .write_str(&format!(
            "[dependencies.uw]\nurl = \"{}\"\nversion = \">=1.0.0\"\n",
            file_git_url(uw.path())
        ))
        .unwrap();

    let path_env = std::env::var_os("PATH").unwrap_or_default();
    offline_mars(dir.path())
        .env("PATH", &path_env)
        .args(["--user", "sync", "--ignore-requires-mars"])
        .assert()
        .success();

    let assert = offline_mars(dir.path())
        .env("PATH", &path_env)
        .args(["sync", "--root"])
        .arg(project.path())
        .assert()
        .code(2);
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("user level:"),
        "expected user level attribution:\n{stderr}"
    );
    assert!(
        stderr.contains("mars --user sync"),
        "expected user-level fix command:\n{stderr}"
    );
    assert!(
        !stderr.contains("--frozen"),
        "plain sync should not mention --frozen:\n{stderr}"
    );
}
