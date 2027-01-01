use super::common::{install_fake_harnesses, replace_path_with, setup_bundle_project};
use crate::test_common::{API_PATH, mars_cmd};
use assert_fs::TempDir;
use serde_json::Value;

#[test]
fn build_launch_bundle_keeps_skill_with_snake_case_tool_alias() {
    let temp = TempDir::new().unwrap();
    let agent_content = r#"---
name: reviewer
model: gpt-5
skills: [planning]
---
Review code changes."#;
    let skill_content = "---\nname: planning\ndescription: Plan tasks\ntools:\n  ask_user: allow\n---\nUse this skill.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[("planning", skill_content)],
        "",
    );

    let bin_dir = install_fake_harnesses(temp.path(), &["codex"]);
    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "codex",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        bundle["skills"]["loaded"][0]["name"].as_str(),
        Some("planning")
    );
    assert_eq!(bundle["skills"]["missing"], serde_json::json!([]));
    let warnings = bundle["warnings"].as_array().unwrap();
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
}

#[test]
fn build_launch_bundle_splits_loaded_and_available_skills() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
skills:
  load: [dev_principles]
  available: [planning, workspace]
---
Review code changes."#;
    let dev_principles = "---\nname: dev_principles\ndescription: Core principles\nmetadata:\n  type: principle\n---\nAlways be precise.";
    let planning = "---\nname: planning\ndescription: Use when decomposing phased work.\nmetadata:\n  type: reference\n---\nPlanning body should stay out of prompt.";
    let workspace = "---\nname: workspace\ndescription: Use when other agents may have changes.\nmetadata:\n  type: guardrail\n---\nWorkspace body should stay out of prompt.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[
            ("dev_principles", dev_principles),
            ("planning", planning),
            ("workspace", workspace),
        ],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    let loaded = bundle["skills"]["loaded"].as_array().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0]["name"].as_str(), Some("dev_principles"));
    assert_eq!(loaded[0]["skill_type"].as_str(), Some("principle"));
    assert!(
        loaded[0]["body"]
            .as_str()
            .unwrap()
            .contains("Always be precise.")
    );

    let available = bundle["skills"]["available"].as_array().unwrap();
    assert_eq!(available.len(), 2);
    assert_eq!(available[0]["name"].as_str(), Some("planning"));
    assert_eq!(available[0]["skill_type"].as_str(), Some("reference"));
    assert_eq!(
        available[0]["description"].as_str(),
        Some("Use when decomposing phased work.")
    );
    assert_eq!(available[1]["name"].as_str(), Some("workspace"));
    assert_eq!(available[1]["skill_type"].as_str(), Some("guardrail"));
    assert_eq!(bundle["skills"]["missing"], serde_json::json!([]));

    let docs = bundle["prompt_surface"]["supplemental_documents"]
        .as_array()
        .expect("supplemental_documents should be an array");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["name"].as_str(), Some("dev_principles"));

    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");
    assert!(system_instruction.contains("# Skill: dev_principles"));
    assert!(!system_instruction.contains("Planning body should stay out of prompt."));
    assert!(!system_instruction.contains("Workspace body should stay out of prompt."));
}

#[test]
fn build_launch_bundle_uses_harness_variant_skill_for_codex() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
skills: [planning]
---
Review code changes."#;
    let skill_content = "---\nname: planning\ndescription: Plan tasks\nmetadata:\n  type: guardrail\n---\nBase planning content.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[("planning", skill_content)],
        "",
    );

    let codex_variant_path = project_root
        .join(".mars")
        .join("skills")
        .join("planning")
        .join("variants")
        .join("codex");
    std::fs::create_dir_all(&codex_variant_path).unwrap();
    std::fs::write(
        codex_variant_path.join("SKILL.md"),
        "---\nname: planning\ndescription: Variant metadata ignored\nmetadata:\n  type: reference\ntools:\n  askuser: allow\n---\nCodex variant content.",
    )
    .unwrap();

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "codex",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    let docs = bundle["prompt_surface"]["supplemental_documents"]
        .as_array()
        .expect("supplemental_documents should be an array");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["skill_type"].as_str(), Some("guardrail"));
    assert!(
        docs[0]["content"]
            .as_str()
            .unwrap()
            .contains("Codex variant content.")
    );
    let warnings = bundle["warnings"].as_array().unwrap();
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.as_str().unwrap_or_default().contains("askuser"))
    );
}

