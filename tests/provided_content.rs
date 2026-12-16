mod common;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use std::fs;
use std::path::Path;

use common::{mars, offline_mars};

/// A host bundle and a package that both provide the hook `guard`, the MCP server `meridian` and
/// the skill `probe__meridian`.
fn write_bundle(root: &Path, with_package_manifest: bool) {
    let write = |path: &str, content: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    };
    if with_package_manifest {
        write(
            "mars.toml",
            "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nschema = 1\n",
        );
    }
    write(
        "hooks/guard/hook.toml",
        "visibility = \"exported\"\n[targets.\".agy\"]\nnative-hook = \"agy.json\"\n",
    );
    write("hooks/guard/agy.json", "{\"PreToolUse\":[]}");
    write("hooks/guard/run.sh", "echo guard\n");
    write(
        "mcp/meridian/mcp.toml",
        "command = \"node\"\nargs = [\"server.js\"]\nvisibility = \"exported\"\n",
    );
    write(
        "skills/probe__meridian/SKILL.md",
        "---\nname: probe__meridian\ndescription: Probe skill\n---\nHello.\n",
    );
}

fn project(dir: &TempDir) -> std::path::PathBuf {
    let root = dir.child("project");
    root.create_dir_all().unwrap();
    root.child("mars.toml")
        .write_str("[settings]\ntargets = [\".claude\", \".agy\"]\n")
        .unwrap();
    root.path().to_path_buf()
}

fn sync_provided(root: &Path, bundle: &Path) -> String {
    let output = mars()
        .args([
            "sync",
            "--provided-root",
            &format!("meridian@0.1={}", bundle.display()),
            "--root",
        ])
        .arg(root)
        .assert()
        .success();
    String::from_utf8(output.get_output().stderr.clone()).unwrap()
        + &String::from_utf8(output.get_output().stdout.clone()).unwrap()
}

fn sync(root: &Path) -> String {
    let output = mars().args(["sync", "--root"]).arg(root).assert().success();
    String::from_utf8(output.get_output().stderr.clone()).unwrap()
        + &String::from_utf8(output.get_output().stdout.clone()).unwrap()
}

fn add_package(root: &Path, package: &Path) -> String {
    let output = mars()
        .args(["add"])
        .arg(package)
        .arg("--root")
        .arg(root)
        .assert()
        .success();
    String::from_utf8(output.get_output().stderr.clone()).unwrap()
        + &String::from_utf8(output.get_output().stdout.clone()).unwrap()
}

#[test]
fn a_hosts_content_is_recorded_beside_mars_lock_not_in_it() {
    let dir = TempDir::new().unwrap();
    let root = project(&dir);
    let bundle = dir.child("bundle");
    write_bundle(bundle.path(), false);
    sync_provided(&root, bundle.path());

    // Installed into the target that takes provided content, and into none that is launched.
    assert!(root.join(".agy/skills/probe__meridian/SKILL.md").is_file());
    assert!(root.join(".agy/hooks/guard").is_dir());
    assert!(!root.join(".claude/skills/probe__meridian").exists());

    let committed = fs::read_to_string(root.join("mars.lock")).unwrap();
    for internal in ["_provided-", "mcp:", "skill/probe__meridian", "hook/guard"] {
        assert!(
            !committed.contains(internal),
            "mars.lock holds `{internal}`:\n{committed}"
        );
    }
    let local = fs::read_to_string(root.join(".mars/machine.lock")).unwrap();
    assert!(
        local.contains("[items.\"skill/probe__meridian\"]")
            && local.contains("source = \"_provided-meridian\"")
            && local.contains("target_root = \".agy\""),
        "{local}"
    );
    assert!(local.contains("mcp:meridian"), "{local}");
}

