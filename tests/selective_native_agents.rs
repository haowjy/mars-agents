mod common;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use std::fs;

use common::*;

const CLAUDE_HARNESS_AGENT: &str = r#"---
name: coder
description: Writes code
harness: claude
model: claude-opus-4-6
---
# Coder
"#;

const MODEL_BOUND_AGENT: &str = r#"---
name: reviewer
description: Reviews code
model: opus
---
# Reviewer
"#;

const CODEX_ONLY_AGENT: &str = r#"---
name: explorer
description: Codex only
harness: codex
model: gpt-5.3-codex
---
# Explorer
"#;

const DUAL_POLICY_AGENT: &str = r#"---
name: policy-picker
description: No default, two backups
model-policies:
  - match:
      alias: sonnet
    override: {}
  - match:
      alias: opus
    override: {}
---
# Policy Picker
"#;

fn lock_has_native_agent(project: &assert_fs::fixture::ChildPath, agent: &str) -> bool {
    let lock = mars_agents::lock::load(&mars_agents::layout::Layout::project(project.path()))
        .expect("load mars.lock");
    lock.installed
        .contains_output(".claude", &format!("agents/{agent}.md"))
}

fn lock_has_codex_native_agent(project: &assert_fs::fixture::ChildPath, agent: &str) -> bool {
    let lock = mars_agents::lock::load(&mars_agents::layout::Layout::project(project.path()))
        .expect("load mars.lock");
    lock.installed
        .contains_output(".codex", &format!("agents/{agent}.toml"))
}

fn claude_native_content(project: &assert_fs::fixture::ChildPath, agent: &str) -> String {
    fs::read_to_string(
        project
            .path()
            .join(".claude/agents")
            .join(format!("{agent}.md")),
    )
    .unwrap()
}

