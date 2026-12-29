//! Per-harness skill lowering: one pipeline that reads the harness's row in `compiler::lowering`.

use serde_yaml::{Mapping, Value};

use crate::compiler::agents::lower::{body_line_ending, load_directive};
use crate::compiler::lossiness::{Lossiness, LossyField, Lost, LoweredOutput, LoweredSibling};
use crate::compiler::lowering::{ModelOff, UserOff, lowering};
use mars_schema::HarnessId;
use mars_schema::skill::{self, SkillProfile};

fn yk(s: &str) -> Value {
    Value::String(s.to_string())
}
fn ys(s: &str) -> Value {
    Value::String(s.to_string())
}

// Skill user-invocable lowering keys off the resolved value only, unlike agent lowering.
fn user_invocation_disabled(profile: &SkillProfile) -> bool {
    !profile.user_invocable
}

/// Explicit `model-invocable: false`.
fn model_invocation_explicitly_off(profile: &SkillProfile) -> bool {
    profile.had_model_invocable_field && !profile.model_invocable
}

/// A field the target has no place for, dropped without a warning.
fn dropped(field: &str, target: &str) -> LossyField {
    LossyField {
        field: field.to_string(),
        target: target.to_string(),
        classification: Lossiness::Quiet {
            why: "skills carry no tool or network restriction",
        },
    }
}

fn render(yaml: Mapping, body: &str) -> Vec<u8> {
    if yaml.is_empty() {
        return body.as_bytes().to_vec();
    }
    let mut yaml_str = serde_yaml::to_string(&yaml).expect("skill frontmatter should serialize");
    if let Some(stripped) = yaml_str.strip_prefix("---\n") {
        yaml_str = stripped.to_string();
    }
    let mut out = String::from("---\n");
    out.push_str(&yaml_str);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("---\n");
    out.push_str(body);
    out.into_bytes()
}

fn insert_identity(yaml: &mut Mapping, profile: &SkillProfile) {
    if let Some(name) = &profile.name {
        yaml.insert(yk("name"), ys(name));
    }
    if let Some(description) = &profile.description {
        yaml.insert(yk("description"), ys(description));
    }
}

fn insert_license_metadata(yaml: &mut Mapping, profile: &SkillProfile) {
    if let Some(license) = &profile.license {
        yaml.insert(yk("license"), ys(license));
    }
    if let Some(metadata) = &profile.metadata {
        yaml.insert(yk("metadata"), metadata.clone());
    }
}

/// Write the harness's `harness-overrides` block into the frontmatter. A key Mars lowers
/// itself keeps Mars's value and is reported as dropped; `reserved` also covers keys Mars
/// would lower but had no value for.
fn insert_overrides(
    yaml: &mut Mapping,
    profile: &SkillProfile,
    harness: HarnessId,
    reserved: &[&str],
    lossy_fields: &mut Vec<LossyField>,
) {
    let Some(block) = profile.harness_overrides.get(&harness) else {
        return;
    };
    for (key, value) in block {
        if reserved.contains(&key.as_str()) || yaml.contains_key(yk(key)) {
            lossy_fields.push(dropped(
                &format!("harness-overrides.{harness}.{key}"),
                harness.display_name(),
            ));
        } else {
            yaml.insert(
                yk(key),
                serde_yaml::to_value(value).expect("override value should serialize"),
            );
        }
    }
}

fn insert_disable_model_invocation(yaml: &mut Mapping, profile: &SkillProfile) {
    if !profile.model_invocable {
        yaml.insert(yk("disable-model-invocation"), Value::Bool(true));
    }
}

fn record_user_invocation_loss(
    lossy_fields: &mut Vec<LossyField>,
    profile: &SkillProfile,
    target_name: &str,
) {
    if user_invocation_disabled(profile) {
        lossy_fields.push(dropped("user-invocable", target_name));
    }
}

/// A target with no switch for `model-invocable: false` keeps the skill selectable by the model.
fn record_model_invocation_loss(
    lossy_fields: &mut Vec<LossyField>,
    profile: &SkillProfile,
    target_name: &str,
) {
    if model_invocation_explicitly_off(profile) {
        lossy_fields.push(LossyField {
            field: "model-invocable".to_string(),
            target: target_name.to_string(),
            classification: Lossiness::Dropped(Lost::Invocation),
        });
    }
}