#[test]
fn dropping_a_target_removes_its_provided_records_from_the_machine_lock() {
    let dir = TempDir::new().unwrap();
    let root = project(&dir);
    let bundle = dir.child("bundle");
    write_bundle(bundle.path(), false);
    sync_provided(&root, bundle.path());
    let local = fs::read_to_string(root.join(".mars/machine.lock")).unwrap();
    assert!(local.contains("mcp:meridian"), "{local}");

    fs::write(
        root.join("mars.toml"),
        "[settings]\ntargets = [\".claude\"]\n",
    )
    .unwrap();
    sync(&root);
    let local = fs::read_to_string(root.join(".mars/machine.lock")).unwrap_or_default();
    for gone in ["mcp:meridian", "hook-entry:guard", "skill/probe__meridian"] {
        assert!(
            !local.contains(gone),
            "machine.lock kept `{gone}`:\n{local}"
        );
    }
    assert!(!root.join(".agy/skills").exists());
    let committed = fs::read_to_string(root.join("mars.lock")).unwrap();
    assert!(
        !committed.contains("mcp:") && !committed.contains("hook-entry:"),
        "{committed}"
    );
}

#[test]
fn a_hosts_hook_and_mcp_server_yield_quietly_to_a_package_in_either_order() {
    let dir = TempDir::new().unwrap();
    let package = dir.child("pkg");
    write_bundle(package.path(), true);
    let bundle = dir.child("bundle");
    write_bundle(bundle.path(), false);
    let yielded = |text: &str| {
        text.lines()
            .filter(|line| line.contains("from meridian") && line.contains("not installed"))
            .count()
    };

    // Package first, then the host arrives: sync is quiet, but validate groups the findings.
    let first = project(&dir);
    add_package(&first, package.path());
    let arrival = sync_provided(&first, bundle.path());
    assert_eq!(yielded(&arrival), 0, "{arrival}");
    let validation = mars()
        .args(["validate", "--strict", "--root"])
        .arg(&first)
        .assert()
        .success();
    let details = String::from_utf8_lossy(&validation.get_output().stderr);
    assert!(
        yielded(&details) == 1
            && details.contains("info[provided-shadowed]: 3 items from meridian are not installed here: skill `probe__meridian`, hook `guard` on `.agy`, MCP server `meridian` on `.agy`"),
        "skill, hook and MCP server, on one info line:\n{details}"
    );
    let shadowed_line = details
        .lines()
        .find(|line| line.contains("info[provided-shadowed]"))
        .unwrap();
    assert!(!shadowed_line.contains("_provided-"), "{shadowed_line}");

    // Host first, then the package arrives.
    fs::remove_dir_all(&first).unwrap();
    let second = project(&dir);
    sync_provided(&second, bundle.path());
    let arrival = add_package(&second, package.path());
    assert_eq!(yielded(&arrival), 0, "{arrival}");

    // The package's copy is the installed one.
    let committed = fs::read_to_string(second.join("mars.lock")).unwrap();
    assert!(committed.contains("hook/guard@agy") || committed.contains("hook/guard"));
}

/// A hand-written file in `.claude/agents/` blocks only that one path (with a warning naming
/// `mars adopt <path>`), while `.mars/`, other targets, and launch lookup still get the host's
/// built-in agent over the package's copy.
#[test]
fn an_unmanaged_target_agent_blocks_only_its_own_path_while_host_wins_elsewhere() {
    let dir = TempDir::new().unwrap();
    let agent = |root: &Path, from: &str| {
        let path = root.join("agents/explorer.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            format!("---\nname: explorer\ndescription: from {from}\n---\nBody\n"),
        )
        .unwrap();
    };
    let package = dir.child("pkg");
    package
        .child("mars.toml")
        .write_str("[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nschema = 1\n")
        .unwrap();
    agent(package.path(), "pkg");
    let bundle = dir.child("bundle");
    agent(bundle.path(), "host");
    let root = dir.child("project");
    root.create_dir_all().unwrap();
    root.child("mars.toml")
        .write_str("[settings]\ntargets = [\".claude\", \".agy\"]\n")
        .unwrap();
    root.child(".gitignore").write_str(".mars/\n").unwrap();
    // Hand-written target file Mars did not install, committed in `.claude/agents/`.
    agent(&root.path().join(".claude"), "hand-written");
    add_package(root.path(), package.path());
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(root.path())
            .args(["-c", "user.email=t@e", "-c", "user.name=t"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "synced"]);

    let output = mars()
        .args(["sync", "--provided-root"])
        .arg(format!("meridian@0.1={}", bundle.path().display()))
        .arg("--root")
        .arg(root.path())
        .assert()
        .success();
    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    assert!(
        stderr.contains("mars adopt <path>"),
        "expected warning naming `mars adopt <path>`:\n{stderr}"
    );
    let claude = fs::read_to_string(root.join(".claude/agents/explorer.md")).unwrap();
    assert!(claude.contains("from hand-written"), "{claude}");
    let store = fs::read_to_string(root.join(".mars/agents/explorer.md")).unwrap();
    assert!(store.contains("from host"), "{store}");
    let agy = fs::read_to_string(root.join(".agy/agents/explorer.md")).unwrap();
    assert!(agy.contains("from host"), "{agy}");

    let shown = mars()
        .args(["agents", "--provided-root"])
        .arg(bundle.path())
        .args(["show", "explorer", "--json", "--root"])
        .arg(root.path())
        .assert()
        .success();
    let shown: serde_json::Value = serde_json::from_slice(&shown.get_output().stdout).unwrap();
    assert_eq!(shown["description"], "from host", "{shown}");
}

