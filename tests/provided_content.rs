mod common;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use std::fs;
use std::path::Path;

use common::mars;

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

fn provide(root: &Path, bundle: &Path) {
    mars()
        .args([
            "provide",
            &format!("meridian@0.1={}", bundle.display()),
            "--root",
        ])
        .arg(root)
        .assert()
        .success();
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
    provide(&root, bundle.path());
    sync(&root);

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
    // The skill has target outputs only: its item is built from the sync's outputs.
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
    provide(&root, bundle.path());
    sync(&root);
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
fn a_packages_hook_and_mcp_server_yield_quietly_to_a_host_in_either_order() {
    let dir = TempDir::new().unwrap();
    let package = dir.child("pkg");
    write_bundle(package.path(), true);
    let bundle = dir.child("bundle");
    write_bundle(bundle.path(), false);
    let yielded = |text: &str| {
        text.lines()
            .filter(|line| line.contains("from pkg") && line.contains("not installed"))
            .count()
    };

    // Package first, then the host arrives: sync is quiet, but validate groups the findings.
    let first = project(&dir);
    add_package(&first, package.path());
    provide(&first, bundle.path());
    let arrival = sync(&first);
    assert_eq!(yielded(&arrival), 0, "{arrival}");
    let validation = mars()
        .args(["validate", "--strict", "--root"])
        .arg(&first)
        .assert()
        .success();
    let details = String::from_utf8_lossy(&validation.get_output().stderr);
    assert!(
        yielded(&details) == 1
            && details.contains("info[provided-shadowed]: 2 items from pkg are not installed here: hook `guard` on `.agy`, MCP server `meridian` on `.agy`. For each: meridian provides it"),
        "hook and MCP server, on one info line:\n{details}"
    );
    assert!(!details.contains("_provided-"), "{details}");

    // Host first, then the package arrives.
    fs::remove_dir_all(&first).unwrap();
    let second = project(&dir);
    provide(&second, bundle.path());
    sync(&second);
    let arrival = add_package(&second, package.path());
    assert_eq!(yielded(&arrival), 0, "{arrival}");

    // The committed lock keeps the package's displaced record, while machine.lock holds the host's.
    let committed = fs::read_to_string(second.join("mars.lock")).unwrap();
    assert!(committed.contains("hook/guard@agy") || committed.contains("hook/guard"));
    let local = fs::read_to_string(second.join(".mars/machine.lock")).unwrap();
    assert!(
        local.contains("source = \"_provided-meridian\"") && local.contains("mcp:meridian"),
        "{local}"
    );
}

/// A package's agent the project committed in `.claude/agents/` keeps the host's copy out, and a
/// launch lookup with the host's bundle gets the same copy Claude reads.
#[test]
fn a_committed_package_agent_holds_the_hosts_copy_out_of_sync_and_lookup() {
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
        .write_str("[settings]\ntargets = [\".claude\"]\n")
        .unwrap();
    root.child(".gitignore").write_str(".mars/\n").unwrap();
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

    mars()
        .args(["sync", "--provided-root"])
        .arg(format!("meridian@0.1={}", bundle.path().display()))
        .arg("--root")
        .arg(root.path())
        .assert()
        .success();
    let claude = fs::read_to_string(root.join(".claude/agents/explorer.md")).unwrap();
    assert!(claude.contains("from pkg"), "{claude}");

    let shown = mars()
        .args(["agents", "--provided-root"])
        .arg(bundle.path())
        .args(["show", "explorer", "--json", "--root"])
        .arg(root.path())
        .assert()
        .success();
    let shown: serde_json::Value = serde_json::from_slice(&shown.get_output().stdout).unwrap();
    assert_eq!(shown["description"], "from pkg", "{shown}");
}
