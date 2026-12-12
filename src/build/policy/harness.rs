use crate::build::policy::{InheritedRank, PolicyInput, PolicySource, ResolvedField};
use crate::config::ComposedOverlay;
use crate::error::{ConfigError, MarsError};
use crate::models::ModelAlias;
use crate::routing;

#[derive(Debug)]
pub(super) struct HarnessResolution {
    pub(super) harness: ResolvedField<String>,
    pub(super) harness_order_position: Option<usize>,
    pub(super) candidates_tried: Vec<String>,
    pub(super) route_trace: routing::RoutingTrace,
    pub(super) warnings: Vec<String>,
}

pub(super) enum HarnessAttempt {
    Selected(HarnessResolution),
    Exhausted(routing::RoutingTrace),
}

/// The harness the command line, the inherited layer (above or below overlay/profile according to
/// `input.inherited.rank`, and only when the chosen model did not come from a higher layer), the
/// overlay, the profile, or the model's alias asks for, in that order, and who asked.
pub(super) fn harness_preference<'a>(
    input: &'a PolicyInput<'a>,
    alias: Option<&'a ModelAlias>,
    overlay: Option<&'a ComposedOverlay>,
    model_source: PolicySource,
) -> Option<(&'a str, routing::RouteSource)> {
    input
        .harness_override
        .map(|harness| (harness, routing::RouteSource::Cli))
        .or_else(|| {
            let overlay = overlay
                .and_then(|entry| entry.harness.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let profile = input
                .profile
                .harness
                .as_ref()
                .map(|harness| harness.as_str());
            let rank = input.inherited.rank;
            let inherited = (model_source.precedence(rank)
                >= PolicySource::Inherited.precedence(rank))
            .then_some(input.inherited.harness.as_ref())
            .flatten()
            .map(|harness| harness.as_str());
            let above = (rank == InheritedRank::AboveProfile)
                .then_some(inherited)
                .flatten()
                .map(|harness| (harness, routing::RouteSource::Inherited));
            let below = (rank == InheritedRank::BelowProfile)
                .then_some(inherited)
                .flatten()
                .map(|harness| (harness, routing::RouteSource::Inherited));
            above
                .or(overlay.map(|harness| (harness, routing::RouteSource::Overlay)))
                .or(profile.map(|harness| (harness, routing::RouteSource::Profile)))
                .or(below)
                .or(alias
                    .and_then(|entry| entry.harness.as_deref())
                    .map(|harness| (harness, routing::RouteSource::Alias)))
        })
}

pub(super) fn resolve_harness<F>(
    preference: Option<(&str, routing::RouteSource)>,
    evidence: routing::RoutingEvidence<'_>,
    probe_resolver: &mut dyn routing::ProbeResolver,
    auth_check: F,
) -> Result<HarnessAttempt, MarsError>
where
    F: Fn(&str) -> crate::harness::host::AuthState,
{
    let mut warnings = Vec::new();
    let preference = preference
        .map(|(harness, source)| {
            mars_schema::harness::normalize_name(harness)
                .map(|harness| (harness, source))
                .ok_or_else(|| {
                    MarsError::Config(ConfigError::Invalid {
                        message: format!(
                            "invalid {} harness `{harness}`",
                            PolicySource::from(source).label()
                        ),
                    })
                })
        })
        .transpose()?;
    let normalized_default =
        routing::normalize_config_default_harness(evidence.config_default_harness, &mut warnings);
    let mut routing_input =
        evidence.routing_input_with_config_default_harness(normalized_default.as_deref());
    let trace = if let Some((pin, _)) = preference
        .as_ref()
        .filter(|(_, source)| *source == routing::RouteSource::Cli)
    {
        routing_input.provider_for_order =
            routing::provider_for_order_for_fixed_harness(evidence.provider_for_order, pin);
        let assessment = routing::evaluate_fixed_harness_with_auth_and_probes(
            &routing_input,
            pin,
            probe_resolver,
            &auth_check,
        );
        let rejection = routing::acceptance::accept_assessment(&assessment).err();
        let mut trace = routing::trace_for_fixed_harness(
            routing::RouteSource::Cli,
            pin,
            assessment,
            Vec::new(),
        );
        if let Some(rejection) = rejection {
            trace.diagnostics.push(if rejection.is_not_installed() {
                format!("cli harness `{pin}` is not on PATH")
            } else {
                format!(
                    "cli harness `{pin}` cannot run the requested model ({})",
                    rejection.skip_reason().unwrap_or("unavailable")
                )
            });
            return Ok(HarnessAttempt::Exhausted(trace));
        }
        trace
    } else {
        routing_input.preferred_harness = preference
            .as_ref()
            .map(|(harness, source)| (harness.as_str(), *source));
        routing::evaluate_candidates(&routing_input, probe_resolver, &auth_check)
    };
    if trace.harness.is_empty() {
        return Ok(HarnessAttempt::Exhausted(trace));
    }
    warnings.extend(trace.selected_diagnostics().iter().cloned());
    let harness = preference
        .filter(|(harness, _)| *harness == trace.harness)
        .map_or_else(
            || ResolvedField {
                value: trace.harness.clone(),
                source: trace.source.into(),
                matched_rule: None,
            },
            |(harness, source)| ResolvedField {
                value: harness,
                source: source.into(),
                matched_rule: None,
            },
        );
    Ok(HarnessAttempt::Selected(HarnessResolution {
        harness,
        harness_order_position: trace.harness_order_position,
        candidates_tried: trace.candidates_tried.clone(),
        route_trace: trace,
        warnings,
    }))
}