/// What an older Mars's `mars provide` left: a v1 `provided.lock` recording `skills`, a copy of
/// each in `.mars/skills/`, and its hooks/MCP staging under `.mars/provided/`.
fn write_legacy_provide_state(root: &Path, skills: &[&str]) {
    let store = root.join(".mars");
    for name in skills {
        let dir = store.join("skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: provided\n---\nOld copy.\n"),
        )
        .unwrap();
    }
    fs::create_dir_all(store.join("provided/meridian/hooks")).unwrap();
    let recorded = skills
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    fs::write(
        store.join("provided.lock"),
        format!(
            "version = 1\n\n[providers.meridian]\nversion = \"0.40.0\"\ndigest = \"pending\"\nskills = [{recorded}]\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_sync_removes_what_an_older_mars_provide_recorded_and_nothing_else() {
    let dir = TempDir::new().unwrap();
    let root = project(&dir);
    // A skill the user put in the store by hand, which no record names.
    let custom = root.join(".mars/skills/user-custom");
    fs::create_dir_all(&custom).unwrap();
    fs::write(custom.join("SKILL.md"), "user file\n").unwrap();
    write_legacy_provide_state(&root, &["foo__meridian", "bar__meridian"]);
    // A run killed mid-cleanup: one recorded copy is already gone.
    fs::remove_dir_all(root.join(".mars/skills/bar__meridian")).unwrap();

    offline_mars(&root)
        .args(["sync", "--root"])
        .arg(&root)
        .assert()
        .success();

    let store = root.join(".mars");
    assert!(!store.join("skills/foo__meridian").exists());
    assert!(!store.join("provided.lock").exists());
    assert!(!store.join("provided").exists());
    assert!(custom.join("SKILL.md").is_file());
}

#[test]
fn a_provided_lock_naming_a_path_outside_the_store_removes_nothing() {
    let dir = TempDir::new().unwrap();
    let root = project(&dir);
    write_legacy_provide_state(&root, &["foo__meridian"]);
    let outside = dir.child("outside__meridian");
    outside.create_dir_all().unwrap();
    let lock = fs::read_to_string(root.join(".mars/provided.lock")).unwrap();
    fs::write(
        root.join(".mars/provided.lock"),
        lock.replace(
            "\"foo__meridian\"]",
            "\"foo__meridian\", \"../../outside__meridian\"]",
        ),
    )
    .unwrap();

    let output = offline_mars(&root)
        .args(["sync", "--root"])
        .arg(&root)
        .assert()
        .success();
    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    assert!(stderr.contains("not a skill directory name"), "{stderr}");
    assert!(outside.path().is_dir());
    assert!(root.join(".mars/skills/foo__meridian").is_dir());
    assert!(root.join(".mars/provided.lock").is_file());
}
