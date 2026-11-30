use serde::Serialize;

use crate::config::targets::{HarnessScope, LinkSource, TargetOrigin, TargetSource};
use crate::routing::RoutingTrace;
use mars_schema::HarnessId;

pub const ROUTE_DECISION_REPORT_VERSION: u32 = 3;

/// Public serialization surface for routing decisions.
/// Consumers serialize this, never `RoutingTrace` directly.
#[derive(Debug, Clone, Serialize)]
pub struct RouteDecisionReport {
    pub version: u32,
    pub scope: ScopeReport,
    pub model_attempts: Vec<ModelAttemptReport>,
    pub selected: Option<SelectedAssessment>,
    pub outcome: SelectionOutcome,
    /// The lists that limited automatic choice, and the pass that chose. Present only when a
    /// list changed the launch: an entry was passed over, or pass 2 chose.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<LimitsReport>,
}

/// `harness_order` and `catalog_providers` as they limited this launch.
///
/// `pass` is 1 when an entry the lists leave in ran, and 2 when every entry the lists left in
/// failed and a passed-over entry (or a model the launch asked for) ran with no limit.
#[derive(Debug, Clone, Serialize)]
pub struct LimitsReport {
    pub pass: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness_order: Option<ListReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_providers: Option<ListReport>,
}

