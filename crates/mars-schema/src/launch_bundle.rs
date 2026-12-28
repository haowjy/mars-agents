//! Launch bundle wire contract: the JSON `mars build launch-bundle` prints and a launcher reads
//! through [`read`]. Both sides use these types, so a launcher sees every field Mars writes and
//! cannot silently miss one it should act on.
//!
//! Every type derives both `Serialize` and `Deserialize`; conversions from the binary's own
//! routing trace and config scope stay there.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::append_instructions::AppendInstructionPiece;
use crate::diagnostic::Severity;
use crate::models::CachedModel;
use crate::network::{NetworkHost, NetworkPolicy};
use crate::tool_policy::ToolRule;
use crate::tool_project::CoveredBy;

/// The launch bundle wire version.
///
/// Bump this when an older reader would get the launch wrong or could not read the bundle:
/// - a field a launcher must act on (a restriction, instructions, a setting) is added: a reader
///   that ignores it launches an agent with less than its author wrote;
/// - any field is removed, renamed or changes type or meaning, `route_trace` included;
/// - a field typed here as an enum gains a value, even an informative one: [`read`] refuses a
///   value it does not know.
///
/// A new field that is only informative does not bump it: a reader ignores unknown fields. Give
/// that field `Option` or `#[serde(default)]`, so this reader still reads the bundles an older
/// Mars printed at the same version.
pub const LAUNCH_BUNDLE_VERSION: u32 = 5;