#[test]
fn build_launch_bundle_harness_override_skills_are_passthrough_for_prompt_surface() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["codex"]);
    let agent_content = r#"---
name: reviewer
model: gpt-5
skills: [planning]
harness-overrides:
  codex:
    skills: [codex_skill]
---
Review code changes."#;
    let planning_skill =
        "---\nname: planning\ndescription: Plan tasks\n---\nPlanning base content.";
    let codex_skill =
        "---\nname: codex_skill\ndescription: Codex helper\n---\nCodex-specific content.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[("planning", planning_skill), ("codex_skill", codex_skill)],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--harness",
        "codex",
    ]);
    cmd.env("PATH", replace_path_with(&bin_dir));

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    let docs = bundle["prompt_surface"]["supplemental_documents"]
        .as_array()
        .expect("supplemental_documents should be an array");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["name"].as_str(), Some("planning"));
    assert!(
        docs[0]["content"]
            .as_str()
            .unwrap()
            .contains("Planning base content.")
    );

    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");
    assert!(system_instruction.contains("# Skill: planning"));
    assert!(!system_instruction.contains("# Skill: codex_skill"));

    assert_eq!(
        bundle["skills"]["loaded"][0]["name"].as_str(),
        Some("planning")
    );
    assert_eq!(
        bundle["execution_policy"]["native_config"]["skills"],
        serde_json::json!(["codex_skill"])
    );
    assert_eq!(bundle["skills"]["available"], serde_json::json!([]));
    assert_eq!(bundle["skills"]["missing"], serde_json::json!([]));
}

#[test]
fn build_launch_bundle_loads_model_non_invocable_skills_when_explicit() {
    // model-invocable gates global discovery, not explicit profile references.
    // If the agent profile explicitly lists a skill, it loads regardless.
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
skills: [planning, hidden]
---
Review code changes."#;
    let planning_skill = "---\nname: planning\ndescription: Plan tasks\nmetadata:\n  type: reference\n---\nVisible skill content.";
    let hidden_skill = "---\nname: hidden\ndescription: Hidden skill\nmodel-invocable: false\nmetadata:\n  type: principle\n---\nExplicitly referenced content.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[("planning", planning_skill), ("hidden", hidden_skill)],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    let docs = bundle["prompt_surface"]["supplemental_documents"]
        .as_array()
        .expect("supplemental_documents should be an array");
    assert_eq!(docs.len(), 2);

    let loaded = bundle["skills"]["loaded"]
        .as_array()
        .expect("loaded should be an array");
    assert_eq!(loaded.len(), 2);
    assert_eq!(bundle["skills"]["available"], serde_json::json!([]));
    assert_eq!(bundle["skills"]["missing"], serde_json::json!([]));

    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");
    assert!(system_instruction.contains("Explicitly referenced content."));
}

