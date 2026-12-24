use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::build::bundle::{AvailableSkill, LoadedSkill, SupplementalDoc};
use crate::compiler::variants::harness_skill_variant_path;
use crate::content::{ContentRoots, Lookup};
use crate::diagnostic::Diagnostic;
use mars_schema::frontmatter::{Frontmatter, SkillsSpec};
use mars_schema::item::ItemKind;

const REPORT_INSTRUCTION: &str = "# Report\n\n**IMPORTANT - Your final assistant message must be the run report.**\n\nProvide a plain markdown report in your final assistant message.\n\nInclude: what was done, key decisions made, files created/modified, verification results, and any issues or blockers.";

pub struct PromptCompilation {
    pub system_instruction: String,
    pub supplemental_documents: Vec<SupplementalDoc>,
    pub loaded_skills: Vec<LoadedSkill>,
    pub available_skills: Vec<AvailableSkill>,
    pub missing_skills: Vec<String>,
    pub warnings: Vec<Diagnostic>,
}

struct LoadedSkillDocument {
    requested_index: usize,
    document: SupplementalDoc,
    /// Raw body without `# Skill: name` heading.
    body: String,
    source_path: std::path::PathBuf,
}

struct LoadedSkillData {
    document: SupplementalDoc,
    body: String,
    source_path: std::path::PathBuf,
}

enum SkillLoadOutcome {
    Loaded(LoadedSkillData),
    Missing,
}

#[derive(Debug, Clone)]
enum AvailableSkillOutcome {
    Available(AvailableSkill),
    Missing,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_prompt_surface(
    content_roots: &ContentRoots,
    agent_body: &str,
    append_instructions: Option<&str>,
    profile_skills: &SkillsSpec,
    extra_skills: &[String],
    harness_id: &str,
    selected_model_token: &str,
    canonical_model_id: &str,
) -> PromptCompilation {
    let _ = (selected_model_token, canonical_model_id);

    let requested_load_skills = requested_skill_order(&profile_skills.load, extra_skills);
    let requested_available_skills = requested_available_skill_order(
        &profile_skills.available,
        requested_load_skills.iter().map(String::as_str),
    );

    let mut loaded_documents = Vec::new();
    let mut missing_skills = Vec::new();
    let mut warnings = Vec::new();

    for (requested_index, skill) in requested_load_skills.iter().enumerate() {
        match load_skill_document(content_roots, skill, harness_id, &mut warnings) {
            Ok(SkillLoadOutcome::Loaded(data)) => {
                loaded_documents.push(LoadedSkillDocument {
                    requested_index,
                    document: data.document,
                    body: data.body,
                    source_path: data.source_path,
                });
            }
            Ok(SkillLoadOutcome::Missing) => missing_skills.push(skill.clone()),

            Err(err) => {
                warnings.push(Diagnostic::warning("skill.unloaded", err));
                missing_skills.push(skill.clone());
            }
        }
    }

    loaded_documents.sort_by(|left, right| {
        let left_key = (
            skill_type_priority(&left.document.skill_type),
            left.requested_index,
        );
        let right_key = (
            skill_type_priority(&right.document.skill_type),
            right.requested_index,
        );
        left_key.cmp(&right_key)
    });

    let supplemental_documents = loaded_documents
        .iter()
        .map(|loaded| loaded.document.clone())
        .collect::<Vec<_>>();

    let loaded_skills = loaded_documents
        .iter()
        .map(|loaded| LoadedSkill {
            name: loaded.document.name.clone(),
            skill_type: loaded.document.skill_type.clone(),
            source_path: loaded.source_path.clone(),
            body: loaded.body.clone(),
        })
        .collect::<Vec<_>>();

    let mut available_skills = Vec::new();
    for skill in &requested_available_skills {
        match resolve_available_skill(content_roots, skill, &mut warnings) {
            Ok(AvailableSkillOutcome::Available(skill)) => available_skills.push(skill),
            Ok(AvailableSkillOutcome::Missing) => missing_skills.push(skill.clone()),

            Err(err) => {
                warnings.push(Diagnostic::warning("skill.unloaded", err));
                missing_skills.push(skill.clone());
            }
        }
    }

    let system_instruction = compose_system_instruction(
        agent_body,
        append_instructions,
        &supplemental_documents,
        &available_skills,
        REPORT_INSTRUCTION,
    );

    PromptCompilation {
        system_instruction,
        supplemental_documents,
        loaded_skills,
        available_skills,
        missing_skills,
        warnings,
    }
}

fn requested_skill_order(profile_skills: &[String], extra_skills: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();

    for name in profile_skills.iter().chain(extra_skills.iter()) {
        let normalized = name.trim();
        if normalized.is_empty() {
            continue;
        }
        if seen.insert(normalized.to_string()) {
            ordered.push(normalized.to_string());
        }
    }

    ordered
}

fn requested_available_skill_order<'a>(
    available_skills: &[String],
    loaded_skills: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut blocked = loaded_skills
        .map(|name| name.trim().to_string())
        .collect::<HashSet<_>>();
    blocked.remove("");

    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    for name in available_skills {
        let normalized = name.trim();
        if normalized.is_empty() || blocked.contains(normalized) {
            continue;
        }
        if seen.insert(normalized.to_string()) {
            ordered.push(normalized.to_string());
        }
    }
    ordered
}

