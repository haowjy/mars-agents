mod common;

use assert_fs::TempDir;
use serde_json::Value;
use std::fs;

use common::*;

/// The Antigravity (`agy`) plugin tree emits one root `plugin.json` (no `.antigravity-plugin/`),
/// agents with explicit `tools` and no `model`, bare `/skill` references in skills and agent
/// bodies, `mcp_config.json` with `./mcp/<name>/...` commands and `${PLUGIN_ROOT}` args, and
/// keyed `hooks.json` for native `[targets.".agy"]` hooks only — leaving translated `[hooks]`
/// (and runner data files) out with a single warning per build.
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
    fs::create_dir_all(root.join("hooks/both-replaced")).unwrap();
    fs::create_dir_all(root.join("hooks/both-partial")).unwrap();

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

    // Pure translated `[hooks]`: left out of the agy tree and named in the warning.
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

    // Native-only agy hook: ships in hooks.json, not named in the warning.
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
        r#"{"SessionStart":[{"type":"command","command":"bash ${MARS_HOOK_DIR}/run.sh"}]}"#,
    )
    .unwrap();
    fs::write(root.join("hooks/native-only/run.sh"), "#!/bin/sh\n").unwrap();

    // Both `[hooks]` and `[targets.".agy"]` where the native hook replaces every translated event:
    // ships its native entry and is NOT named in the warning.
    fs::write(
        root.join("hooks/both-replaced/hook.toml"),
        concat!(
            "visibility = \"exported\"\n",
            "[[hooks.PreToolUse]]\n",
            "matcher = \"Bash\"\n",
            "[[hooks.PreToolUse.hooks]]\n",
            "type = \"command\"\n",
            "command = \"bash ${MARS_HOOK_DIR}/run.sh\"\n",
            "\n",
            "[targets.\".agy\"]\n",
            "native-hook = \"agy.json\"\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("hooks/both-replaced/agy.json"),
        r#"{"PreToolUse":[{"matcher":"run_command","hooks":[{"type":"command","command":"bash ${MARS_HOOK_DIR}/run.sh"}]}]}"#,
    )
    .unwrap();
    fs::write(root.join("hooks/both-replaced/run.sh"), "#!/bin/sh\n").unwrap();

    // Both `[hooks]` and `[targets.".agy"]` where the native hook covers a different event:
    // ships only the native event, leaves out the translated event, and IS named in the warning.
    fs::write(
        root.join("hooks/both-partial/hook.toml"),
        concat!(
            "visibility = \"exported\"\n",
            "[[hooks.PreToolUse]]\n",
            "matcher = \"Bash\"\n",
            "[[hooks.PreToolUse.hooks]]\n",
            "type = \"command\"\n",
            "command = \"bash ${MARS_HOOK_DIR}/run.sh\"\n",
            "\n",
            "[targets.\".agy\"]\n",
            "native-hook = \"agy.json\"\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("hooks/both-partial/agy.json"),
        r#"{"SessionStart":[{"type":"command","command":"bash ${MARS_HOOK_DIR}/native.sh"}]}"#,
    )
    .unwrap();
    fs::write(root.join("hooks/both-partial/run.sh"), "#!/bin/sh\n").unwrap();
    fs::write(root.join("hooks/both-partial/native.sh"), "#!/bin/sh\n").unwrap();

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

    // 5. Keyed `hooks.json` contains native agy hooks only; no translated entries or runner data files.
    let hooks_json: Value =
        serde_json::from_str(&fs::read_to_string(agy.join("hooks.json")).unwrap()).unwrap();
    assert!(hooks_json.get("audit").is_none(), "{hooks_json}");
    assert!(hooks_json.get("native-only").is_some(), "{hooks_json}");
    assert_eq!(
        hooks_json["native-only"]["SessionStart"][0]["command"],
        "bash hooks/native-only/run.sh"
    );
    assert!(
        hooks_json["both-replaced"].get("PreToolUse").is_some(),
        "{hooks_json}"
    );
    assert!(
        hooks_json["both-partial"].get("SessionStart").is_some(),
        "{hooks_json}"
    );
    assert!(
        hooks_json["both-partial"].get("PreToolUse").is_none(),
        "{hooks_json}"
    );
    assert!(!agy.join("hooks/audit").exists());
    for name in ["audit", "native-only", "both-replaced", "both-partial"] {
        assert!(
            !agy.join(format!("hooks/mars-{name}.hooks.json")).exists(),
            "agy plugin tree must not ship runner data file for {name}"
        );
    }

    // 6. Diagnostics: one translated-hook warning naming only hooks with unreplaced translated
    //    events, no OS-family wording, and no bogus Antigravity model-default info message.
    let text = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    let translated_warning = text
        .lines()
        .find(|line| line.contains("the `agy` plugin tree: translated hooks"))
        .unwrap_or_else(|| panic!("expected translated-hook warning in:\n{text}"));
    assert!(
        translated_warning.contains("`audit`")
            && translated_warning.contains("`both-partial`")
            && translated_warning.contains("[targets.\".agy\"]"),
        "unexpected translated-hook warning:\n{translated_warning}"
    );
    assert!(
        !translated_warning.contains("native-only")
            && !translated_warning.contains("both-replaced"),
        "fully native agy hooks must not be listed in translated-hook warning:\n{translated_warning}"
    );
    assert!(
        !translated_warning.contains("POSIX") && !translated_warning.contains("Windows"),
        "translated-hook warning must not mention OS family:\n{translated_warning}"
    );
    assert!(
        !text.contains("the `agy` plugin tree `PreToolUse`:"),
        "unshipped translated hooks must not emit hook-answer-unsupported for the agy tree:\n{text}"
    );
    assert!(
        !text.contains("no deterministic Antigravity id"),
        "agy tree never writes a model and must not emit the model-default info:\n{text}"
    );
}
