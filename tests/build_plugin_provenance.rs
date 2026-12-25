mod common;

use assert_fs::TempDir;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

use common::*;

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn write_skill(package: &Path, name: &str) {
    write(
        &package.join(format!("skills/{name}/SKILL.md")),
        &format!("---\nname: {name}\ndescription: {name} skill\n---\nBody.\n"),
    );
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(cwd)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// Each tree names the repository of the plugin and of every package bundled in it: a fetched
/// dependency's own URL without its credentials, and what a folder dependency declares, if
/// anything.
#[test]
fn plugin_trees_trace_each_item_to_its_repository() {
    let dir = TempDir::new().unwrap();

    let base = dir.path().join("base");
    write(
        &base.join("mars.toml"),
        "[package]\nschema = 1\nname = \"base\"\nversion = \"1.2.0\"\n",
    );
    write_skill(&base, "planning");
    write(
        &base.join("agents/reviewer.md"),
        "---\nname: reviewer\ndescription: Reviews\n---\nReview.\n",
    );
    git(&base, &["init", "-q"]);
    git(&base, &["add", "."]);
    git(&base, &["commit", "-q", "-m", "v1.2.0"]);
    git(&base, &["tag", "v1.2.0"]);
    let commit = git(&base, &["rev-parse", "HEAD"]);

    let folder = dir.path().join("folder");
    write(
        &folder.join("mars.toml"),
        "[package]\nschema = 1\nname = \"folder\"\nversion = \"0.3.0\"\nrepository = \"git@github.com:acme/folder.git\"\n",
    );
    write_skill(&folder, "drafting");
    let bare = dir.path().join("bare");
    write(
        &bare.join("mars.toml"),
        "[package]\nschema = 1\nname = \"bare\"\n",
    );
    write_skill(&bare, "sketching");

    let root = dir.path().join("pkg");
    write(
        &root.join("mars.toml"),
        &format!(
            r#"[package]
schema = 1
name = "demo-pkg"
version = "2.0.0"
repository = "https://github.com/acme/demo-pkg"

[plugin]
name = "demo"

[dependencies.base]
url = "https://user:token@git.example.com/acme/base.git"
version = "^1.0"

[dependencies.folder]
path = "{}"

[dependencies.bare]
path = "{}"
"#,
            portable_path(&folder),
            portable_path(&bare)
        ),
    );
    write_skill(&root, "own");

    let base_path = portable_path(&base);
    let git_config = dir.path().join("gitconfig");
    write(
        &git_config,
        &format!(
            "[url \"file:///{}\"]\n\tinsteadOf = https://user:token@git.example.com/acme/base.git\n",
            base_path.trim_start_matches('/')
        ),
    );

    mars()
        .env("GIT_CONFIG_GLOBAL", &git_config)
        .args(["build", "plugin", root.to_str().unwrap()])
        .assert()
        .success();

    let expected = json!({
        "schema_version": 1,
        "package": "demo-pkg",
        "packages": {
            "bare": {},
            "base": {
                "version": "1.2.0",
                "repository": "https://git.example.com/acme/base",
                "commit": commit,
            },
            "demo-pkg": {
                "version": "2.0.0",
                "repository": "https://github.com/acme/demo-pkg",
            },
            "folder": {
                "version": "0.3.0",
                "repository": "https://github.com/acme/folder",
            },
        },
        "items": {
            "agents/reviewer": "base",
            "skills/drafting": "folder",
            "skills/own": "demo-pkg",
            "skills/planning": "base",
            "skills/sketching": "bare",
        },
    });
    for tree in ["claude", "opencode", "agy"] {
        assert_eq!(
            read_json(&root.join(format!("plugin/{tree}/.mars-provenance.json"))),
            expected,
            "{tree}"
        );
    }

    let repository = json!("https://github.com/acme/demo-pkg");
    for manifest in [
        "plugin/claude/.claude-plugin/plugin.json",
        "plugin/agy/plugin.json",
        "plugin/opencode/package.json",
        "package.json",
    ] {
        assert_eq!(
            read_json(&root.join(manifest))["repository"],
            repository,
            "{manifest}"
        );
    }
    let marketplace = read_json(&root.join(".claude-plugin/marketplace.json"));
    assert_eq!(marketplace["plugins"][0]["repository"], repository);
}