fn skill_type_priority(skill_type: &str) -> u8 {
    match skill_type {
        "principle" => 0,
        "guardrail" => 1,
        "reference" => 2,
        _ => 2,
    }
}

fn load_skill_document(
    content_roots: &ContentRoots,
    skill_name: &str,
    harness_id: &str,
    warnings: &mut Vec<Diagnostic>,
) -> Result<SkillLoadOutcome, String> {
    let Some(base_skill_path) = found_skill(content_roots, skill_name, warnings)? else {
        return Ok(SkillLoadOutcome::Missing);
    };
    let skill_dir = base_skill_path
        .parent()
        .expect("skill file lookup always includes a parent directory");

    // model-invocable gates global discovery, not explicit profile references.
    // If the agent profile lists a skill, it loads regardless.
    let base = parse_skill_file(skill_name, &base_skill_path, warnings)?;
    let base_profile = base.fields;

    let selected_skill_path = harness_skill_variant_path(skill_dir, harness_id)
        .unwrap_or_else(|| base_skill_path.clone());
    let selected_body = if selected_skill_path == base_skill_path {
        base.body.trim().to_string()
    } else {
        read_skill_body(skill_name, &selected_skill_path)?
    };

    let skill_type = base_profile
        .skill_type
        .unwrap_or_else(|| "reference".to_string());

    let content = render_skill_content_block(skill_name, &selected_body);

    Ok(SkillLoadOutcome::Loaded(LoadedSkillData {
        document: SupplementalDoc {
            kind: "skill".to_string(),
            name: skill_name.to_string(),
            content,
            skill_type,
        },
        body: selected_body,
        source_path: base_skill_path,
    }))
}

fn resolve_available_skill(
    content_roots: &ContentRoots,
    skill_name: &str,
    warnings: &mut Vec<Diagnostic>,
) -> Result<AvailableSkillOutcome, String> {
    let Some(base_skill_path) = found_skill(content_roots, skill_name, warnings)? else {
        return Ok(AvailableSkillOutcome::Missing);
    };

    // model-invocable gates global discovery, not explicit profile references.
    let base_profile = parse_skill_file(skill_name, &base_skill_path, warnings)?.fields;

    let skill_type = base_profile
        .skill_type
        .clone()
        .unwrap_or_else(|| "reference".to_string());
    let description = base_profile.description.unwrap_or_default();

    Ok(AvailableSkillOutcome::Available(AvailableSkill {
        name: skill_name.to_string(),
        skill_type,
        description,
        source_path: base_skill_path,
    }))
}

/// The skill's `SKILL.md`, or `None` when it is missing; a name sync renamed on a collision
/// also warns with the names to use instead.
fn found_skill(
    content_roots: &ContentRoots,
    skill_name: &str,
    warnings: &mut Vec<Diagnostic>,
) -> Result<Option<PathBuf>, String> {
    Ok(match content_roots.skill(skill_name) {
        Lookup::Found(path) => Some(path),
        Lookup::Renamed(renamed) => {
            warnings.push(Diagnostic::warning(
                "skill.renamed",
                crate::content::not_found_message(ItemKind::Skill, skill_name, &renamed),
            ));
            None
        }
        Lookup::StaleHost => {
            warnings.push(Diagnostic::warning(
                "skill.stale_host",
                crate::content::stale_host_message(ItemKind::Skill, skill_name),
            ));
            None
        }
        Lookup::Missing => None,
    })
}

