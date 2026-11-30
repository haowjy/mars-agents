//! `mars models alias ... --for` and `mars agents set` on a user config that holds comments.
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use common::configure_assert_cmd;

fn mars(temp: &Path, bin: &Path) -> assert_cmd::Command {
    let mut cmd = assert_cmd::Command::cargo_bin("mars").unwrap();
    configure_assert_cmd(&mut cmd, temp, "http://127.0.0.1:9/api.json");
    cmd.env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .arg("--user");
    cmd
}

#[test]
fn alias_for_agents_keeps_the_file_and_places_the_entry() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let opencode = bin.join("opencode");
    fs::write(
        &opencode,
        "#!/bin/sh\nif [ \"$1\" = models ]; then echo opencode-go/glm-5; fi\n",
    )
    .unwrap();
    fs::set_permissions(&opencode, fs::Permissions::from_mode(0o755)).unwrap();

    let home = temp.path().join("mars-home");
    let source = temp.path().join("source");
    fs::create_dir_all(source.join("agents")).unwrap();
    fs::write(
        source.join("mars.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nschema = 1\n",
    )
    .unwrap();
    for name in ["explorer", "coder"] {
        fs::write(
            source.join(format!("agents/{name}.md")),
            format!("---\nname: {name}\ndescription: d\nmodels: [claude-haiku-4-5]\n---\nbody\n"),
        )
        .unwrap();
    }
    mars(temp.path(), &bin)
        .arg("add")
        .arg(&source)
        .assert()
        .success();
    let config = home.join("mars.toml");
    fs::write(
        &config,
        r#"# my user config
[dependencies.demo]
path = "SOURCE"

[settings]
catalog_providers = ["anthropic"]  # what I choose from

[agents.coder]
models = ["gpt-5.4", "claude-haiku-4-5"]  # mine
"#,
    )
    .unwrap();

    mars(temp.path(), &bin)
        .args([
            "models",
            "alias",
            "qwen",
            "opencode-go/glm-5",
            "--note",
            "bulk",
        ])
        .args(["--for", "explorer,coder"])
        .assert()
        .success();
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.starts_with("# my user config\n"), "{text}");
    assert!(
        text.contains(r#"catalog_providers = ["anthropic", "opencode-go"]  # what I choose from"#),
        "{text}"
    );
    // Package list kept (`...`) with the entry after it; the user's own line is appended to.
    assert!(
        text.contains(r#"models = ["...", { model = "qwen", no-fallback = true }]"#),
        "{text}"
    );
    assert!(
        text.contains(
            r#"models = ["gpt-5.4", "claude-haiku-4-5", { model = "qwen", no-fallback = true }]"#
        ),
        "{text}"
    );

    mars(temp.path(), &bin)
        .args([
            "models",
            "alias",
            "qwen",
            "opencode-go/glm-5",
            "--for",
            "coder",
            "--first",
        ])
        .assert()
        .success();
    let text = fs::read_to_string(&config).unwrap();
    assert!(
        text.contains(r#"models = ["qwen", "gpt-5.4", "claude-haiku-4-5"]"#),
        "{text}"
    );
    assert!(
        text.contains("note = \"bulk\""),
        "the alias keeps its note: {text}"
    );

    mars(temp.path(), &bin)
        .args(["models", "alias", "ghost", "newprov/none"])
        .assert()
        .failure();
    assert!(!fs::read_to_string(&config).unwrap().contains("ghost"));
}

#[test]
fn alias_over_an_existing_entry_keeps_its_other_fields() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let opencode = bin.join("opencode");
    fs::write(
        &opencode,
        "#!/bin/sh\nif [ \"$1\" = models ]; then echo opencode-go/glm-5; fi\n",
    )
    .unwrap();
    fs::set_permissions(&opencode, fs::Permissions::from_mode(0o755)).unwrap();
    let home = temp.path().join("mars-home");
    fs::create_dir_all(&home).unwrap();
    let config = home.join("mars.toml");
    fs::write(
        &config,
        "[models.fast]\nharness = \"claude\"  # old pin\nmodel = \"claude-3-5-sonnet\"\nnote = \"keep me\"\n",
    )
    .unwrap();

    // The harness name is normalized, and the routing replaces the old pin's.
    mars(temp.path(), &bin)
        .args([
            "models",
            "alias",
            "fast",
            "opencode-go/glm-5",
            "--harness",
            "OpenCode",
        ])
        .assert()
        .success();
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.contains("harness = \"opencode\"  # old pin"), "{text}");
    assert!(text.contains("model = \"opencode-go/glm-5\""), "{text}");
    assert!(text.contains("note = \"keep me\""), "{text}");

    // Without `--harness` the alias drops the pin: it routes by what the harnesses list.
    mars(temp.path(), &bin)
        .args(["models", "alias", "fast", "opencode-go/glm-5"])
        .assert()
        .success();
    assert!(!fs::read_to_string(&config).unwrap().contains("harness"));
}

#[test]
fn for_beside_a_model_line_and_the_user_config_target() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let opencode = bin.join("opencode");
    fs::write(
        &opencode,
        "#!/bin/sh\nif [ \"$1\" = models ]; then echo opencode-go/glm-5; fi\n",
    )
    .unwrap();
    fs::set_permissions(&opencode, fs::Permissions::from_mode(0o755)).unwrap();
    let home = temp.path().join("mars-home");
    let source = temp.path().join("source");
    fs::create_dir_all(source.join("agents")).unwrap();
    fs::write(
        source.join("mars.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nschema = 1\n",
    )
    .unwrap();
    fs::write(
        source.join("agents/leaf.md"),
        "---\nname: leaf\ndescription: d\nmodels: [claude-haiku-4-5]\n---\nbody\n",
    )
    .unwrap();
    mars(temp.path(), &bin)
        .arg("add")
        .arg(&source)
        .assert()
        .success();
    let manifest_before = fs::read_to_string(home.join("mars.toml")).unwrap();
    let config = home.join("config.toml");
    fs::write(
        &config,
        "# mine\n[settings]\ncatalog_providers = [\"anthropic\"]\n\n[agents.leaf]\nmodel = \"gpt-5.4\"  # my default\n",
    )
    .unwrap();

    mars(temp.path(), &bin)
        .args([
            "models",
            "alias",
            "qwen",
            "opencode-go/glm-5",
            "--for",
            "leaf",
            "--user-config",
        ])
        .assert()
        .success();
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.starts_with("# mine\n"), "{text}");
    assert!(text.contains("model = \"gpt-5.4\"  # my default"), "{text}");
    assert!(
        text.contains(r#"models = ["...", { model = "qwen", no-fallback = true }]"#),
        "{text}"
    );
    assert!(text.contains(r#""opencode-go""#), "{text}");
    assert!(text.contains("[models.qwen]"), "{text}");
    // The project-level manifest is not touched.
    assert_eq!(
        fs::read_to_string(home.join("mars.toml")).unwrap(),
        manifest_before
    );

    mars(temp.path(), &bin)
        .args([
            "agents",
            "set",
            "leaf",
            "--models",
            "a,...",
            "--user-config",
        ])
        .assert()
        .success();
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.contains("model = \"gpt-5.4\"  # my default"), "{text}");
    assert!(text.contains(r#"models = ["a", "..."]"#), "{text}");
}
