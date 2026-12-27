//! What `[package.agents.<name>]` in packages and `[agents.<name>.skills]` in config files do to an
//! installed agent, read where people read it: the installed files, the lock and the launch bundle.

mod common;

use assert_cmd::Command;
use assert_fs::TempDir;
use assert_fs::prelude::*;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::Path;

const KB_LEAD: &str =
    "---\ndescription: keeps the KB\nskills:\n  load: [research, prose]\n---\n# KB\n";

/// `base` ships the agent `kb-lead`; `lore` depends on it and has the skills `memory` and `hidden`.
/// `extension` is what `lore`'s `mars.toml` says after `[package]`.
fn workspace(extension: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    let base = create_source(
        &dir,
        "base",
        &[("kb-lead", KB_LEAD)],
        &[("research", &skill("research")), ("prose", &skill("prose"))],
    );
    package(&base, "base", "");
    let hidden = "---\nname: hidden\ndescription: hidden\nmodel-invocable: false\n---\n# hidden\n";
    let lore = create_source(
        &dir,
        "lore",
        &[],
        &[("memory", &skill("memory")), ("hidden", hidden)],
    );
    package(
        &lore,
        "lore",
        &format!("[dependencies.base]\npath = \"../base\"\n{extension}"),
    );
    dir.child("project").create_dir_all().unwrap();
    dir
}

fn skill(name: &str) -> String {
    format!("---\nname: {name}\ndescription: {name}\n---\n# {name}\n")
}

fn package(dir: &Path, name: &str, rest: &str) {
    let manifest =
        format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nschema = 1\n\n{rest}");
    fs::write(dir.join("mars.toml"), manifest).unwrap();
}

/// A project on `lore` with `config` after its dependencies.
fn project(dir: &TempDir, config: &str) {
    dir.child("project/mars.toml")
        .write_str(&format!(
            "[settings]\ntargets = [\".claude\"]\n\n[dependencies.lore]\npath = \"../lore\"\n{config}"
        ))
        .unwrap();
}

/// mars in `dir/<package>`, with `dir/home` as the user folder.
fn mars_in(dir: &TempDir, package: &str) -> Command {
    let root = dir.path().join(package);
    let mut mars = offline_mars(&root);
    mars.env("MARS_HOME", dir.path().join("home"))
        .current_dir(&root);
    mars
}

/// Runs mars in the project. Returns the exit code and all output.
fn run(dir: &TempDir, args: &[&str]) -> (i32, String) {
    let output = mars_in(dir, "project").args(args).output().unwrap();
    let text = [output.stdout, output.stderr].map(|bytes| String::from_utf8(bytes).unwrap());
    (output.status.code().unwrap(), text.concat())
}

fn sync(dir: &TempDir) -> String {
    let (code, output) = run(dir, &["sync"]);
    assert_eq!(code, 0, "{output}");
    output
}

