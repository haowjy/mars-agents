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
fn a_packages_hook_and_mcp_server_yield_quietly_to_a_host_and_host_suffix_is_refused() {
    let dir = TempDir::new().unwrap();
    let package = dir.child("pkg");
    write_bundle(package.path(), true);
    let bundle = dir.child("bundle");
    write_bundle(bundle.path(), false);

    // A dependency item ending in `__<host>` warns once (saying to rename it) and is left out
    // while the rest installs; the project's own such item fails with an error (also saying to
    // rename).
    let refused = project(&dir);
    add_package(&refused, package.path());
    let stderr = sync_provided(&refused, bundle.path());
    assert!(
        stderr.contains("probe__meridian")
            && stderr.contains("not installed here")
            && stderr.contains("rename it"),
        "expected reserved-host-suffix warning for dependency:\n{stderr}"
    );
    let skill = fs::read_to_string(refused.join(".mars/skills/probe__meridian/SKILL.md")).unwrap();
    let bundle_skill =
        fs::read_to_string(bundle.path().join("skills/probe__meridian/SKILL.md")).unwrap();
    assert_eq!(skill, bundle_skill, "the host's copy is installed");
    let again = sync(&refused);
    assert!(
        !again.contains("probe__meridian"),
        "an unchanged sync repeats the warning:\n{again}"
    );

    let own_skill = refused.join(".mars-src/skills/mine__meridian");
    fs::create_dir_all(&own_skill).unwrap();
    fs::write(
        own_skill.join("SKILL.md"),
        "---\nname: mine__meridian\ndescription: Own skill\n---\nBody\n",
    )
    .unwrap();
    let own_output = mars()
        .args([
            "sync",
            "--provided-root",
            &format!("meridian@0.1={}", bundle.path().display()),
            "--root",
        ])
        .arg(&refused)
        .assert()
        .failure();
    let own_stderr = String::from_utf8_lossy(&own_output.get_output().stderr);
    assert!(
        own_stderr.contains("reserved-host-suffix")
            && own_stderr.contains("mine__meridian")
            && own_stderr.contains("rename it"),
        "expected reserved-host-suffix error for project item:\n{own_stderr}"
    );

    // Without the reserved suffix, host beats package for hooks and MCP servers too
    // (Own < Host < Project < User), and the package's copies yield quietly at info level.
    fs::remove_dir_all(package.path().join("skills/probe__meridian")).unwrap();
    fs::remove_dir_all(&refused).unwrap();

    let yielded = |text: &str| {
        text.lines()
            .filter(|line| line.contains("from pkg") && line.contains("not installed"))
            .count()
    };

    // Package first, then the host arrives: sync is quiet, validate groups the findings.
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
            && details.contains("info[provided-shadowed]: 2 items from pkg are not installed here: MCP server `meridian` on `.agy`, hook `guard` on `.agy`")
            && details.contains("meridian provides the same copy"),
        "hook and MCP server, on one info line:\n{details}"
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

    // The host's copy is the installed one in machine.lock, and mars.lock keeps the displaced
    // package hook and MCP records.
    let local = fs::read_to_string(second.join(".mars/machine.lock")).unwrap();
    assert!(
        local.contains("hook/guard@agy") && local.contains("mcp:meridian"),
        "{local}"
    );
    let committed = fs::read_to_string(second.join("mars.lock")).unwrap();
    assert!(
        committed.contains("hook/guard@agy") && committed.contains("mcp:meridian"),
        "mars.lock should retain displaced package hook and MCP server:\n{committed}"
    );
}

