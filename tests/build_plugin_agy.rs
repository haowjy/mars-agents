mod common;

use assert_fs::TempDir;
use serde_json::Value;
use std::fs;

use common::*;

/// The Antigravity (`agy`) plugin tree emits one root `plugin.json` (no `.antigravity-plugin/`),
/// agents with explicit `tools` and no `model`, bare `/skill` references in skills and agent
/// bodies, `mcp_config.json` with `./mcp/<name>/...` commands and `${PLUGIN_ROOT}` args, keyed
/// `hooks.json` plus companion runner data files, and build-time warnings naming the `agy` tree
/// and the runtime `mars`/OS constraints of translated hooks.
#[test]
fn agy_plugin_tree_shape_and_warnings() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("pkg");

    fs::create_dir_all(root.join("agents")).unwrap();
    fs::create_dir_all(root.join("skills/alpha")).unwrap();
    fs::create_dir_all(root.join("skills/beta")).unwrap();
    fs::create_dir_all(root.join("mcp/helper")).unwrap();
    fs::create_dir_all(root.join("hooks/audit")).unwrap();
    fs::create_dir_all(root.join("hooks/native-only")).unwrap();

    fs::write(
        root.join("mars.toml"),
        concat!(
            "[package]\n",
            "schema = 1\n",
            "name = \"demo-pkg\"\n",
            "version = \"0.2.0\"\n",
            "description = \"Demo plugin\"\n",
            "\n",
            "[models.sonnet]\n",
            "provider = \"anthropic\"\n",
            "model = \"claude-sonnet-4-6\"\n",
        ),
    )
    .unwrap();

    fs::write(
        root.join("skills/alpha/SKILL.md"),
        "---\nname: alpha\ndescription: Alpha skill\n---\nUse /beta when ready.\n",
    )
    .unwrap();
    fs::write(
        root.join("skills/beta/SKILL.md"),
        "---\nname: beta\ndescription: Beta skill\n---\nPairs with /alpha.\n",
    )
    .unwrap();

    fs::write(
        root.join("agents/worker.md"),
        concat!(
            "---\n",
            "name: worker\n",
            "description: Worker agent\n",
            "model: sonnet\n",
            "skills:\n",
            "  - alpha\n",
            "tools:\n",
            "  read: allow\n",
            "  edit: allow\n",
            "---\n",
            "Load /alpha and /beta before editing.\n",
        ),
    )
    .unwrap();

    fs::write(
        root.join("mcp/helper/mcp.toml"),
        concat!(
            "visibility = \"exported\"\n",
            "command = \"${MARS_MCP_DIR}/run.sh\"\n",
            "args = [\"--dir\", \"${MARS_MCP_DIR}\"]\n",
        ),
    )
    .unwrap();
    fs::write(root.join("mcp/helper/run.sh"), "#!/bin/sh\n").unwrap();

    fs::write(
        root.join("hooks/audit/hook.toml"),
        concat!(
            "visibility = \"exported\"\n",
            "[[hooks.PreToolUse]]\n",
            "matcher = \"Bash\"\n",
            "[[hooks.PreToolUse.hooks]]\n",
            "type = \"command\"\n",
            "command = \"bash ${MARS_HOOK_DIR}/run.sh ${MARS_HOOK_TARGET}\"\n",
        ),
    )
    .unwrap();
    fs::write(root.join("hooks/audit/run.sh"), "#!/bin/sh\n").unwrap();

    fs::write(
        root.join("hooks/native-only/hook.toml"),
        concat!(
            "visibility = \"exported\"\n",
            "[targets.\".agy\"]\n",
            "native-hook = \"agy.json\"\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("hooks/native-only/agy.json"),
        r#"{"SessionStart":[{"type":"command","command":"echo native"}]}"#,
    )
    .unwrap();

    let out = dir.path().join("out");
    let output = offline_mars(dir.path())
        .args(["build", "plugin", "--verbose", "--root"])
        .arg(&root)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let agy = out.join("agy");

    // 1. One root `plugin.json`, no `.antigravity-plugin/`.
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(agy.join("plugin.json")).unwrap()).unwrap();
    assert_eq!(manifest["name"], "demo-pkg");
    assert_eq!(manifest["version"], "0.2.0");
    assert!(!agy.join(".antigravity-plugin").exists());

    // 2. Agent has explicit `tools`, no `model`, and bare `/skill` references.
    let worker = fs::read_to_string(agy.join("agents/worker.md")).unwrap();
    let (frontmatter, body) = worker
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .expect("worker.md has YAML frontmatter");
    assert!(
        frontmatter.contains("tools:"),
        "expected explicit tools in frontmatter:\n{frontmatter}"
    );
    assert!(
        !frontmatter.lines().any(|line| line.starts_with("model:")),
        "agy plugin agent must not write a model field:\n{frontmatter}"
    );
    assert!(body.contains("/alpha") && body.contains("/beta"), "{body}");
    assert!(
        !body.contains("demo-pkg:alpha") && !body.contains("demo-pkg:beta"),
        "agy agent body must keep bare skill references:\n{body}"
    );

    // 3. Skill bodies keep bare `/skill` references.
    let alpha = fs::read_to_string(agy.join("skills/alpha/SKILL.md")).unwrap();
    assert!(alpha.contains("/beta"), "{alpha}");
    assert!(
        !alpha.contains("demo-pkg:beta"),
        "agy skill body must keep bare skill references:\n{alpha}"
    );

    // 4. `mcp_config.json` uses `./mcp/<name>/...` for `command` and `${PLUGIN_ROOT}` for `args`.
    let mcp: Value =
        serde_json::from_str(&fs::read_to_string(agy.join("mcp_config.json")).unwrap()).unwrap();
    assert_eq!(
        mcp["mcpServers"]["helper"]["command"],
        "./mcp/helper/run.sh"
    );
    assert_eq!(
        mcp["mcpServers"]["helper"]["args"],
        serde_json::json!(["--dir", "${PLUGIN_ROOT}/mcp/helper"])
    );

    // 5. Keyed `hooks.json` plus companion runner data file for the translated hook.
    let hooks_json: Value =
        serde_json::from_str(&fs::read_to_string(agy.join("hooks.json")).unwrap()).unwrap();
    assert!(hooks_json.get("audit").is_some(), "{hooks_json}");
    assert!(hooks_json.get("native-only").is_some(), "{hooks_json}");
    let audit_data: Value =
        serde_json::from_str(&fs::read_to_string(agy.join("hooks/mars-audit.hooks.json")).unwrap())
            .unwrap();
    assert_eq!(audit_data["name"], "audit");
    assert_eq!(audit_data["dir"], "hooks/audit");
    assert!(audit_data["events"].get("PreToolUse").is_some());
    assert!(!agy.join("hooks/mars-native-only.hooks.json").exists());

    // 6. Diagnostics: translated-hook warning, plugin-tree naming (not `.agy`), and no bogus
    //    Antigravity model-default info message.
    let text = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    let expected_os = if cfg!(windows) {
        "Windows"
    } else {
        "POSIX (Linux/macOS)"
    };
    let translated_warning = text
        .lines()
        .find(|line| line.contains("the `agy` plugin tree: translated hook"))
        .unwrap_or_else(|| panic!("expected translated-hook warning in:\n{text}"));
    assert!(
        translated_warning.contains("`audit`")
            && translated_warning.contains("`mars` is on PATH")
            && translated_warning.contains(expected_os)
            && translated_warning.contains("[targets.\".agy\"]"),
        "unexpected translated-hook warning:\n{translated_warning}"
    );
    assert!(
        !translated_warning.contains("native-only"),
        "native-only agy hook must not be listed as a translated hook:\n{translated_warning}"
    );
    assert!(
        text.contains("hook `audit` from `demo-pkg`: the `agy` plugin tree `PreToolUse`:"),
        "expected hook-answer-unsupported warning to name the `agy` plugin tree:\n{text}"
    );
    assert!(
        !text.contains("`.agy` `PreToolUse`"),
        "plugin build warning must not name `.agy`:\n{text}"
    );
    assert!(
        !text.contains("no deterministic Antigravity id"),
        "agy tree never writes a model and must not emit the model-default info:\n{text}"
    );
}