/// The skills a launch of `agent` starts with and offers, and the text it appends.
fn launch(dir: &TempDir, agent: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let output = mars_in(dir, "project")
        .env("PATH", install_logging_harnesses(dir.path()))
        .args(["build", "launch-bundle", "--json", "--agent", agent])
        .args(["--harness", "claude"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    let strings = |value: &Value, key: &str| -> Vec<String> {
        // The bundle leaves out an empty list.
        (value.as_array().into_iter().flatten())
            .map(|entry| entry[key].as_str().unwrap().to_owned())
            .collect()
    };
    (
        strings(&bundle["skills"]["loaded"], "name"),
        strings(&bundle["skills"]["available"], "name"),
        strings(&bundle["append_instructions"], "text"),
    )
}

fn read(dir: &TempDir, path: &str) -> String {
    fs::read_to_string(dir.path().join("project").join(path)).unwrap()
}

const EXTENSION: &str = r#"
[package.agents.kb-lead]
append-instructions = ["...", "Use /memory."]
[package.agents.kb-lead.skills]
load = ["...", "memory", { skill = "prose", drop = true }]
available = ["hidden"]
"#;

#[test]
fn a_package_extends_a_dependencys_agent_in_every_output() {
    let dir = workspace(EXTENSION);
    project(&dir, "");
    sync(&dir);

    let agent = read(&dir, ".mars/agents/kb-lead.md");
    assert!(
        agent.contains("load:\n  - research\n  - memory\n"),
        "{agent}"
    );
    let lock: toml::Value = toml::from_str(&read(&dir, "mars.lock")).unwrap();
    let text = &lock["items"]["agent/kb-lead"]["append_instructions"];
    assert!(text.to_string().contains("Use /memory."), "{text}");
    let native = read(&dir, ".claude/agents/kb-lead.md");
    assert!(native.contains("Use /memory."), "{native}");
    // The agent can load `hidden` only if the harness's copy allows it.
    let hidden = read(&dir, ".claude/skills/hidden/SKILL.md");
    assert!(
        !hidden.contains("disable-model-invocation: true"),
        "{hidden}"
    );
    let (loaded, available, appended) = launch(&dir, "kb-lead");
    assert_eq!(loaded, ["research", "memory"]);
    assert_eq!(available, ["hidden"]);
    assert_eq!(appended, ["Use /memory."]);

    assert_eq!(run(&dir, &["sync", "--frozen"]).0, 0);
    let (code, checked) = run(&dir, &["validate", "--strict"]);
    assert_eq!(code, 0, "{checked}");

    // Only the text changes: no installed `.mars` file does, but the lock and native files must.
    let changed = EXTENSION.replace("Use /memory.", "Read /memory first.");
    let manifest = dir.path().join("lore/mars.toml");
    let updated = fs::read_to_string(&manifest)
        .unwrap()
        .replace(EXTENSION, &changed);
    fs::write(&manifest, updated).unwrap();
    assert_ne!(run(&dir, &["sync", "--frozen"]).0, 0);
    sync(&dir);
    assert_eq!(launch(&dir, "kb-lead").2, ["Read /memory first."]);
    assert!(read(&dir, ".claude/agents/kb-lead.md").contains("Read /memory first."));

    // Dropping the package drops all of it.
    let manifest = dir.path().join("lore/mars.toml");
    let removed = fs::read_to_string(&manifest).unwrap().replace(&changed, "");
    fs::write(&manifest, removed).unwrap();
    sync(&dir);
    assert!(!read(&dir, "mars.lock").contains("append_instructions"));
    let (loaded, available, appended) = launch(&dir, "kb-lead");
    assert_eq!(
        (loaded, available, appended),
        (names(&["research", "prose"]), vec![], vec![])
    );
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// Two packages that don't know each other extend one agent, and the project renames the agent and
/// a skill: each layer still means its own package's items, and the project's first dependency is
/// on top.
#[test]
fn packages_compose_and_follow_renames() {
    let dir = workspace(EXTENSION);
    let craft = create_source(&dir, "craft", &[], &[("tone", &skill("tone"))]);
    package(
        &craft,
        "craft",
        r#"
[dependencies.base]
path = "../base"
[package.agents.kb-lead]
append-instructions = ["...", "Mind /tone."]
[package.agents.kb-lead.skills]
load = ["...", "tone"]
"#,
    );
    project(
        &dir,
        r#"rename = { memory = "canon" }
[dependencies.craft]
path = "../craft"
[dependencies.base]
path = "../base"
rename = { "agents/kb-lead.md" = "agents/librarian.md", research = "dig" }
"#,
    );
    sync(&dir);
    let (loaded, _, appended) = launch(&dir, "librarian");
    assert_eq!(loaded, ["dig", "tone", "canon"]);
    assert_eq!(appended, ["Mind /tone.", "Use /memory."]);
}

#[test]
fn config_files_edit_skills_and_text_over_the_packages() {
    let dir = workspace(EXTENSION);
    create_source(
        &dir,
        "project/.mars-src",
        &[],
        &[("house", &skill("house")), ("notes", &skill("notes"))],
    );
    dir.child("home/config.toml")
        .write_str("[agents.kb-lead.skills]\nload = [\"...\", \"notes\"]\n")
        .unwrap();
    project(
        &dir,
        r#"
[agents.kb-lead]
append-instructions = ["...", "Be brief."]
[agents.kb-lead.skills]
load = ["...", "house", { skill = "memory", drop = true }]
"#,
    );
    sync(&dir);
    let (loaded, available, appended) = launch(&dir, "kb-lead");
    assert_eq!(loaded, ["research", "notes", "house"]);
    assert_eq!(available, ["hidden"]);
    assert_eq!(appended, ["Use /memory.", "Be brief."]);
    let installed = read(&dir, ".mars/agents/kb-lead.md");
    assert!(!installed.contains("house"), "{installed}");
    let (_, why) = run(&dir, &["why", "house"]);
    assert!(why.contains("kb-lead"), "{why}");

    dir.child("project/mars.local.toml")
        .write_str(
            "[agents.kb-lead]\nappend-instructions = \"\"\n\
             [agents.kb-lead.skills]\nload = [\"house\"]\navailable = []\n",
        )
        .unwrap();
    sync(&dir);
    let launched = launch(&dir, "kb-lead");
    assert_eq!(launched, (names(&["house"]), vec![], vec![]));
    // No agent here has `hidden` any more, so the harness must hide it again.
    let hidden = read(&dir, ".claude/skills/hidden/SKILL.md");
    assert!(
        hidden.contains("disable-model-invocation: true"),
        "{hidden}"
    );
}

#[test]
fn a_name_that_matches_nothing_is_said_where_it_was_written() {
    let dir = workspace(
        r#"
[package.agents.kb-laed]
append-instructions = "typo"
[package.agents.kb-lead.skills]
load = ["...", "ghost"]
"#,
    );
    project(
        &dir,
        "[agents.kb-lead.skills]\nload = [\"...\", \"nope\"]\n",
    );
    let output = sync(&dir);
    for expected in [
        "kb-laed",
        "`[package.agents.kb-lead.skills]` (from `lore`) references missing skill `ghost`",
        "`[agents.kb-lead.skills]` in mars.toml references missing skill `nope`",
    ] {
        assert!(output.contains(expected), "{expected}: {output}");
    }
    let (code, checked) = run(&dir, &["check", "../lore"]);
    assert_eq!(code, 1, "{checked}");
    for expected in [
        "package-agent.missing",
        "kb-laed",
        "skill-ref.missing",
        "ghost",
    ] {
        assert!(checked.contains(expected), "{expected}: {checked}");
    }
}

/// `mars.lock` is committed, so what the user's own packages say stays in `machine.lock`.
#[test]
fn a_user_level_packages_text_stays_out_of_the_committed_lock() {
    let dir = workspace(EXTENSION);
    dir.child("home/mars.toml")
        .write_str("[dependencies.lore]\npath = \"../lore\"\n")
        .unwrap();
    dir.child("project/mars.toml")
        .write_str("[settings]\ntargets = [\".claude\"]\n")
        .unwrap();
    let (code, output) = run(&dir, &["--user", "sync"]);
    assert_eq!(code, 0, "{output}");
    sync(&dir);
    let (loaded, _, appended) = launch(&dir, "kb-lead");
    assert_eq!(loaded, ["research", "memory"]);
    assert_eq!(appended, ["Use /memory."]);
    assert!(!read(&dir, "mars.lock").contains("Use /memory."));
    assert!(read(&dir, ".mars/machine.lock").contains("Use /memory."));
}

/// A package's own sync and its plugin carry what it exports.
#[test]
fn a_package_applies_its_own_extension_in_its_sync_and_plugin() {
    let dir = workspace(EXTENSION);
    let lore = dir.path().join("lore");
    mars_in(&dir, "lore").arg("sync").assert().success();
    mars_in(&dir, "lore")
        .args(["build", "plugin", "--out", "out"])
        .assert()
        .success();
    let own = fs::read_to_string(lore.join(".mars/agents/kb-lead.md")).unwrap();
    assert!(own.contains("- memory"), "{own}");
    let plugin = fs::read_to_string(lore.join("out/claude/agents/kb-lead.md")).unwrap();
    assert!(
        plugin.contains("- lore:memory") && plugin.contains("Use /lore:memory."),
        "{plugin}"
    );
}
