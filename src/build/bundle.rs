use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

use crate::compiler::agents::opencode_permission::PermissionRule;
use mars_schema::network::{NetworkHost, NetworkPolicy};
use mars_schema::tool_policy::ToolRule;

pub const SLOT_PLACEHOLDER: &str = "###SLOT###";

#[derive(Debug, Clone, Serialize)]
pub struct LaunchBundle {
    pub version: u32,
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_source_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_body: Option<String>,
    /// Extra instructions appended to the system prompt from matching model aliases, the agent
    /// overlay, and the agent's model entry or `model-policies` rule, in append order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub append_instructions: Vec<AppendInstructionPiece>,
    pub routing: Routing,
    pub execution_policy: ExecutionPolicy,
    pub prompt_surface: PromptSurface,
    pub scaffold_slots: ScaffoldSlots,
    pub tools: ToolsSpec,
    pub skills: Skills,
    pub provenance: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

/// One resolved `append_instructions` piece in the launch bundle and CLI views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppendInstructionPiece {
    /// Where the piece came from: `"alias"`, `"overlay"`, `"overlay-model-policy"`,
    /// `"profile-model-policy"`, or `"settings-model-policy"`.
    pub source: String,
    /// Alias name, agent name, or model/rule name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Config file path or `"mars.lock"` / profile path where the piece was authored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The instruction text.
    pub text: String,
}

/// An `append_instructions` piece from a lower layer that a higher layer replaced or cleared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplacedInstructionPiece {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Routing {
    pub model: String,
    pub model_token: String,
    pub provider_constraint: Option<String>,
    pub harness: String,
    pub selection_kind: String,
    pub match_evidence: String,
    pub harness_model: String,
    pub harness_model_source: String,
    pub harness_model_confidence: String,
    /// Diagnostic only: probe/catalog slug candidates for the selected harness.
    /// Consumers should run `harness_model` verbatim and ignore this unless debugging.
    pub candidate_slugs: Vec<String>,
    /// The models.dev row of the model the harness runs, or `null` when there is none. Mars
    /// joins the row once, per harness, for effort; consumers price from it instead of
    /// re-joining.
    pub catalog_row: Option<CatalogRow>,
    pub route_trace: crate::routing::report::RouteDecisionReport,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogRow {
    pub provider_key: String,
    pub id: String,
    pub cost_input: Option<f64>,
    pub cost_output: Option<f64>,
    pub cost_cache_read: Option<f64>,
    pub cost_cache_write: Option<f64>,
}