#[derive(Debug, thiserror::Error)]
pub enum LaunchBundleError {
    #[error("unsupported launch bundle version {found}; this reader supports version {supported}")]
    UnsupportedVersion { found: u32, supported: u32 },
    #[error("launch bundle has no `version` field")]
    MissingVersion,
    #[error("launch bundle `version` must be a number, found {found}")]
    InvalidVersion { found: String },
    #[error("invalid launch bundle: {0}")]
    Json(#[from] serde_json::Error),
}

/// Read a launch bundle, refusing a version other than [`LAUNCH_BUNDLE_VERSION`] before it reads
/// the rest. Unknown fields are ignored.
pub fn read(json: &str) -> Result<LaunchBundle, LaunchBundleError> {
    let value: serde_json::Value = serde_json::from_str(json)?;
    let raw = value
        .get("version")
        .ok_or(LaunchBundleError::MissingVersion)?;
    let Some(version) = raw.as_u64().and_then(|version| u32::try_from(version).ok()) else {
        return Err(LaunchBundleError::InvalidVersion {
            found: raw.to_string(),
        });
    };
    if version != LAUNCH_BUNDLE_VERSION {
        return Err(LaunchBundleError::UnsupportedVersion {
            found: version,
            supported: LAUNCH_BUNDLE_VERSION,
        });
    }
    serde_json::from_value(value).map_err(LaunchBundleError::from)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchBundle {
    pub version: u32,
    pub root: Root,
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_source_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_body: Option<String>,
    /// Extra instructions appended to the system prompt from `[settings]`, matching model
    /// aliases, the agent overlay, and the agent's model entry or `model-policies` rule, in append order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub append_instructions: Vec<AppendInstructionPiece>,
    pub routing: Routing,
    pub execution_policy: ExecutionPolicy,
    pub prompt_surface: PromptSurface,
    pub scaffold_slots: ScaffoldSlots,
    pub tools: ToolsSpec,
    pub skills: Skills,
    /// The agents this one is offered, and whether it may start any: its profile's `subagents` with the config
    /// files' `[agents.<name>]` applied. A launcher decides from this list, never from the
    /// profile file. A name here need not be installed.
    pub subagents: Vec<String>,
    pub provenance: BTreeMap<String, String>,
    pub warnings: Vec<String>,
    /// Notices about state outside the root (a renamed variable, a config file at an old path).
    /// The CLI adds them when it prints, as it does to every `--json` object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Notice>,
}

/// One entry of [`LaunchBundle::diagnostics`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub level: Severity,
    pub code: String,
    pub message: String,
}

/// The project or user level the bundle was built from, as every `--json` object reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Root {
    pub kind: RootKind,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RootKind {
    Project,
    User,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub route_trace: RouteDecisionReport,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogRow {
    pub provider_key: String,
    pub id: String,
    pub cost_input: Option<f64>,
    pub cost_output: Option<f64>,
    pub cost_cache_read: Option<f64>,
    pub cost_cache_write: Option<f64>,
}

impl From<&CachedModel> for CatalogRow {
    fn from(row: &CachedModel) -> Self {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionNetworkPolicy {
    pub mode: Option<NetworkPolicy>,
    pub allow: Vec<NetworkHost>,
    pub deny: Vec<NetworkHost>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptSurface {
    pub system_instruction: String,
    pub supplemental_documents: Vec<SupplementalDoc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScaffoldSlots {
    pub completion_contract: String,
    pub context_prompt: String,
    pub user_prompt_file: String,
    pub context_files: String,
    pub prior_session_context: String,
    pub spawn_metadata: String,
}

pub const SLOT_PLACEHOLDER: &str = "###SLOT###";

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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsSpec {
    pub rules: Vec<ToolRuleSpec>,
    /// Always `[]`: it listed the rules a project-wide deny covers, which now stay in `rules`
    /// with a `note`. Kept for one release so a reader of the field still finds it;
    /// optional here so that removing it needs no version bump.
    #[serde(default)]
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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityNativeSpec {
    pub native: Vec<String>,
    pub native_status: NativeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Whether Mars can name a rule's tool on the resolved harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeStatus {
    /// The harness has the tool and Mars knows its native name.
    Known,
    /// The harness has no such tool, so there is nothing to enforce.
    Absent,
    /// Mars cannot name it for this harness; `note` gives the reason.
    Unknown,
}

/// One tool-policy statement as the resolved harness spells it: the rule's own
/// `{capability, pattern, action, origin}` (see [`ToolRule`]'s serialization) plus the names.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub native_status: Option<NativeStatus>,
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
    pub covered_by: Option<CoveredBy>,
}

/// One entry of the map in OpenCode's rule form. The launch bundle carries the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRule {
    pub permission: String,
    pub pattern: String,
    pub action: crate::tool_policy::ToolAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skills {
    pub loaded: Vec<LoadedSkill>,
    pub available: Vec<AvailableSkill>,
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedSkill {
    pub name: String,
    pub skill_type: String,
    pub source_path: PathBuf,
    /// Raw skill body without heading. Consumers render headings themselves.
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvailableSkill {
    pub name: String,
    pub skill_type: String,
    pub description: String,
    pub source_path: PathBuf,
}

pub const ROUTE_DECISION_REPORT_VERSION: u32 = 3;

/// Public serialization surface for routing decisions.
/// Consumers serialize this, never the internal trace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteDecisionReport {
    pub version: u32,
    pub scope: ScopeReport,
    pub model_attempts: Vec<ModelAttemptReport>,
    pub selected: Option<SelectedAssessment>,
    pub outcome: SelectionOutcome,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SelectionOutcome {
    Selected,
    Exhausted,
    ExplicitConstraintError,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectedAssessment {
    pub attempt_index: usize,
    pub assessment_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeReport {
    pub mode: ScopeMode,
    pub enabled_harnesses: Vec<String>,
    pub target_source: TargetSourceReport,
    pub excluded_harnesses: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScopeMode {
    Unrestricted,
    Only,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetSourceReport {
    pub field: TargetSourceField,
    pub origin: TargetSourceOrigin,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetSourceField {
    Targets,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetSourceOrigin {
    Project,
    Local,
    Unset,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelAttemptReport {
    pub model_token: String,
    pub canonical_model: String,
    pub model_source: String,
    pub source: String,
    pub selection_kind: String,
    pub selected_by_preference: bool,
    pub match_evidence: String,
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness_order_position: Option<usize>,
    pub candidates_tried: Vec<String>,
    pub assessments: Vec<AssessmentReport>,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssessmentReport {
    pub verdict: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub harness: String,
    pub installed: bool,
    pub candidate_slugs: Vec<String>,
    pub filtered_slugs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chosen_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chosen_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_evidence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
}

/// Compact route summary for CLI JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteSummaryReport {
    pub harness: String,
    pub source: String,
    pub selection_kind: String,
    pub selected_by_preference: bool,
    pub match_evidence: String,
}

impl ModelAttemptReport {
    pub fn unassessed(token: &str, model: &str, source: &str) -> Self {
        Self {
            model_token: token.into(),
            canonical_model: model.into(),
            model_source: source.into(),
            source: String::new(),
            selection_kind: String::new(),
            selected_by_preference: false,
            match_evidence: "none".into(),
            harness: String::new(),
            harness_order_position: None,
            candidates_tried: Vec::new(),
            assessments: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    pub fn compact_summary(&self) -> RouteSummaryReport {
        RouteSummaryReport {
            harness: self.harness.clone(),
            source: self.source.clone(),
            selection_kind: self.selection_kind.clone(),
            selected_by_preference: self.selected_by_preference,
            match_evidence: self.match_evidence.clone(),
        }
    }
}

impl RouteDecisionReport {
    pub fn select(&mut self, attempt_index: usize) {
        let attempt = &self.model_attempts[attempt_index];
        self.selected = attempt
            .assessments
            .iter()
            .position(|assessment| {
                assessment.harness == attempt.harness && assessment.verdict != "blocked"
            })
            .map(|assessment_index| SelectedAssessment {
                attempt_index,
                assessment_index,
            });
        self.outcome = if self.selected.is_some() {
            SelectionOutcome::Selected
        } else {
            SelectionOutcome::Exhausted
        };
    }

    pub fn selected_attempt(&self) -> Option<&ModelAttemptReport> {
        self.selected
            .as_ref()
            .and_then(|selection| self.model_attempts.get(selection.attempt_index))
    }
}

impl std::fmt::Display for RouteDecisionReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for attempt in &self.model_attempts {
            write!(
                f,
                "\nModel: {} ({})\nTried: {}",
                attempt.model_token,
                attempt.canonical_model,
                attempt.candidates_tried.join(", ")
            )?;
            for assessment in &attempt.assessments {
                if let Some(reason) = &assessment.reason {
                    let label = if assessment.verdict == "blocked" {
                        "Skip"
                    } else {
                        "Unverified"
                    };
                    write!(f, "\n{label}: {}", reason_text(reason, &assessment.harness))?;
                }
            }
            for diagnostic in &attempt.diagnostics {
                write!(f, "\n{diagnostic}")?;
            }
        }
        Ok(())
    }
}

/// What an eligibility code says about `harness`, in words for a person: the codes stay in JSON.
pub fn reason_text(code: &str, harness: &str) -> String {
    match code {
        "support_unknown" => format!("it is not known whether {harness} offers the model"),
        "auth_listing_failed" => format!("reading {harness}'s model listing failed"),
        "auth_unknown" => format!("could not tell whether {harness} is signed in"),
        "auth_unchecked" => format!("not checked whether {harness} is signed in"),
        "not_installed" => format!("{harness} isn't installed"),
        "native_auth_unavailable" => format!("{harness} is not signed in"),
        "no_model_match" => format!("{harness} doesn't offer the model"),
        "incompatible_harness" => format!("{harness} can't run this model"),
        "provider_constraint_unsatisfied" => {
            format!("{harness} can't serve the provider the model needs")
        }
        "model_disabled" => format!("disabled-models covers it on {harness}"),
        "disabled_target" => format!("`{harness}` is not a target of this project"),
        "excluded_by_caller" => format!("`{harness}` is excluded (--exclude-harness)"),
        other => other.replace('_', " "),
    }
}