/// A hand-written agent file in `.claude/agents/` is adopted in place as the project's own
/// (`_self`), winning over the host and packages so `.claude/`, `.mars/`, `.agy/`, and launch
/// lookup all serve the same copy without moving or rewriting the user's file.
#[test]
fn an_unmanaged_target_agent_is_adopted_in_place_over_host_and_package() {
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

    mars()
        .args(["sync", "--provided-root"])
        .arg(format!("meridian@0.1={}", bundle.path().display()))
        .arg("--root")
        .arg(root.path())
        .assert()
        .success();
    let claude = fs::read_to_string(root.join(".claude/agents/explorer.md")).unwrap();
    assert!(claude.contains("from hand-written"), "{claude}");
    let store = fs::read_to_string(root.join(".mars/agents/explorer.md")).unwrap();
    assert!(store.contains("from hand-written"), "{store}");
    let agy = fs::read_to_string(root.join(".agy/agents/explorer.md")).unwrap();
    assert!(agy.contains("from hand-written"), "{agy}");

    // The adopted source path stays unowned in mars.lock.
    let lock = fs::read_to_string(root.join("mars.lock")).unwrap();
    assert!(lock.contains("source = \"_self\""), "{lock}");
    assert!(!lock.contains("target_root = \".claude\""), "{lock}");

    let shown = mars()
        .args(["agents", "--provided-root"])
        .arg(bundle.path())
        .args(["show", "explorer", "--json", "--root"])
        .arg(root.path())
        .assert()
        .success();
    let shown: serde_json::Value = serde_json::from_slice(&shown.get_output().stdout).unwrap();
    assert_eq!(shown["description"], "from hand-written", "{shown}");
}