#[test]
fn build_launch_bundle_orders_skills_by_type_and_bookends_principles() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
skills: [reference_a, principle_a, guardrail_a, reference_b]
---
Review code changes."#;

    let reference_a = "---\nname: reference_a\ndescription: Ref A\nmetadata:\n  type: reference\n---\nReference A body.";
    let principle_a = "---\nname: principle_a\ndescription: Principle A\nmetadata:\n  type: principle\n---\nPrinciple body.";
    let guardrail_a = "---\nname: guardrail_a\ndescription: Guardrail A\nmetadata:\n  type: guardrail\n---\nGuardrail body.";
    let reference_b = "---\nname: reference_b\ndescription: Ref B\nmetadata:\n  type: unknown-kind\n---\nReference B body.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[
            ("reference_a", reference_a),
            ("principle_a", principle_a),
            ("guardrail_a", guardrail_a),
            ("reference_b", reference_b),
        ],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    let docs = bundle["prompt_surface"]["supplemental_documents"]
        .as_array()
        .expect("supplemental_documents should be an array");
    let ordered_names = docs
        .iter()
        .map(|doc| doc["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        ordered_names,
        vec!["principle_a", "guardrail_a", "reference_a", "reference_b"]
    );

    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");

    let principle_index = system_instruction
        .find("# Skill: principle_a")
        .expect("system instruction should include principle skill");
    let guardrail_index = system_instruction
        .find("# Skill: guardrail_a")
        .expect("system instruction should include guardrail skill");
    let reference_a_index = system_instruction
        .find("# Skill: reference_a")
        .expect("system instruction should include reference skill");
    let report_index = system_instruction
        .find("# Report")
        .expect("system instruction should include report block");

    assert!(principle_index < guardrail_index);
    assert!(guardrail_index < reference_a_index);
    assert!(reference_a_index < report_index);

    let after_report = &system_instruction[(report_index + "# Report".len())..];
    assert!(
        !after_report.contains("Principle body."),
        "principle bookend should no longer appear after report"
    );
}

#[test]
fn build_launch_bundle_merges_extra_skills_after_profile_dedupes_and_tracks_missing() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
skills: [planning]
---
Review code changes."#;
    let planning_skill = "---\nname: planning\ndescription: Plan tasks\nmetadata:\n  type: reference\n---\nPlanning content.";
    let extra_skill = "---\nname: extra_skill\ndescription: Extra helper\nmetadata:\n  type: reference\n---\nExtra content.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[("planning", planning_skill), ("extra_skill", extra_skill)],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.args([
        "build",
        "launch-bundle",
        "--agent",
        "reviewer",
        "--skill",
        "planning,missing_skill,extra_skill,extra_skill",
    ]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    let loaded_names = bundle["skills"]["loaded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(loaded_names, vec!["planning", "extra_skill"]);
    assert_eq!(bundle["skills"]["available"], serde_json::json!([]));
    assert_eq!(
        bundle["skills"]["missing"],
        serde_json::json!(["missing_skill"])
    );

    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");
    assert!(system_instruction.contains("# Skill: planning"));
    assert!(system_instruction.contains("# Skill: extra_skill"));
    assert!(!system_instruction.contains("# Skill: missing_skill"));
}

#[test]
fn build_launch_bundle_has_canonical_prompt_surface_for_small_fixture() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
description: Review implementation
mode: subagent
model: claude-opus-4-6
skills: [principle_a, reference_a]
---
Review code changes."#;
    let principle_skill = "---\nname: principle_a\ndescription: Principle\nmetadata:\n  type: principle\n---\nPrinciple body.";
    let reference_skill = "---\nname: reference_a\ndescription: Reference\nmetadata:\n  type: reference\n---\nReference body.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[
            ("principle_a", principle_skill),
            ("reference_a", reference_skill),
        ],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");

    assert!(system_instruction.contains("# Agent Profile"));
    assert!(system_instruction.contains("Review code changes."));
    assert!(system_instruction.contains("# Skill: principle_a"));
    assert!(system_instruction.contains("Principle body."));
    assert!(system_instruction.contains("# Skill: reference_a"));
    assert!(system_instruction.contains("Reference body."));
    assert!(!system_instruction.contains("# Meridian Agents"));
    assert!(system_instruction.contains("# Report"));
    assert!(
        system_instruction
            .contains("**IMPORTANT - Your final assistant message must be the run report.**")
    );

    let profile_index = system_instruction
        .find("# Agent Profile")
        .expect("profile section");
    let principle_index = system_instruction
        .find("# Skill: principle_a")
        .expect("principle skill");
    let reference_index = system_instruction
        .find("# Skill: reference_a")
        .expect("reference skill");
    let report_index = system_instruction.find("# Report").expect("report section");
    assert!(profile_index < principle_index);
    assert!(principle_index < reference_index);
    assert!(reference_index < report_index);
}