/// A list that limits choice. `file` is the file that supplied it; `replaces` is the user config
/// file whose list `file` replaced, when a project layer set the key as well.
#[derive(Debug, Clone, Serialize)]
pub struct ListReport {
    pub values: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

/// Why pass 1 skipped an entry: `outside` (a harness or a provider) is not in the list `setting`
/// names (`harness_order` or `catalog_providers`), which `file` supplied. `setting` is
/// `catalog` for a pattern alias that matched no row of the catalog the lists leave in: no list
/// excluded it, and `outside` is the alias's own `provider`, if it names one.
#[derive(Debug, Clone, Serialize)]
pub struct PassedOverReport {
    pub setting: &'static str,
    pub outside: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

impl std::fmt::Display for PassedOverReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let outside = self.outside.as_deref();
        if self.setting == "catalog" {
            return match outside {
                Some(provider) => write!(f, "no model of `{provider}` in the catalog set matches"),
                None => write!(f, "no provider in the catalog set has a match"),
            };
        }
        write!(f, "{} is outside {}", outside.unwrap_or("it"), self.setting)?;
        if let Some(file) = &self.file {
            write!(f, " ({file}")?;
            if let Some(replaces) = &self.replaces {
                write!(f, ", which replaces the list in {replaces}")?;
            }
            write!(f, ")")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SelectionOutcome {
    Selected,
    Exhausted,
    ExplicitConstraintError,
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectedAssessment {
    pub attempt_index: usize,
    pub assessment_index: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScopeReport {
    pub mode: &'static str,
    pub enabled_harnesses: Vec<String>,
    pub target_source: TargetSourceReport,
    pub excluded_harnesses: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TargetSourceReport {
    pub field: &'static str,
    pub origin: &'static str,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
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
    /// Why pass 1 skipped the entry, kept when pass 2 then ran it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passed_over: Option<PassedOverReport>,
}

#[derive(Debug, Clone, Serialize)]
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
#[derive(Debug, Clone, Serialize)]
pub struct RouteSummaryReport {
    pub harness: String,
    pub source: String,
    pub selection_kind: String,
    pub selected_by_preference: bool,
    pub match_evidence: String,
}

impl ModelAttemptReport {
    pub fn from_trace(
        model_token: &str,
        canonical_model: &str,
        model_source: &str,
        trace: &RoutingTrace,
    ) -> Self {
        Self {
            model_token: model_token.into(),
            canonical_model: canonical_model.into(),
            model_source: model_source.into(),
            source: trace.source.label().to_string(),
            selection_kind: trace.selected_selection_kind().label().to_string(),
            selected_by_preference: trace.selected_by_preference,
            match_evidence: trace.selected_match_evidence().label().to_string(),
            harness: trace.selected_harness().to_string(),
            harness_order_position: trace.selected_harness_order_position(),
            candidates_tried: trace.candidates_tried.clone(),
            assessments: trace
                .assessments
                .iter()
                .map(|assessment| AssessmentReport {
                    verdict: assessment.eligibility().label().to_string(),
                    reason: assessment.eligibility_reason().map(str::to_string),
                    harness: assessment.harness.clone(),
                    installed: assessment.installed,
                    candidate_slugs: assessment.candidate_slugs.clone(),
                    filtered_slugs: assessment.filtered_slugs.clone(),
                    chosen_slug: assessment.chosen_slug.clone(),
                    chosen_model: assessment.chosen_model.clone(),
                    match_evidence: assessment
                        .match_evidence
                        .map(|evidence| evidence.label().to_string()),
                    skip_reason: assessment.skip_reason.map(str::to_string),
                })
                .collect(),
            diagnostics: trace.selected_diagnostics().to_vec(),
            passed_over: None,
        }
    }

    fn unassessed(token: &str, model: &str, source: &str) -> Self {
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
            passed_over: None,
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
    pub fn new(scope: &HarnessScope, source: &TargetSource, excluded: &[HarnessId]) -> Self {
        Self {
            version: ROUTE_DECISION_REPORT_VERSION,
            scope: ScopeReport {
                mode: if matches!(scope, HarnessScope::Unrestricted) {
                    "unrestricted"
                } else {
                    "only"
                },
                enabled_harnesses: mars_schema::harness::ALL
                    .iter()
                    .filter(|harness| scope.permits(harness.as_str()))
                    .map(|harness| harness.to_string())
                    .collect(),
                target_source: TargetSourceReport {
                    field: match source.field {
                        LinkSource::Targets => "targets",
                        LinkSource::None => "none",
                    },
                    origin: match source.origin {
                        TargetOrigin::Project => "project",
                        TargetOrigin::Local => "local",
                        TargetOrigin::Unset => "unset",
                    },
                    path: source
                        .path
                        .as_ref()
                        .map(|path| path.to_string_lossy().into_owned()),
                },
                excluded_harnesses: mars_schema::harness::ALL
                    .iter()
                    .filter(|harness| excluded.contains(harness))
                    .map(|harness| harness.to_string())
                    .collect(),
            },
            model_attempts: Vec::new(),
            selected: None,
            outcome: SelectionOutcome::Exhausted,
            limits: None,
        }
    }

    /// Records the attempt for the entry at `position`, replacing what pass 1 recorded for it
    /// and keeping why pass 1 passed it over.
    pub fn push(&mut self, position: usize, mut attempt: ModelAttemptReport) {
        if let Some(earlier) = self.model_attempts.get_mut(position) {
            attempt.passed_over = earlier.passed_over.take();
            *earlier = attempt;
        } else {
            self.model_attempts.push(attempt);
        }
    }

    pub fn push_trace(
        &mut self,
        position: usize,
        token: &str,
        model: &str,
        source: &str,
        trace: &RoutingTrace,
    ) {
        self.push(
            position,
            ModelAttemptReport::from_trace(token, model, source, trace),
        );
    }

    pub fn push_unassessed(&mut self, position: usize, token: &str, model: &str, source: &str) {
        self.push(
            position,
            ModelAttemptReport::unassessed(token, model, source),
        );
    }

    /// Pass 1 skipped the entry at `position`.
    pub fn push_passed_over(
        &mut self,
        position: usize,
        token: &str,
        model: &str,
        source: &str,
        passed_over: PassedOverReport,
    ) {
        let mut attempt = ModelAttemptReport::unassessed(token, model, source);
        attempt.passed_over = Some(passed_over);
        self.push(position, attempt);
    }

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
            .map(|selection| &self.model_attempts[selection.attempt_index])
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
                    write!(
                        f,
                        "\n{label}: {}",
                        super::reason_text(reason, &assessment.harness)
                    )?;
                }
            }
            for diagnostic in &attempt.diagnostics {
                write!(f, "\n{diagnostic}")?;
            }
        }
        Ok(())
    }
}