/// A Claude skill's own keys that restrict or guard, which no other harness's skill file has a
/// place for (`harness-overrides.claude` is written to `.claude/` only).
fn record_claude_only_losses(
    lossy_fields: &mut Vec<LossyField>,
    profile: &SkillProfile,
    target_name: &str,
) {
    let Some(block) = profile.harness_overrides.get(&HarnessId::Claude) else {
        return;
    };
    for key in block.keys() {
        let lost = match key.as_str() {
            "hooks" => Lost::Hooks,
            "disallowed-tools" | "disallowedTools" => Lost::Tool,
            _ => continue,
        };
        lossy_fields.push(LossyField {
            field: format!("harness-overrides.claude.{key}"),
            target: target_name.to_string(),
            classification: Lossiness::Dropped(lost),
        });
    }
}

/// The files Mars may have generated in a skill's folder for `harness`, whether or not this skill
/// has them now: a target copy that held one before it stopped (the skill became model-invocable,
/// a Mars that renders differently) counts it as shipped only when that reproduces the lock's
/// checksum (`target_sync::skill::shipped`). One Mars writes at most one of them.
pub(crate) fn generated_siblings(harness: HarnessId) -> Vec<&'static str> {
    match lowering(harness).skill.model_off {
        // Mars 0.50 and older wrote the policy beside `SKILL.md`, where Codex does not read it.
        ModelOff::PolicyFile(path) => vec![path, "openai.yaml"],
        ModelOff::Key | ModelOff::Lost => Vec::new(),
    }
}

/// Codex's policy file for a skill that states `model-invocable`, in place of the package's own
/// (`shipped`): its other keys stay and only the policy is set. `None` when what the package
/// ships, or the default without a file, already says it.
fn codex_policy_file(
    path: &str,
    profile: &SkillProfile,
    shipped: Option<&str>,
) -> Option<LoweredSibling> {
    const KEY: &str = "allow_implicit_invocation";
    if !profile.had_model_invocable_field {
        return None;
    }
    // Codex ignores a file it cannot parse, so one is replaced: the restriction has to hold.
    let mut doc: Mapping = shipped
        .and_then(|text| serde_yaml::from_str(text).ok())
        .unwrap_or_default();
    let mut policy = doc
        .get("policy")
        .and_then(Value::as_mapping)
        .cloned()
        .unwrap_or_default();
    let allows = policy.get(KEY).and_then(Value::as_bool).unwrap_or(true);
    if allows == profile.model_invocable {
        return None;
    }
    policy.insert(yk(KEY), Value::Bool(profile.model_invocable));
    doc.insert(yk("policy"), Value::Mapping(policy));
    Some(LoweredSibling {
        rel_path: path.into(),
        bytes: serde_yaml::to_string(&doc)
            .expect("Codex policy file should serialize")
            .into_bytes(),
    })
}

/// The body with a first line that has the skill's own `skills.load` loaded: no harness loads a
/// skill's companions itself. Only a harness's copy gets it: what reads `.mars/` or a launch bundle
/// loads them. `skills.available` needs no line, because the skill's text says when to use one.
fn with_load_directive(profile: &SkillProfile, body: &str) -> String {
    let companions = (profile.skills.load.iter())
        .filter(|name| Some(*name) != profile.name.as_ref())
        .map(String::as_str)
        .collect::<indexmap::IndexSet<_>>();
    if companions.is_empty() {
        return body.to_owned();
    }
    let line_ending = body_line_ending(body);
    let gap = if body.is_empty() || body.starts_with(['\r', '\n']) {
        ""
    } else {
        line_ending
    };
    let directive = load_directive(companions.into_iter());
    format!("{directive}{line_ending}{gap}{body}")
}