impl From<&mars_schema::models::CachedModel> for CatalogRow {
    fn from(row: &mars_schema::models::CachedModel) -> Self {
        Self {
            provider_key: row.provider_key.clone(),
            id: row.id.clone(),
            cost_input: row.cost_input,
            cost_output: row.cost_output,
            cost_cache_read: row.cost_cache_read,
            cost_cache_write: row.cost_cache_write,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ExecutionPolicy {
    pub effort: Option<String>,
    pub approval: Option<String>,
    pub sandbox: Option<String>,
    pub network: ExecutionNetworkPolicy,
    pub autocompact: Option<u32>,
    pub autocompact_pct: Option<u8>,
    pub timeout: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_config: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExecutionNetworkPolicy {
    pub mode: Option<NetworkPolicy>,
    pub allow: Vec<NetworkHost>,
    pub deny: Vec<NetworkHost>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PromptSurface {
    pub system_instruction: String,
    pub supplemental_documents: Vec<SupplementalDoc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScaffoldSlots {
    pub completion_contract: String,
    pub context_prompt: String,
    pub user_prompt_file: String,
    pub context_files: String,
    pub prior_session_context: String,
    pub spawn_metadata: String,
}

impl ScaffoldSlots {
    pub fn placeholders() -> Self {
        Self {
            completion_contract: SLOT_PLACEHOLDER.to_string(),
            context_prompt: SLOT_PLACEHOLDER.to_string(),
            user_prompt_file: SLOT_PLACEHOLDER.to_string(),
            context_files: SLOT_PLACEHOLDER.to_string(),
            prior_session_context: SLOT_PLACEHOLDER.to_string(),
            spawn_metadata: SLOT_PLACEHOLDER.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SupplementalDoc {
    pub kind: String,
    pub name: String,
    pub content: String,
    pub skill_type: String,
}

/// The agent's tool policy for the resolved harness.
///
/// `rules` is the contract: one entry per policy statement, carrying the canonical
/// capability for meaning, the harness-native permission names for emission and the unscoped
/// harness tool names for availability projection. `allowed`,
/// `disallowed` and `mcp` are flat native-name lists derived from `rules` for consumers that
/// predate it; they cannot express `ask`, `*`, or which capability a name came from.
/// In particular, `mcp` contains permission names, never MCP server definitions or commands.
/// `capability_natives` is independent of the profile and always names the capabilities a
/// launcher may deny as platform policy.
#[derive(Debug, Clone, Serialize)]
pub struct ToolsSpec {
    pub rules: Vec<ToolRuleSpec>,
    /// Always `[]`: it listed the rules a project-wide deny covers, which now stay in `rules`
    /// with a `note`. Kept for one release so a reader of the field still finds it.
    pub set_aside: Vec<serde_json::Value>,
    pub capability_natives: BTreeMap<String, CapabilityNativeSpec>,
    pub allowed: Vec<String>,
    pub disallowed: Vec<String>,
    pub mcp: Vec<String>,
    /// OpenCode only: the `permission` map Mars writes to the agent's native file, as a list in
    /// the order OpenCode's last-match rule reads it, and an empty list when Mars writes none.
    /// It is built from the same effective rules as `rules` and the agent's
    /// `harness-overrides.opencode.permission`, never looser than either, so a launcher applies
    /// it instead of deriving its own. Omitted for other harnesses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opencode_permission: Option<Vec<PermissionRule>>,
}

/// How the resolved harness spells one capability that a launcher may gate independently of
/// the profile's tool rules.
#[derive(Debug, Clone, Serialize)]
pub struct CapabilityNativeSpec {
    pub native: Vec<String>,
    pub native_status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

/// One tool-policy statement as the resolved harness spells it: the rule's own
/// `{capability, pattern, action, origin}` (see [`ToolRule`]'s serialization) plus the names.
#[derive(Debug, Clone, Serialize)]
pub struct ToolRuleSpec {
    #[serde(flatten)]
    pub rule: ToolRule,
    /// The harness's names for this rule: one per native tool the capability covers, with the
    /// pattern appended as `name(pattern)`. Empty unless `native_status` is `known`, and
    /// possibly empty for a known rule a stricter rule covers or takes the name from.
    pub native: Vec<String>,
    /// The unscoped harness tool names this rule concerns. Permission engines can
    /// name a scoped category rather than the tool being made available (for example Claude
    /// `write(path)` uses `Edit(path)` but concerns the `Write` tool). Empty whenever `native`
    /// is empty, with the same `native_status` applying to both fields.
    pub native_tools: Vec<String>,
    /// The `--settings` permission strings (`command(git reset --hard)`) a launcher applies for
    /// this rule's action, Mars's own translation for a harness that takes them per launch
    /// (`agy`). Present only on a rule Mars carries; the other fields keep their meaning.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_permission: Option<Vec<String>>,
    /// `known`: `native` names it. `absent`: the harness has no such tool, so there is nothing
    /// to enforce. `unknown`: Mars cannot name it for this harness, a gap to report. Omitted
    /// for `*`, which names no tool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_status: Option<&'static str>,
    /// Why a consumer cannot rely on this rule alone, and the only channel for a permission
    /// gap: Mars adds nothing to `warnings[]`. Present when `native_status` is `unknown` (the
    /// reason Mars could not name the rule, for example "codex loads skills by reading files;
    /// no switch") and on a `known` rule whose projection has broader effects or whose native
    /// permission is shared with another rule, or a project-wide deny an agent rule may override.
    /// Every note that applies, joined with `; `.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The stricter rule that wins every call this rule would match (or every name it has on
    /// this harness), as its author wrote it. Present means the rule never applies; `native`
    /// and `native_tools` are then empty. Omitted otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_by: Option<mars_schema::tool_project::CoveredBy>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Skills {
    pub loaded: Vec<LoadedSkill>,
    pub available: Vec<AvailableSkill>,
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadedSkill {
    pub name: String,
    pub skill_type: String,
    pub source_path: PathBuf,
    /// Raw skill body without heading. Consumers render headings themselves.
    pub body: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AvailableSkill {
    pub name: String,
    pub skill_type: String,
    pub description: String,
    pub source_path: PathBuf,
}
