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

/// A user project (`--user`) holding one agent `leaf` whose package list is `profile_models`,
/// with a fake `opencode` that lists `opencode-go/glm-5`.
struct Fixture {
    temp: tempfile::TempDir,
    bin: std::path::PathBuf,
    home: std::path::PathBuf,
}

impl Fixture {
    fn new(profile_models: &str) -> Self {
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
        let source = temp.path().join("source");
        fs::create_dir_all(source.join("agents")).unwrap();
        fs::write(
            source.join("mars.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nschema = 1\n",
        )
        .unwrap();
        fs::write(
            source.join("agents/leaf.md"),
            format!("---\nname: leaf\ndescription: d\nmodels: {profile_models}\n---\nbody\n"),
        )
        .unwrap();
        let fixture = Self {
            home: temp.path().join("mars-home"),
            bin,
            temp,
        };
        fixture.mars().arg("add").arg(&source).assert().success();
        fixture
    }

    fn mars(&self) -> assert_cmd::Command {
        mars(self.temp.path(), &self.bin)
    }

    fn manifest(&self) -> String {
        fs::read_to_string(self.home.join("mars.toml")).unwrap()
    }

    fn user_config(&self) -> std::path::PathBuf {
        self.home.join("config.toml")
    }

    /// What `mars agents show leaf` reports as its default model.
    fn default_model(&self) -> String {
        let out = self
            .mars()
            .args(["--json", "agents", "show", "leaf"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
        json["model"].as_str().unwrap().to_string()
    }
}

#[test]
fn a_splice_that_removes_the_default_leaves_the_next_entry_the_default() {
    let fixture = Fixture::new("[opus, sonnet]");
    let manifest = fixture.manifest();
    fs::write(
        fixture.home.join("mars.toml"),
        format!("{manifest}\n[agents.leaf]\nmodels = [\"...\", \"opus\"]\n"),
    )
    .unwrap();
    assert_eq!(fixture.default_model(), "sonnet");
}

#[test]
fn for_keeps_a_model_the_layers_below_already_run() {
    let fixture = Fixture::new("[claude-haiku-4-5]");
    let alias = [
        "models",
        "alias",
        "qwen",
        "opencode-go/glm-5",
        "--for",
        "leaf",
    ];
    // The user config makes `qwen` the default of `leaf`.
    fixture
        .mars()
        .args(alias)
        .args(["--first", "--user-config"])
        .assert()
        .success();
    assert_eq!(fixture.default_model(), "qwen");
    let manifest = fixture.manifest();

    // Asking for it on-request in the project must not demote it, nor write a line.
    fixture.mars().args(alias).assert().success();
    assert_eq!(fixture.default_model(), "qwen");
    assert!(
        !fixture.manifest().contains("[agents.leaf]"),
        "{}",
        fixture.manifest()
    );
    assert!(fixture.manifest().contains("[models.qwen]"));
    let _ = manifest;

    // `--backup` is a request for another role, and gets it.
    fixture
        .mars()
        .args(alias)
        .arg("--backup")
        .assert()
        .success();
    assert_eq!(fixture.default_model(), "claude-haiku-4-5");
}

#[test]
fn the_provider_goes_into_the_list_of_the_file_that_sets_it() {
    let fixture = Fixture::new("[claude-haiku-4-5]");
    // The project's list supplies `catalog_providers` and the alias goes to the user config:
    // the project's file is not this command's to write; the output says what to write there.
    let manifest = fixture.manifest();
    let with_list = manifest.replace(
        "[settings]\n",
        "[settings]\ncatalog_providers = [\"anthropic\"]\n",
    );
    assert_ne!(with_list, manifest, "the fixture manifest has [settings]");
    fs::write(fixture.home.join("mars.toml"), &with_list).unwrap();
    fs::write(fixture.user_config(), "# mine\n").unwrap();
    let out = fixture
        .mars()
        .args([
            "models",
            "alias",
            "qwen",
            "opencode-go/glm-5",
            "--user-config",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8(out).unwrap();
    let user = fs::read_to_string(fixture.user_config()).unwrap();
    assert!(!user.contains("catalog_providers"), "{user}");
    assert!(user.contains("[models.qwen]"), "{user}");
    assert_eq!(fixture.manifest(), with_list);
    assert!(out.contains("mars.toml"), "{out}");
    assert!(
        out.contains(r#"catalog_providers = ["anthropic", "opencode-go"]"#),
        "{out}"
    );

    // The user config's list supplies it, and this command writes the project's `mars.toml`:
    // nothing is copied there either.
    fs::write(fixture.home.join("mars.toml"), &manifest).unwrap();
    fs::write(
        fixture.user_config(),
        "[settings]\ncatalog_providers = [\"anthropic\"]\n",
    )
    .unwrap();
    let out = fixture
        .mars()
        .args(["models", "alias", "qwen", "opencode-go/glm-5"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8(out).unwrap();
    assert!(!fixture.manifest().contains("catalog_providers"));
    assert!(out.contains("config.toml"), "{out}");
    assert!(
        out.contains(r#"catalog_providers = ["anthropic", "opencode-go"]"#),
        "{out}"
    );
    assert!(!out.contains("Added `opencode-go`"), "{out}");
}

#[test]
fn agents_set_states_its_floor_and_refuses_what_it_should() {
    let fixture = Fixture::new("[claude-haiku-4-5]");
    let manifest = fixture.manifest();
    fs::write(
        fixture.home.join("mars.toml"),
        format!("{manifest}\n[agents.leaf]\nmodel = \"gpt-5\"\n"),
    )
    .unwrap();
    common::write_cache(
        &fixture.home,
        common::sample_cached_models(),
        &common::fresh_fetched_at(),
    );

    fixture
        .mars()
        .args(["agents", "set", "leaf", "--models", "gpt-5,gpt-5"])
        .assert()
        .failure();
    fixture
        .mars()
        .args(["agents", "set", "leaf", "--models", "gpt-5,xyzzy"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("no alias or model named `xyzzy`"));
    assert!(!fixture.manifest().contains("models = "));

    fixture
        .mars()
        .args(["agents", "set", "leaf", "--models", "claude-opus-4-6,gpt-5"])
        .assert()
        .success()
        .stdout(predicates::str::contains("Removed `model = \"gpt-5\"`"));
    let text = fixture.manifest();
    assert!(text.contains("min_mars_version = \"0.42.0\""), "{text}");
    assert!(!text.contains("model = \"gpt-5\""), "{text}");
    assert!(
        text.contains(r#"models = ["claude-opus-4-6", "gpt-5"]"#),
        "{text}"
    );

    // An empty line is an error that says what to do.
    fs::write(
        fixture.home.join("mars.toml"),
        format!("{text}\n[agents.other]\nmodels = []\n"),
    )
    .unwrap();
    fixture
        .mars()
        .args(["agents", "list"])
        .assert()
        .failure()
        .stderr(predicates::str::contains(
            "remove the line, or name a model",
        ));
}

#[test]
fn a_config_write_sweeps_the_temp_files_a_killed_one_left() {
    let fixture = Fixture::new("[claude-haiku-4-5]");
    let config = fixture.user_config();
    fs::write(&config, "# mine\n").unwrap();
    let stale = fixture.home.join(".config.toml.AbCdEf.mars-tmp");
    let live = fixture.home.join(".config.toml.GhIjKl.mars-tmp");
    for path in [&stale, &live] {
        fs::write(path, "half").unwrap();
    }
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(old)
        .unwrap();

    fixture
        .mars()
        .args([
            "agents",
            "set",
            "leaf",
            "--models",
            "claude-haiku-4-5",
            "--user-config",
        ])
        .assert()
        .success();
    assert!(
        !stale.exists(),
        "a stale temp file of the config's name is removed"
    );
    assert!(live.exists(), "a recent one may belong to a running write");
}
