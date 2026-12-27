//! `fixtures/skills/<case>/`: `request.json` (`base`: an Agent's own skills or null, `layers`: the
//! `skills` tables above it, lowest first) and `expected.json`, what `composeSkills` returns.

use std::fs;

use mars_schema::{frontmatter::SkillsSpec, skill_overlay::AgentSkillsOverlay};

mod common;

#[derive(serde::Deserialize)]
struct Request {
    base: Option<SkillsSpec>,
    layers: Vec<AgentSkillsOverlay>,
}

#[test]
fn skills_fixtures_match() {
    for case in common::cases("skills") {
        let request: Request =
            serde_json::from_slice(&fs::read(case.join("request.json")).unwrap()).unwrap();
        let base = request.base.unwrap_or_default();
        let skills = (request.layers.iter()).fold(base.clone(), |below, layer| layer.apply(&below));
        common::assert_file(&case.join("expected.json"), &common::pretty(&skills));

        // Config files compose before the Agent they apply to is known.
        let one = (request.layers.iter()).fold(AgentSkillsOverlay::default(), |lower, higher| {
            higher.over(&lower)
        });
        assert_eq!(one.apply(&base), skills, "{}", case.display());
    }
}