fn sync_project(project: &assert_fs::fixture::ChildPath, meridian_managed: Option<&str>) {
    let mut cmd = offline_mars(project.path().parent().unwrap());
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

fn setup_with_settings(
    dir: &TempDir,
    settings: &str,
    agent_content: &str,
    meridian_managed: Option<&str>,
) -> assert_fs::fixture::ChildPath {
    let source = create_source(dir, "src", &[("coder", agent_content)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    let toml = format!(
        r#"{settings}
[dependencies.src]
path = "{}"
"#,
        source.display().to_string().replace('\\', "/")
    );
    project.child("mars.toml").write_str(&toml).unwrap();
    sync_project(&project, meridian_managed);
    project
}

fn setup_dual_harness_project(
    dir: &TempDir,
    settings: &str,
    meridian_managed: Option<&str>,
) -> assert_fs::fixture::ChildPath {
    let source = create_source(
        dir,
        "src",
        &[
            ("coder", CLAUDE_HARNESS_AGENT),
            ("integration-tester", CODEX_SECONDARY_AGENT),
        ],
        &[],
    );
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"{settings}
[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, meridian_managed);
    project
}

fn write_claude_collision(project: &assert_fs::fixture::ChildPath) {
    fs::create_dir_all(project.path().join(".claude/agents")).unwrap();
    fs::write(
        project.path().join(".claude/agents/coder.md"),
        "# hand-written native\n",
    )
    .unwrap();
}

fn assert_claude_collision_unchanged(project: &assert_fs::fixture::ChildPath) {
    assert_eq!(
        fs::read_to_string(project.path().join(".claude/agents/coder.md")).unwrap(),
        "# hand-written native\n"
    );
    assert!(!lock_has_native_agent(project, "coder"));
}

#[test]
fn selective_copy_mixed_selective_only_qualifying_emitted() {
    let dir = TempDir::new().unwrap();
    let source = create_source(
        &dir,
        "src",
        &[
            ("coder", CLAUDE_HARNESS_AGENT),
            ("explorer", CODEX_ONLY_AGENT),
        ],
        &[],
    );
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = [".claude"]

[settings.native_agents]
harnesses = ["claude"]

[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, Some("1"));

    assert!(project.child(".claude/agents/coder.md").exists());
    assert!(
        !project.child(".claude/agents/explorer.md").exists(),
        "codex-only agent must not be emitted when harnesses is claude"
    );
    assert!(
        !project.child(".claude/agents/explorer.toml").exists(),
        "codex native shape must not appear under .claude for non-qualifying agent"
    );
}

#[test]
fn selective_copy_names_no_model_when_the_agent_has_no_default() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("policy-picker", DUAL_POLICY_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = [".claude"]

[settings.native_agents]
harnesses = ["claude"]

[models.sonnet]
model = "claude-sonnet-4-6"
provider = "anthropic"

[models.opus]
model = "claude-opus-4-6"
provider = "anthropic"

[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, Some("1"));

    let native = claude_native_content(&project, "policy-picker");
    // `meridian spawn` leaves the choice to the harness for an agent with no default, so the
    // copy does too; the backups do not stand in for it.
    assert!(
        !native.contains("model:"),
        "an agent with no default names no model: {native}"
    );
}

#[test]
fn selective_copy_names_the_settings_default_model_when_the_agent_has_none() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("policy-picker", DUAL_POLICY_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = [".claude"]
default_model = "opus"

[settings.native_agents]
harnesses = ["claude"]

[models.sonnet]
model = "claude-sonnet-4-6"
provider = "anthropic"

[models.opus]
model = "claude-opus-4-6"
provider = "anthropic"

[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, Some("1"));

    let native = claude_native_content(&project, "policy-picker");
    assert!(
        native.contains("model: claude-opus-4-6"),
        "`meridian spawn` tries `default_model` first, so the copy names it: {native}"
    );
}

#[test]
fn selective_copy_link_keeps_handwritten_native_collision() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("coder", CLAUDE_HARNESS_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = []

[settings.native_agents]
harnesses = ["claude"]

[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, Some("1"));

    fs::create_dir_all(project.path().join(".claude/agents")).unwrap();
    fs::write(
        project.path().join(".claude/agents/coder.md"),
        "# hand-written native\n",
    )
    .unwrap();

    offline_mars(dir.path())
        .args([
            "link",
            ".claude",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .env("MERIDIAN_MANAGED", "1")
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(project.path().join(".claude/agents/coder.md")).unwrap(),
        "# hand-written native\n",
        "link must not overwrite handwritten native agent without --force"
    );
}

#[test]
fn selective_copy_model_binding_qualifies_without_profile_harness() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("reviewer", MODEL_BOUND_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = [".claude"]

[settings.native_agents]
harnesses = ["claude"]

[models.opus]
model = "claude-opus-4-6"
provider = "anthropic"

[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, Some("1"));

    assert!(
        project
            .child(".claude")
            .child("agents")
            .child("reviewer.md")
            .exists()
    );
}

#[test]
fn sync_uses_effective_native_agents_from_local_override() {
    let dir = TempDir::new().unwrap();
    let project = setup_with_settings(
        &dir,
        r#"
[settings]
targets = [".claude"]
native_agents = { harnesses = [], every_agent = false }
"#,
        CLAUDE_HARNESS_AGENT,
        Some("1"),
    );
    project
        .child("mars.local.toml")
        .write_str("[settings]\nnative_agents = { harnesses = [\"claude\"], every_agent = true }\n")
        .unwrap();
    sync_project(&project, Some("1"));

    assert!(
        project
            .child(".claude")
            .child("agents")
            .child("coder.md")
            .exists(),
        "mars.local.toml native_agents should override the project's"
    );
}

const CODEX_SECONDARY_AGENT: &str = r#"---
name: integration-tester
description: Runs integration tests
harness: codex
model: gpt-5.3-codex
---
# Integration tester
"#;

#[test]
fn link_installs_native_agents_into_the_requested_target() {
    let dir = TempDir::new().unwrap();
    let project = setup_dual_harness_project(
        &dir,
        r#"
[settings]
targets = []

[settings.native_agents]
harnesses = ["claude", "codex"]
"#,
        Some("1"),
    );
    write_claude_collision(&project);

    offline_mars(dir.path())
        .args(["link", ".codex", "--root", project.path().to_str().unwrap()])
        .env("MERIDIAN_MANAGED", "1")
        .assert()
        .success();

    assert!(
        project
            .child(".codex/agents/integration-tester.toml")
            .exists()
    );
    assert_claude_collision_unchanged(&project);

    for (target, expect_codex) in [(".codex", true), (".agents", false)] {
        let dir = TempDir::new().unwrap();
        let project = setup_dual_harness_project(
            &dir,
            r#"
[settings]
targets = []
native_agents = { harnesses = [], every_agent = false }
"#,
            None,
        );
        project
            .child("mars.toml")
            .write_str(&format!(
                r#"
[settings]
targets = []
native_agents = {{ every_agent = true }}

[dependencies.src]
path = "{}"
"#,
                dir.child("src")
                    .path()
                    .display()
                    .to_string()
                    .replace('\\', "/")
            ))
            .unwrap();
        write_claude_collision(&project);

        offline_mars(dir.path())
            .args(["link", target, "--root", project.path().to_str().unwrap()])
            .assert()
            .success();

        if expect_codex {
            assert!(
                project
                    .child(".codex/agents/integration-tester.toml")
                    .exists()
            );
        } else {
            assert!(
                !project
                    .child(".codex/agents/integration-tester.toml")
                    .exists()
            );
            assert!(!lock_has_codex_native_agent(&project, "integration-tester"));
        }
        assert_claude_collision_unchanged(&project);
    }
}

#[test]
fn selective_copy_sync_diff_does_not_materialize_native_or_lock() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("coder", CLAUDE_HARNESS_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = [".claude"]

[settings.native_agents]
harnesses = ["claude"]

[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();

    fs::create_dir_all(project.path().join(".mars/agents")).unwrap();
    fs::write(
        project.path().join(".mars/agents/coder.md"),
        CLAUDE_HARNESS_AGENT,
    )
    .unwrap();

    offline_mars(dir.path())
        .args(["sync", "--diff", "--root", project.path().to_str().unwrap()])
        .env("MERIDIAN_MANAGED", "1")
        .assert()
        .success();

    assert!(
        !project.child(".claude/agents/coder.md").exists(),
        "sync --diff must not write selective native agent artifacts"
    );
    let lock_path = project.path().join("mars.lock");
    assert!(
        !lock_path.exists() || !lock_has_native_agent(&project, "coder"),
        "sync --diff must not persist native agent output records in mars.lock"
    );
}

#[test]
fn link_does_not_persist_local_only_target_overlays() {
    let dir = TempDir::new().unwrap();
    let project = setup_with_settings(
        &dir,
        r#"
[settings]
targets = [".claude"]
"#,
        CLAUDE_HARNESS_AGENT,
        None,
    );
    project
        .child("mars.local.toml")
        .write_str("[settings]\ntargets = [\".claude\", \".codex\"]\n")
        .unwrap();

    offline_mars(dir.path())
        .args([
            "link",
            ".opencode",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .assert()
        .success();

    let mars_toml = fs::read_to_string(project.child("mars.toml").path()).unwrap();
    assert!(
        mars_toml.contains(".opencode"),
        "shared mars.toml should include newly linked target"
    );
    assert!(
        !mars_toml.contains(".codex"),
        "shared mars.toml must not persist mars.local.toml-only targets"
    );
}

#[test]
fn standalone_overlay_model_does_not_leak_into_declared_codex_harness() {
    // E2E regression (thermo-nuclear review): a per-agent overlay model that resolves
    // to a different harness than the agent's authored `harness:` must not be pinned
    // into the declared-harness native file. Here `explorer` is authored harness=codex
    // with `model: gpt-5.3-codex`. Standalone (`every_agent = true`):
    // - `model = "opus"` keeps `gpt-5.3-codex` as backup, so `.claude` carries `opus`
    //   and `.codex` falls back to `gpt-5.3-codex` (never `claude-opus-4-6`).
    // - `models = ["opus"]` replaces the list whole, so `.codex` has no compatible
    //   model and stays model-less (never leaking `claude-opus-4-6`).
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("explorer", CODEX_ONLY_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    let source_path = source.display().to_string().replace('\\', "/");
    let write_config = |overlay_line: &str| {
        project
            .child("mars.toml")
            .write_str(&format!(
                r#"
[settings]
targets = [".claude", ".codex"]

[models.opus]
model = "claude-opus-4-6"
provider = "anthropic"

[agents.explorer]
{overlay_line}

[dependencies.src]
path = "{source_path}"
"#
            ))
            .unwrap();
    };

    write_config(r#"model = "opus""#);
    // Standalone (MERIDIAN_MANAGED unset) -> `every_agent = true`: every agent to every target.
    sync_project(&project, None);

    let claude = claude_native_content(&project, "explorer");
    assert!(
        claude.contains("model: claude-opus-4-6"),
        ".claude copy should carry the overlay (claude-resolving) model: {claude}"
    );

    let codex_path = project.path().join(".codex/agents/explorer.toml");
    assert!(
        codex_path.exists(),
        ".codex copy should still be emitted under `every_agent = true`"
    );
    let codex = fs::read_to_string(&codex_path).unwrap();
    assert!(
        codex.contains("model = \"gpt-5.3-codex\""),
        ".codex copy should fall back to the previous default rather than leaking opus: {codex}"
    );
    assert!(
        !codex.contains("claude-opus-4-6"),
        "overlay claude model must NOT leak into the declared codex harness file: {codex}"
    );

    write_config(r#"models = ["opus"]"#);
    sync_project(&project, None);

    let codex = fs::read_to_string(&codex_path).unwrap();
    assert!(
        !codex.contains("model = "),
        "replacing the list with a claude-only model must leave .codex model-less: {codex}"
    );
}

#[test]
fn selective_copy_steady_state_survives_consecutive_syncs() {
    let dir = TempDir::new().unwrap();
    let project = setup_with_settings(
        &dir,
        r#"
[settings]
targets = [".claude"]

[settings.native_agents]
harnesses = ["claude"]
"#,
        CLAUDE_HARNESS_AGENT,
        Some("1"),
    );
    assert!(
        project
            .child(".claude")
            .child("agents")
            .child("coder.md")
            .exists()
    );
    assert!(lock_has_native_agent(&project, "coder"));

    sync_project(&project, Some("1"));

    assert!(
        project
            .child(".claude")
            .child("agents")
            .child("coder.md")
            .exists(),
        "second selective sync must not delete native agent emitted on first sync"
    );
    assert!(
        lock_has_native_agent(&project, "coder"),
        "second selective sync must keep native agent lock record"
    );
}

#[test]
fn selective_copy_stale_native_removed_when_config_cleared() {
    let dir = TempDir::new().unwrap();
    let project = setup_with_settings(
        &dir,
        r#"
[settings]
targets = [".claude"]

[settings.native_agents]
harnesses = ["claude"]
"#,
        CLAUDE_HARNESS_AGENT,
        Some("1"),
    );
    assert!(
        project
            .child(".claude")
            .child("agents")
            .child("coder.md")
            .exists()
    );

    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = [".claude"]

[dependencies.src]
path = "{}"
"#,
            dir.child("src")
                .path()
                .display()
                .to_string()
                .replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, Some("1"));

    assert!(
        !project
            .child(".claude")
            .child("agents")
            .child("coder.md")
            .exists(),
        "removing native_agents should reconcile stale native agent"
    );
    assert!(
        !lock_has_native_agent(&project, "coder"),
        "stale .claude/agents output record should be removed from mars.lock"
    );
}

#[test]
fn selective_copy_link_materializes_selective_native_agents() {
    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("coder", CLAUDE_HARNESS_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = []

[settings.native_agents]
harnesses = ["claude"]

[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, Some("1"));
    assert!(
        !project
            .child(".claude")
            .child("agents")
            .child("coder.md")
            .exists(),
        "sync without .claude linked should not emit native agent"
    );

    offline_mars(dir.path())
        .args([
            "link",
            ".claude",
            "--root",
            project.path().to_str().unwrap(),
        ])
        .env("MERIDIAN_MANAGED", "1")
        .assert()
        .success();

    assert!(
        project
            .child(".claude")
            .child("agents")
            .child("coder.md")
            .exists(),
        "mars link .claude should materialize selective native agents"
    );
    assert!(
        lock_has_native_agent(&project, "coder"),
        "link should record native agent output in mars.lock"
    );
}

#[test]
fn selective_copy_link_lock_tracks_codex_native_output() {
    const CODEX_AGENT: &str = r#"---
name: explorer
description: Codex explorer
harness: codex
model: gpt-5.3-codex
---
# Explorer
"#;

    let dir = TempDir::new().unwrap();
    let source = create_source(&dir, "src", &[("explorer", CODEX_AGENT)], &[]);
    let project = dir.child("project");
    project.create_dir_all().unwrap();
    project
        .child("mars.toml")
        .write_str(&format!(
            r#"
[settings]
targets = []

[settings.native_agents]
harnesses = ["codex"]

[dependencies.src]
path = "{}"
"#,
            source.display().to_string().replace('\\', "/")
        ))
        .unwrap();
    sync_project(&project, Some("1"));

    offline_mars(dir.path())
        .args(["link", ".codex", "--root", project.path().to_str().unwrap()])
        .env("MERIDIAN_MANAGED", "1")
        .assert()
        .success();

    assert!(
        project.child(".codex/agents/explorer.toml").exists(),
        "mars link .codex should materialize codex native agent"
    );
    assert!(
        lock_has_codex_native_agent(&project, "explorer"),
        "link should record codex native output against canonical .mars owner"
    );
}

#[test]
fn selective_copy_warns_once_when_the_launch_route_does_not_resolve() {
    let dir = TempDir::new().unwrap();
    let project = setup_with_settings(
        &dir,
        r#"
[settings]
targets = [".claude"]

[settings.native_agents]
harnesses = ["claude"]
"#,
        "---\nname: coder\ndescription: Writes code\n---\n# Coder\n",
        Some("1"),
    );
    let toml = project.child("mars.toml");
    let broken = format!(
        "{}\n[agents.coder]\nharness = \"bogus\"\n",
        fs::read_to_string(toml.path()).unwrap()
    );
    toml.write_str(&broken).unwrap();

    let output = offline_mars(dir.path())
        .args(["sync", "--root", project.path().to_str().unwrap()])
        .env("MERIDIAN_MANAGED", "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.matches("gets no native copy").count(),
        1,
        "one warning per agent: {stderr}"
    );
    assert!(
        !stderr.contains("Tried:"),
        "the warning carries the reason only: {stderr}"
    );
}