/// An agent file in a target only `mars.local.toml` names is this machine's: it is not adopted,
/// so it reaches neither the project's targets nor `mars.lock`.
#[test]
fn an_agent_in_a_local_only_target_is_not_adopted() {
    let dir = TempDir::new().unwrap();
    let root = dir.child("project");
    root.child("mars.toml")
        .write_str("[settings]\ntargets = [\".claude\"]\n")
        .unwrap();
    root.child("mars.local.toml")
        .write_str("[settings]\nmin_mars_version = \"0.39.0\"\ntargets = [\".agy\"]\n")
        .unwrap();
    root.child(".agy/agents/mine.md")
        .write_str("---\nname: mine\ndescription: mine\n---\nBody\n")
        .unwrap();
    sync(root.path());

    assert!(!root.path().join(".claude/agents/mine.md").exists());
    assert!(!root.path().join(".mars/agents/mine.md").exists());
    let lock = fs::read_to_string(root.path().join("mars.lock")).unwrap();
    assert!(!lock.contains("agent/mine"), "{lock}");
    assert!(root.path().join(".agy/agents/mine.md").is_file());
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

/// `mars.lock` is committed, so whether this machine has a host or a user-level copy of a
/// package's skill or agent must not change it (#645).
#[test]
fn mars_lock_is_the_same_whether_or_not_a_machines_own_copy_wins() {
    let dir = TempDir::new().unwrap();
    let write_items = |root: &Path, from: &str| {
        for (path, name) in [
            ("skills/planning/SKILL.md", "planning"),
            ("agents/helper.md", "helper"),
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let text = format!("---\nname: {name}\ndescription: from {from}\n---\nBody\n");
            fs::write(path, text).unwrap();
        }
    };
    let package = dir.child("pkg");
    write_items(package.path(), "pkg");
    let bundle = dir.child("bundle");
    write_items(bundle.path(), "host");
    let root = dir.path().join("project");
    dir.child("project/mars.toml")
        .write_str(
            "[settings]\nmin_mars_version = \"0.50.0\"\ntargets = [\".claude\", \".codex\", \".agy\"]\n\
             [settings.native_agents]\nharnesses = [\"claude\", \"codex\", \"agy\"]\nevery_agent = true\n\
             [dependencies.pkg]\npath = \"../pkg\"\n",
        )
        .unwrap();
    let user_level = dir.child("user-level");
    let run = |args: &[&str]| {
        mars()
            .env("MARS_HOME", user_level.path())
            .args(args)
            .assert()
            .success();
    };
    let root_arg = root.to_str().unwrap();
    let host = format!("meridian@0.1={}", bundle.path().display());
    let lock = || fs::read_to_string(root.join("mars.lock")).unwrap();
    let installed = |from: &str| {
        let skill = fs::read_to_string(root.join(".mars/skills/planning/SKILL.md")).unwrap();
        assert!(skill.contains(&format!("from {from}")), "{skill}");
    };

    run(&["sync", "--root", root_arg]);
    let without = lock();
    for target in [".claude", ".codex", ".agy"] {
        let row = format!("target_root = \"{target}\"");
        assert_eq!(without.matches(&row).count(), 2, "{without}");
    }

    // The first sync reads the package's own records, the second the displaced ones.
    for frozen in [&[][..], &["--frozen"]] {
        run(&[
            &["sync", "--root", root_arg, "--provided-root", &host],
            frozen,
        ]
        .concat());
        installed("host");
        assert_eq!(lock(), without, "with the host, {frozen:?}");
    }
    // The kept records don't make a file the user put there since Mars's.
    let own = root.join(".claude/skills/planning/SKILL.md");
    assert!(!own.exists());
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::write(&own, "mine\n").unwrap();
    fs::rename(bundle.path(), dir.path().join("host-removed")).unwrap();
    run(&["sync", "--root", root_arg]);
    installed("pkg");
    assert_eq!(fs::read_to_string(&own).unwrap(), "mine\n");
    fs::remove_dir_all(own.parent().unwrap()).unwrap();
    run(&["sync", "--root", root_arg]);
    assert_eq!(lock(), without, "the host is gone");

    user_level.child("mars.toml").write_str("").unwrap();
    write_items(&user_level.path().join(".mars-src"), "user");
    run(&["--user", "sync"]);
    for frozen in [&[][..], &["--frozen"]] {
        run(&[&["sync", "--root", root_arg], frozen].concat());
        installed("user");
        assert_eq!(lock(), without, "with the user's own copy, {frozen:?}");
    }
}

/// A clone has no `.mars`, so its first sync installs every item again. That is not a package
/// change: a file the user committed over an installed copy stays, whether or not the machine that
/// committed it had a host whose copy won.
#[test]
fn a_clone_keeps_what_the_user_committed_over_an_installed_copy() {
    for host_wins in [false, true] {
        let dir = TempDir::new().unwrap();
        let write_items = |root: &str, from: &str| {
            for (path, name) in [
                ("skills/planning/SKILL.md", "planning"),
                ("agents/helper.md", "helper"),
            ] {
                let text = format!("---\nname: {name}\ndescription: from {from}\n---\nBody\n");
                dir.child(root).child(path).write_str(&text).unwrap();
            }
        };
        write_items("pkg", "pkg");
        write_items("bundle", "host");
        dir.child("project/mars.toml")
            .write_str(
                "[settings]\ntargets = [\".claude\", \".agy\"]\n\
                 [settings.native_agents]\nharnesses = [\"claude\"]\nevery_agent = true\n\
                 [dependencies.pkg]\npath = \"../pkg\"\n",
            )
            .unwrap();
        let root = dir.path().join("project");
        sync(&root);
        if host_wins {
            sync_provided(&root, dir.child("bundle").path());
        }

        // What git carries to the clone: the config, the lock and the committed files.
        for machine_only in [".mars", ".claude", ".agy"] {
            fs::remove_dir_all(root.join(machine_only)).unwrap();
        }
        let committed = [
            ".claude/skills/planning/SKILL.md",
            ".claude/agents/helper.md",
        ];
        for path in committed {
            dir.child("project")
                .child(path)
                .write_str("mine\n")
                .unwrap();
        }
        let output = sync(&root);

        for path in committed {
            let text = fs::read_to_string(root.join(path)).unwrap();
            assert_eq!(text, "mine\n", "{path}, host_wins: {host_wins}\n{output}");
        }
        assert!(root.join(".agy/skills/planning/SKILL.md").is_file());
    }
}