#[test]
fn build_launch_bundle_supports_method_skill_type_order_and_section() {
    let temp = TempDir::new().unwrap();
    let bin_dir = install_fake_harnesses(temp.path(), &["claude", "codex"]);
    let agent_content = r#"---
name: reviewer
model: claude-opus-4-6
skills:
  load: [reference_a, method_a, guardrail_a, principle_a]
  available: [method_b, reference_b]
---
Review code changes."#;

    let principle_a = "---\nname: principle_a\ndescription: Principle A\nmetadata:\n  type: principle\n---\nPrinciple body.";
    let guardrail_a = "---\nname: guardrail_a\ndescription: Guardrail A\nmetadata:\n  type: guardrail\n---\nGuardrail body.";
    let method_a = "---\nname: method_a\ndescription: Method A\nmetadata:\n  type: method\n---\nMethod A body.";
    let reference_a = "---\nname: reference_a\ndescription: Ref A\nmetadata:\n  type: reference\n---\nReference A body.";
    let method_b = "---\nname: method_b\ndescription: Method B\nmetadata:\n  type: method\n---\nMethod B body should stay out of prompt.";
    let reference_b = "---\nname: reference_b\ndescription: Ref B\nmetadata:\n  type: reference\n---\nReference B body should stay out of prompt.";

    let (server, project_root) = setup_bundle_project(
        &temp,
        "bundle-source",
        agent_content,
        &[
            ("principle_a", principle_a),
            ("guardrail_a", guardrail_a),
            ("method_a", method_a),
            ("reference_a", reference_a),
            ("method_b", method_b),
            ("reference_b", reference_b),
        ],
        "",
    );

    let mut cmd = mars_cmd(&project_root, temp.path(), &server.url(API_PATH));
    cmd.env("PATH", replace_path_with(&bin_dir));
    cmd.args(["build", "launch-bundle", "--agent", "reviewer"]);

    let output = cmd.assert().success().get_output().clone();
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();

    let ordered_names = bundle["skills"]["loaded"]
        .as_array()
        .expect("loaded should be an array")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        ordered_names,
        vec!["principle_a", "guardrail_a", "method_a", "reference_a"]
    );

    let system_instruction = bundle["prompt_surface"]["system_instruction"]
        .as_str()
        .expect("system instruction should be string");

    let principle_index = system_instruction
        .find("# Skill: principle_a")
        .expect("principle skill");
    let guardrail_index = system_instruction
        .find("# Skill: guardrail_a")
        .expect("guardrail skill");
    let method_index = system_instruction
        .find("# Skill: method_a")
        .expect("method skill");
    let reference_index = system_instruction
        .find("# Skill: reference_a")
        .expect("reference skill");
    assert!(principle_index < guardrail_index);
    assert!(guardrail_index < method_index);
    assert!(method_index < reference_index);

    let method_section =
        "## Method\nWorking method to follow while loaded; principles override it.\n- method_b";
    assert!(
        system_instruction.contains(method_section),
        "expected method section in system_instruction, got:\n{system_instruction}"
    );
    let method_section_index = system_instruction
        .find(method_section)
        .expect("method section");
    let ref_section_index = system_instruction
        .find("## Reference\n- reference_b")
        .expect("reference section");
    assert!(method_section_index < ref_section_index);
    assert!(!system_instruction.contains("Method B body should stay out of prompt."));
    assert!(!system_instruction.contains("Reference B body should stay out of prompt."));
}
