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

/// The harness a layer asks for, and which layer.
pub(super) type Asked<'a> = Option<(&'a str, routing::RouteSource)>;

pub(super) enum HarnessAttempt {
    Selected(HarnessResolution),
    Exhausted(routing::RoutingTrace),
}

/// The harness the command line, the inherited layer (above or below overlay/profile according to
/// `input.inherited.rank`, and only when the chosen model did not come from a higher layer), the
/// overlay, the profile, or the model's alias asks for, in that order, and who asked.
/// `with_inherited` false leaves the inherited layer out: the preference after it.
fn harness_preference<'a>(
    input: &'a PolicyInput<'a>,
    alias: Option<&'a ModelAlias>,
    overlay: Option<&'a ComposedOverlay>,
    model_source: PolicySource,
    with_inherited: bool,
) -> Asked<'a> {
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
            let inherited = (with_inherited
                && model_source.precedence(rank) >= PolicySource::Inherited.precedence(rank))
            .then_some(input.inherited.harness.as_ref())
            .flatten()
            .map(|harness| (harness.as_str(), routing::RouteSource::Inherited));
            let (above, below) = match rank {
                InheritedRank::AboveProfile => (inherited, None),
                InheritedRank::BelowProfile => (None, inherited),
            };
            above
                .or(overlay.map(|harness| (harness, routing::RouteSource::Overlay)))
                .or(profile.map(|harness| (harness, routing::RouteSource::Profile)))
                .or(below)
                .or(alias
                    .and_then(|entry| entry.harness.as_deref())
                    .map(|harness| (harness, routing::RouteSource::Alias)))
        })
}

/// Routes the candidate on the harness its layers prefer. An inherited harness is a default, not
/// a pin: when routing does not choose it, the candidate routes again on the preference below it,
/// with a warning naming the skipped harness and why. Returns the preference the route used.
pub(super) fn route_preferred<'a, F>(
    input: &'a PolicyInput<'a>,
    alias: Option<&'a ModelAlias>,
    overlay: Option<&'a ComposedOverlay>,
    model_source: PolicySource,
    evidence: routing::RoutingEvidence<'_>,
    probe_resolver: &mut dyn routing::ProbeResolver,
    auth_check: F,
) -> Result<(Asked<'a>, HarnessAttempt), MarsError>
where
    F: Fn(&str) -> crate::harness::host::AuthState,
{
    if let Some(target) = input.target_harness {
        let mut evidence = evidence;
        evidence.harness_scope =
            crate::config::targets::HarnessScope::Only([target].into_iter().collect());
        let attempt = resolve_harness(None, evidence, probe_resolver, &auth_check)?;
        return Ok((None, attempt));
    }
    let asked = harness_preference(input, alias, overlay, model_source, true);
    let attempt = resolve_harness(asked, evidence.clone(), probe_resolver, &auth_check)?;
    let Some((inherited, routing::RouteSource::Inherited)) = asked else {
        return Ok((asked, attempt));
    };
    let HarnessAttempt::Selected(selected) = &attempt else {
        return Ok((asked, attempt));
    };
    if selected.harness.value == inherited {
        return Ok((asked, attempt));
    }
    let code = routing::permission_denial(
        &evidence.harness_scope,
        evidence.excluded_harnesses,
        inherited,
    )
    .or_else(|| {
        selected
            .route_trace
            .assessments
            .iter()
            .find(|assessment| assessment.harness == inherited)
            .and_then(|assessment| assessment.eligibility_reason())
    })
    .unwrap_or("no_model_match");
    let why = mars_schema::launch_bundle::reason_text(code, inherited);
    let next = harness_preference(input, alias, overlay, model_source, false);
    let mut attempt = match next {
        Some(_) => resolve_harness(next, evidence, probe_resolver, &auth_check)?,
        None => attempt,
    };
    if let HarnessAttempt::Selected(resolution) = &mut attempt {
        resolution.warnings.push(format!(
            "skipped inherited harness `{inherited}`: {why}; fell back to `{}`",
            resolution.harness.value
        ));
    }
    Ok((next, attempt))
}

fn resolve_harness<F>(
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
