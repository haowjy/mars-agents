//! Conversions from the binary's routing trace and config scope to the launch bundle's wire
//! report, whose types live in `mars_schema::launch_bundle`.

use crate::config::targets::{HarnessScope, LinkSource, TargetOrigin, TargetSource};
use crate::routing::RoutingTrace;
use mars_schema::HarnessId;
use mars_schema::launch_bundle::{
    AssessmentReport, ModelAttemptReport, ROUTE_DECISION_REPORT_VERSION, RouteDecisionReport,
    ScopeMode, ScopeReport, SelectionOutcome, TargetSourceField, TargetSourceOrigin,
    TargetSourceReport,
};

pub(crate) fn new_report(
    scope: &HarnessScope,
    source: &TargetSource,
    excluded: &[HarnessId],
) -> RouteDecisionReport {
    RouteDecisionReport {
        version: ROUTE_DECISION_REPORT_VERSION,
        scope: ScopeReport {
            mode: if matches!(scope, HarnessScope::Unrestricted) {
                ScopeMode::Unrestricted
            } else {
                ScopeMode::Only
            },
            enabled_harnesses: mars_schema::harness::ALL
                .iter()
                .filter(|harness| scope.permits(harness.as_str()))
                .map(|harness| harness.to_string())
                .collect(),
            target_source: TargetSourceReport {
                field: match source.field {
                    LinkSource::Targets => TargetSourceField::Targets,
                    LinkSource::None => TargetSourceField::None,
                },
                origin: match source.origin {
                    TargetOrigin::Project => TargetSourceOrigin::Project,
                    TargetOrigin::Local => TargetSourceOrigin::Local,
                    TargetOrigin::Unset => TargetSourceOrigin::Unset,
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
    }
}

pub(crate) fn model_attempt_from_trace(
    model_token: &str,
    canonical_model: &str,
    model_source: &str,
    trace: &RoutingTrace,
) -> ModelAttemptReport {
    ModelAttemptReport {
        model_token: model_token.into(),
        canonical_model: canonical_model.into(),
        model_source: model_source.into(),
        source: trace.source.label().to_string(),
        selection_kind: trace.selected_selection_kind().label().to_string(),
        selected_by_preference: false,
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
    }
}