fn read_skill_body(skill_name: &str, skill_path: &Path) -> Result<String, String> {
    let raw = std::fs::read_to_string(skill_path).map_err(|err| {
        format!(
            "failed to read skill `{skill_name}` from {}: {err}",
            skill_path.display()
        )
    })?;
    let frontmatter = Frontmatter::parse(&raw).map_err(|err| {
        format!(
            "failed to parse skill `{skill_name}` from {}: {err}",
            skill_path.display()
        )
    })?;
    Ok(frontmatter.body().trim().to_string())
}

fn parse_skill_file(
    skill_name: &str,
    skill_path: &Path,
    warnings: &mut Vec<Diagnostic>,
) -> Result<mars_schema::read::Valid<mars_schema::skill::SkillProfile>, String> {
    let raw = std::fs::read_to_string(skill_path).map_err(|err| {
        format!(
            "failed to read skill `{skill_name}` from {}: {err}",
            skill_path.display()
        )
    })?;

    let valid = mars_schema::skill::read(&raw)
        .into_valid()
        .map_err(|error| {
            format!(
                "skill `{skill_name}` has invalid frontmatter in {}: {}",
                skill_path.display(),
                error.message()
            )
        })?;
    warnings.extend(valid.warnings.iter().map(|diag| {
        Diagnostic::from_schema(
            diag,
            format!(
                "skill `{skill_name}` has frontmatter warning in {}: {}",
                skill_path.display(),
                diag.message()
            ),
        )
    }));
    Ok(valid)
}

fn render_skill_content_block(skill_name: &str, body: &str) -> String {
    if body.is_empty() {
        format!("# Skill: {skill_name}")
    } else {
        format!("# Skill: {skill_name}\n\n{body}")
    }
}

fn compose_system_instruction(
    agent_body: &str,
    append_instructions: Option<&str>,
    supplemental_documents: &[SupplementalDoc],
    available_skills: &[AvailableSkill],
    report_instruction: &str,
) -> String {
    let mut blocks: Vec<String> = Vec::new();

    let body = agent_body.trim();
    if !body.is_empty() {
        blocks.push(format!("# Agent Profile\n\n{body}"));
    }

    if let Some(extra) = append_instructions
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        blocks.push(extra.to_string());
    }

    // Auto-loaded skills: full content, already sorted by type priority
    // (principles first, then guardrails, then others).
    // Each skill has its own `# Skill: name` heading — no intermediate
    // wrapper headings that would break markdown hierarchy.
    for doc in supplemental_documents {
        let content = doc.content.trim();
        if !content.is_empty() {
            blocks.push(content.to_string());
        }
    }

    // Available skills: names only, grouped by type. Meridian renders descriptions
    // itself, so the two formats are independent.
    if !available_skills.is_empty() {
        let mut avail_block = String::from(
            "# Available Skills\n\nNot yet loaded. Load proactively when the task fits.",
        );
        for (type_label, type_key, description) in &[
            (
                "Principles",
                "principle",
                "Override other guidance when loaded.",
            ),
            (
                "Guardrails",
                "guardrail",
                "Load before acting in sensitive areas.",
            ),
            (
                "Mode-shift",
                "mode-shift",
                "Change how you operate when loaded.",
            ),
            (
                "Checkpoint",
                "checkpoint",
                "Load at decision points to verify before continuing.",
            ),
        ] {
            let skills: Vec<_> = available_skills
                .iter()
                .filter(|s| s.skill_type == *type_key)
                .collect();
            if !skills.is_empty() {
                avail_block.push_str(&format!("\n\n## {type_label}\n{description}"));
                for skill in skills {
                    avail_block.push_str(&format!("\n- {}", skill.name));
                }
            }
        }
        let other_skills: Vec<_> = available_skills
            .iter()
            .filter(|s| {
                s.skill_type != "principle"
                    && s.skill_type != "guardrail"
                    && s.skill_type != "mode-shift"
                    && s.skill_type != "checkpoint"
            })
            .collect();
        if !other_skills.is_empty() {
            let mut seen_types: Vec<&str> = Vec::new();
            for s in &other_skills {
                if !seen_types.contains(&s.skill_type.as_str()) {
                    seen_types.push(&s.skill_type);
                }
            }
            for type_key in &seen_types {
                let group: Vec<_> = other_skills
                    .iter()
                    .filter(|s| s.skill_type == *type_key)
                    .collect();
                let mut capitalized = type_key.to_string();
                if let Some(first) = capitalized.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                avail_block.push_str(&format!("\n\n## {capitalized}"));
                for skill in group {
                    avail_block.push_str(&format!("\n- {}", skill.name));
                }
            }
        }
        blocks.push(avail_block);
    }

    blocks.push(report_instruction.to_string());

    blocks.join("\n\n")
}