/// `shipped` reads a file of the skill's own folder, for a target that keeps the policy in one.
pub fn lower_skill_for_harness(
    harness: HarnessId,
    profile: &SkillProfile,
    body: &str,
    shipped: impl Fn(&str) -> Option<String>,
) -> LoweredOutput {
    let keys = lowering(harness).skill;
    let mut yaml = Mapping::new();
    let mut lossy_fields = Vec::new();
    let mut siblings = Vec::new();
    let target_name = harness.display_name();
    let body = &with_load_directive(profile, body);

    for (field, present) in [
        ("skills.available", !profile.skills.available.is_empty()),
        ("subagents", !profile.subagents.is_empty()),
    ] {
        if present {
            lossy_fields.push(LossyField {
                field: field.to_string(),
                target: target_name.to_string(),
                classification: Lossiness::MeridianOnly,
            });
        }
    }
    insert_identity(&mut yaml, profile);
    insert_license_metadata(&mut yaml, profile);
    match keys.model_off {
        ModelOff::Key => insert_disable_model_invocation(&mut yaml, profile),
        ModelOff::PolicyFile(path) => {
            siblings.extend(codex_policy_file(path, profile, shipped(path).as_deref()));
        }
        ModelOff::Lost => record_model_invocation_loss(&mut lossy_fields, profile, target_name),
    }
    match keys.user_off {
        UserOff::Key(key, value) => {
            if user_invocation_disabled(profile) {
                yaml.insert(yk(key), Value::Bool(value));
            }
        }
        UserOff::Lost => record_user_invocation_loss(&mut lossy_fields, profile, target_name),
    }

    insert_overrides(
        &mut yaml,
        profile,
        harness,
        skill::LOWERED_KEYS,
        &mut lossy_fields,
    );

    if harness != HarnessId::Claude {
        record_claude_only_losses(&mut lossy_fields, profile, target_name);
    }
    if let Some(limit) = lowering(harness).skill_body_limit
        && body.len() > limit
    {
        lossy_fields.push(LossyField {
            field: format!("body past {limit} bytes"),
            target: target_name.to_string(),
            classification: Lossiness::Dropped(Lost::Body),
        });
    }

    LoweredOutput {
        bytes: render(yaml, body),
        lossy_fields,
        project_losses: Vec::new(),
        siblings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::lossiness::{Lossiness, LossyField};

    fn parse_profile(content: &str) -> SkillProfile {
        mars_schema::skill::read(content).fields.unwrap()
    }

    fn profile() -> SkillProfile {
        parse_profile(
            "---\nname: skill\ndescription: desc\nmodel-invocable: false\ntools:\n  Bash(git *): allow\nlicense: MIT\nmetadata:\n  owner: team\nextra: stripped\n---\nBody\n",
        )
    }

    fn user_invocable_false_profile() -> SkillProfile {
        parse_profile("---\nname: skill\ndescription: desc\nuser-invocable: false\n---\nBody\n")
    }

    fn both_false_profile() -> SkillProfile {
        parse_profile(
            "---\nname: skill\ndescription: desc\nmodel-invocable: false\nuser-invocable: false\n---\nBody\n",
        )
    }

    fn is_quiet(lossy_fields: &[LossyField], field: &str, target: &str) -> bool {
        lossy_fields.iter().any(|f| {
            f.field == field
                && f.target == target
                && matches!(f.classification, Lossiness::Quiet { .. })
        })
    }

    #[test]
    fn claude_emits_user_invocable_false() {
        let lowered = lower_skill_for_harness(
            HarnessId::Claude,
            &user_invocable_false_profile(),
            "Body\n",
            |_| None,
        );
        let out = String::from_utf8(lowered.bytes).unwrap();
        assert!(out.contains("user-invocable: false"));
        assert!(lowered.lossy_fields.is_empty());
    }

    #[test]
    fn claude_both_false() {
        let lowered =
            lower_skill_for_harness(HarnessId::Claude, &both_false_profile(), "Body\n", |_| None);
        let out = String::from_utf8(lowered.bytes).unwrap();
        assert!(out.contains("disable-model-invocation: true"));
        assert!(out.contains("user-invocable: false"));
        assert!(lowered.lossy_fields.is_empty());
    }

    #[test]
    fn codex_policy_keeps_the_other_keys_of_the_packages_own_file() {
        let shipped = |policy: &str| {
            let text = format!("interface:\n  display_name: Mine\n{policy}");
            move |path: &str| (path == "agents/openai.yaml").then(|| text.clone())
        };
        let mut profile = profile();
        let siblings = |profile: &SkillProfile, policy: &str| {
            lower_skill_for_harness(HarnessId::Codex, profile, "Body\n", shipped(policy)).siblings
        };

        let hidden = siblings(&profile, "");
        assert_eq!(
            String::from_utf8(hidden[0].bytes.clone()).unwrap(),
            "interface:\n  display_name: Mine\npolicy:\n  allow_implicit_invocation: false\n"
        );
        let already = "policy:\n  allow_implicit_invocation: false\n";
        assert!(siblings(&profile, already).is_empty());

        profile.model_invocable = true;
        let kept_loadable = siblings(&profile, already);
        assert!(
            String::from_utf8(kept_loadable[0].bytes.clone())
                .unwrap()
                .contains("allow_implicit_invocation: true")
        );
        assert!(siblings(&profile, "").is_empty());
    }

    #[test]
    fn codex_explicit_false_emits_openai_yaml_no_lossiness() {
        let profile = parse_profile(
            "---\nname: skill\ndescription: desc\nmodel-invocable: false\n---\nBody\n",
        );
        let lowered = lower_skill_for_harness(HarnessId::Codex, &profile, "Body\n", |_| None);
        assert!(!is_quiet(&lowered.lossy_fields, "model-invocable", "Codex"));
        assert_eq!(lowered.siblings.len(), 1);
        let sibling = String::from_utf8(lowered.siblings[0].bytes.clone()).unwrap();
        assert!(sibling.contains("policy:"));
        assert!(sibling.contains("allow_implicit_invocation: false"));
    }

    #[test]
    fn codex_drops_user_invocable_false() {
        let lowered = lower_skill_for_harness(
            HarnessId::Codex,
            &user_invocable_false_profile(),
            "Body\n",
            |_| None,
        );
        assert!(is_quiet(&lowered.lossy_fields, "user-invocable", "Codex"));
    }

    #[test]
    fn opencode_drops_user_invocable_false() {
        let lowered = lower_skill_for_harness(
            HarnessId::OpenCode,
            &user_invocable_false_profile(),
            "Body\n",
            |_| None,
        );
        assert!(is_quiet(
            &lowered.lossy_fields,
            "user-invocable",
            "OpenCode"
        ));
    }

    #[test]
    fn pi_model_false_emits_disable_model_invocation() {
        let lowered = lower_skill_for_harness(HarnessId::Pi, &profile(), "Body\n", |_| None);
        let out = String::from_utf8(lowered.bytes).unwrap();
        assert!(out.contains("disable-model-invocation: true"));
    }

    #[test]
    fn pi_drops_user_invocable_false() {
        let lowered = lower_skill_for_harness(
            HarnessId::Pi,
            &user_invocable_false_profile(),
            "Body\n",
            |_| None,
        );
        let out = String::from_utf8(lowered.bytes).unwrap();
        assert!(!out.contains("user-invocable"));
        assert!(is_quiet(&lowered.lossy_fields, "user-invocable", "Pi"));
    }

    #[test]
    fn agy_hides_the_slash_command_for_user_invocable_false() {
        let lowered = lower_skill_for_harness(
            HarnessId::Agy,
            &user_invocable_false_profile(),
            "Body\n",
            |_| None,
        );
        let out = String::from_utf8(lowered.bytes).unwrap();
        assert!(out.contains("disable-slash-command: true"), "{out}");
        assert!(!out.contains("user-invocable"), "{out}");
        assert!(lowered.lossy_fields.is_empty());
    }

    #[test]
    fn model_invocable_false_is_a_lost_restriction_where_no_switch_exists() {
        for (harness, target) in [
            (HarnessId::Agy, "Antigravity"),
            (HarnessId::OpenCode, "OpenCode"),
        ] {
            let lowered = lower_skill_for_harness(harness, &profile(), "Body\n", |_| None);
            let out = String::from_utf8(lowered.bytes).unwrap();
            assert!(
                out.contains("description: desc"),
                "description stays: {out}"
            );
            assert!(
                lowered
                    .lossy_fields
                    .iter()
                    .any(|f| f.field == "model-invocable"
                        && f.target == target
                        && matches!(f.classification, Lossiness::Dropped(_)))
            );
        }
    }
}
