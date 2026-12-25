use crate::config::targets::HarnessScope;
use crate::harness::host::{AuthState, CapabilitySession, ListingEvidence};
use crate::harness::registry;
use crate::harness::registry::{HarnessClass, SlugShape};
use crate::models::slug_tiers;
use mars_schema::HarnessId;
use std::collections::HashSet;

pub mod acceptance;
pub mod evidence;
pub mod probe_match;
pub mod report;
pub mod slug;

pub(crate) use probe_match::{SlugSelection, select_probe_slug};

use crate::models;
use crate::models::disabled::DisabledModels;
use crate::models::probes::{Listing, UsableListing};

pub use evidence::{RoutingEvidence, RoutingSettingsEvidence};

/// How the harness was selected — orthogonal to slug evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Auto,
    Fixed,
}

impl SelectionKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Fixed => "fixed",
        }
    }
}

/// Slug evidence the evaluator found for this harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchEvidence {
    Confirmed,
    Constrained,
    Passthrough,
    None,
}

impl MatchEvidence {
    pub fn label(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Constrained => "constrained",
            Self::Passthrough => "passthrough",
            Self::None => "none",
        }
    }
}

/// How the harness was selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteSource {
    Cli,
    Overlay,
    OverlayModelPolicy,
    ProfileModelPolicy,
    Profile,
    Inherited,
    SettingsModelPolicy,
    Alias,
    ConfigOrder,
    ConfigDefault,
    Provider,
}

impl RouteSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Overlay => "overlay",
            Self::OverlayModelPolicy => "overlay-model-policy",
            Self::ProfileModelPolicy => "profile-model-policy",
            Self::Profile => "profile",
            Self::Inherited => "inherited",
            Self::SettingsModelPolicy => "settings-model-policy",
            Self::Alias => "alias",
            Self::ConfigOrder => "config-order",
            Self::ConfigDefault => "config",
            Self::Provider => "provider",
        }
    }
}

/// Assessment of one candidate harness.
#[derive(Debug, Clone)]
pub struct CandidateAssessment {
    /// None when permission, installation, or support prevented an auth check.
    pub auth: Option<crate::harness::host::AuthState>,
    pub harness: String,
    pub installed: bool,
    pub candidate_slugs: Vec<String>,
    pub filtered_slugs: Vec<String>,
    pub chosen_slug: Option<String>,
    pub chosen_model: Option<String>,
    pub match_evidence: Option<MatchEvidence>,
    pub skip_reason: Option<&'static str>,
    /// The `disabled-models` entries behind a `model_disabled` skip, each with its file.
    pub disabled_by: Vec<String>,
}

/// Runtime eligibility is separate from model support evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eligibility {
    Eligible,
    Unverified,
    Blocked,
}

impl Eligibility {
    pub fn label(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::Unverified => "unverified",
            Self::Blocked => "blocked",
        }
    }
}

impl CandidateAssessment {
    fn blocked(harness: &str, installed: bool, reason: &'static str) -> Self {
        Self {
            auth: None,
            harness: harness.to_string(),
            installed,
            candidate_slugs: Vec::new(),
            filtered_slugs: Vec::new(),
            chosen_slug: None,
            chosen_model: None,
            match_evidence: None,
            skip_reason: Some(reason),
            disabled_by: Vec::new(),
        }
    }

    pub fn eligibility(&self) -> Eligibility {
        if !self.installed
            || self.skip_reason.is_some()
            || self.auth == Some(crate::harness::host::AuthState::Unauthenticated)
            || matches!(self.match_evidence, None | Some(MatchEvidence::None))
        {
            Eligibility::Blocked
        } else if self.match_evidence == Some(MatchEvidence::Passthrough)
            || !self
                .auth
                .as_ref()
                .is_some_and(AuthState::is_runtime_evidence)
        {
            Eligibility::Unverified
        } else {
            Eligibility::Eligible
        }
    }

    pub fn eligibility_reason(&self) -> Option<&'static str> {
        match self.eligibility() {
            Eligibility::Eligible => None,
            Eligibility::Unverified if self.match_evidence == Some(MatchEvidence::Passthrough) => {
                Some("support_unknown")
            }
            Eligibility::Unverified => Some(match self.auth {
                Some(AuthState::ListingFailed) => "auth_listing_failed",
                Some(AuthState::Unknown { .. }) => "auth_unknown",
                _ => "auth_unchecked",
            }),
            Eligibility::Blocked => Some(match self.skip_reason {
                Some("unsupported_candidate") => "incompatible_harness",
                Some(reason) => reason,
                None if !self.installed => "not_installed",
                None if self.auth == Some(crate::harness::host::AuthState::Unauthenticated) => {
                    "native_auth_unavailable"
                }
                None => "no_model_match",
            }),
        }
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

/// Full routing trace for diagnostics/provenance.
#[derive(Debug, Clone)]
pub struct RoutingTrace {
    pub source: RouteSource,
    pub selection_kind: SelectionKind,
    pub match_evidence: MatchEvidence,
    pub harness: String,
    pub harness_order_position: Option<usize>,
    pub candidates_tried: Vec<String>,
    pub assessments: Vec<CandidateAssessment>,
    /// Warnings a launch shows its user.
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedChosenSlugEvidence {
    pub slug: String,
    pub match_evidence: Option<MatchEvidence>,
}

impl RoutingTrace {
    pub fn selected_harness(&self) -> &str {
        &self.harness
    }

    pub fn selected_selection_kind(&self) -> SelectionKind {
        self.selection_kind
    }

    pub fn selected_match_evidence(&self) -> MatchEvidence {
        self.match_evidence
    }

    pub fn selected_diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    pub fn selected_harness_order_position(&self) -> Option<usize> {
        self.harness_order_position
    }

    /// The assessment of `harness`, whatever its eligibility: a rejected CLI pin leaves `harness`
    /// set on an exhausted trace, so `Some` does not mean runnable.
    pub fn selected_assessment(&self) -> Option<&CandidateAssessment> {
        self.assessments
            .iter()
            .find(|assessment| assessment.harness == self.harness)
    }

    /// Why `disabled-models` left `model` no route: every entry that took one away. `None` when
    /// a route was found or none was lost to an entry.
    pub(crate) fn disabled_message(&self, model: &str) -> Option<String> {
        let runs = self
            .selected_assessment()
            .is_some_and(|assessment| assessment.eligibility() != Eligibility::Blocked);
        let mut by: Vec<&str> = Vec::new();
        let mut harnesses: Vec<&str> = Vec::new();
        for assessment in &self.assessments {
            if assessment.disabled_by.is_empty() {
                continue;
            }
            harnesses.push(&assessment.harness);
            for entry in &assessment.disabled_by {
                if !by.contains(&entry.as_str()) {
                    by.push(entry);
                }
            }
        }
        if runs || by.is_empty() {
            return None;
        }
        let subject = if model.is_empty() {
            format!("the default model of {}", harnesses.join(", "))
        } else {
            format!("model `{model}`")
        };
        Some(models::disabled::message(&subject, &by))
    }
}

/// Input to the routing engine.
pub struct RoutingInput<'a> {
    pub preferred_harness: Option<(&'a str, RouteSource)>,
    pub model_id: &'a str,
    pub provider_for_order: Option<&'a str>,
    pub provider_constraint: Option<&'a str>,
    pub settings_provider_order: Option<&'a [String]>,
    pub settings_harness_order: Option<&'a [String]>,
    pub config_default_harness: Option<&'a str>,
    pub installed_harnesses: &'a HashSet<String>,
    pub harness_scope: HarnessScope,
    pub excluded_harnesses: &'a [HarnessId],
    /// Cached catalog slugs (`provider/model`) for full model-id matching on native harnesses.
    pub catalog_model_slugs: Option<&'a [String]>,
    pub disabled: Option<DisabledModels<'a>>,
}

/// Why a harness cannot be routed to, whoever named it: configured scope or caller exclusion.
/// Checked before installation, authentication, or support evidence. A CLI pin is held to
/// this and nothing else.
pub fn permission_denial(
    scope: &HarnessScope,
    excluded: &[HarnessId],
    harness: &str,
) -> Option<&'static str> {
    if !scope.permits(harness) {
        Some("disabled_target")
    } else if mars_schema::harness::parse(harness).is_some_and(|id| excluded.contains(&id)) {
        Some("excluded_by_caller")
    } else {
        None
    }
}

/// The probe-backed harnesses' listings, read lazily.
pub trait ProbeResolver {
    /// Re-reads those of `harnesses` whose listing was served past its freshness; whether any was.
    fn refresh_stale(&mut self, harnesses: &[HarnessId]) -> bool;
    fn listing(&mut self, harness: HarnessId) -> Option<Listing>;
    fn listing_evidence(&mut self, harness: HarnessId) -> ListingEvidence;
}

impl ProbeResolver for CapabilitySession {
    fn refresh_stale(&mut self, harnesses: &[HarnessId]) -> bool {
        CapabilitySession::refresh_stale(self, harnesses)
    }

    fn listing(&mut self, harness: HarnessId) -> Option<Listing> {
        CapabilitySession::listing(self, harness)
    }

    fn listing_evidence(&mut self, harness: HarnessId) -> ListingEvidence {
        CapabilitySession::listing_evidence(self, harness)
    }
}

pub fn evaluate_fixed_harness_with_auth_and_probes<F, P>(
    input: &RoutingInput<'_>,
    harness: &str,
    probe_resolver: &mut P,
    auth_check: F,
) -> CandidateAssessment
where
    F: Fn(&str) -> crate::harness::host::AuthState,
    P: ProbeResolver + ?Sized,
{
    candidate_match_evidence_with_auth(
        input,
        harness,
        input.settings_provider_order,
        probe_resolver,
        &auth_check,
    )
}

/// Build a fixed-selection routing trace from one fixed harness assessment.
pub fn trace_for_fixed_harness(
    source: RouteSource,
    harness: &str,
    assessment: CandidateAssessment,
    diagnostics: Vec<String>,
) -> RoutingTrace {
    let match_evidence = assessment.match_evidence.unwrap_or(MatchEvidence::None);

    RoutingTrace {
        source,
        selection_kind: SelectionKind::Fixed,
        match_evidence,
        harness: harness.to_string(),
        harness_order_position: None,
        candidates_tried: vec![harness.to_string()],
        assessments: vec![assessment],
        diagnostics,
    }
}

pub fn provider_for_order_for_fixed_harness<'a>(
    provider_for_order: Option<&'a str>,
    harness: &str,
) -> Option<&'a str> {
    let has_explicit_provider = provider_for_order.is_some_and(|provider| {
        let normalized = provider.trim();
        !normalized.is_empty() && !normalized.eq_ignore_ascii_case("unknown")
    });
    if has_explicit_provider {
        return provider_for_order;
    }

    native_provider_for_harness(harness).or(provider_for_order)
}

/// The route for a model. A model added to a harness a moment ago is missing from a listing
/// that is past its freshness, so a route that finds no listing confirming the model is decided
/// again on freshly read listings, once.
pub fn evaluate_candidates<F, P>(
    input: &RoutingInput<'_>,
    probe_resolver: &mut P,
    auth_check: F,
) -> RoutingTrace
where
    F: Fn(&str) -> crate::harness::host::AuthState,
    P: ProbeResolver + ?Sized,
{
    let trace = evaluate_once(input, probe_resolver, &auth_check);
    let confirmed = !trace.harness.is_empty()
        && matches!(
            trace.match_evidence,
            MatchEvidence::Confirmed | MatchEvidence::Constrained
        );
    if confirmed {
        return trace;
    }
    let considered: Vec<HarnessId> = trace
        .assessments
        .iter()
        .filter_map(|assessment| mars_schema::harness::parse(&assessment.harness))
        .collect();
    if !probe_resolver.refresh_stale(&considered) {
        return trace;
    }
    evaluate_once(input, probe_resolver, &auth_check)
}

fn evaluate_once<F, P>(
    input: &RoutingInput<'_>,
    probe_resolver: &mut P,
    auth_check: &F,
) -> RoutingTrace
where
    F: Fn(&str) -> crate::harness::host::AuthState,
    P: ProbeResolver + ?Sized,
{
    let mut diagnostics = Vec::new();
    let provider_order = parse_settings_provider_order(input.settings_provider_order);
    let default_harness =
        normalize_config_default_harness(input.config_default_harness, &mut diagnostics);
    if default_harness.as_ref().is_some_and(|harness| {
        matches!(
            permission_denial(&input.harness_scope, input.excluded_harnesses, harness),
            Some("disabled_target" | "excluded_by_caller")
        )
    }) {
        diagnostics.push("settings.default_harness is excluded; ignoring fallback".to_string());
    }

    let candidates = candidate_order(input, default_harness, &mut diagnostics);

    let mut trace = RoutingTrace {
        source: if input.settings_harness_order.is_some() {
            RouteSource::ConfigOrder
        } else {
            RouteSource::Provider
        },
        selection_kind: SelectionKind::Auto,
        match_evidence: MatchEvidence::None,
        harness: String::new(),
        harness_order_position: None,
        candidates_tried: Vec::new(),
        assessments: Vec::new(),
        diagnostics,
    };
    let mut unverified = None;
    for (harness, position, source) in candidates {
        let assessment = candidate_match_evidence_with_auth(
            input,
            &harness,
            Some(&provider_order),
            probe_resolver,
            auth_check,
        );
        let evidence = assessment.match_evidence.unwrap_or(MatchEvidence::None);
        let eligibility = assessment.eligibility();
        trace.candidates_tried.push(harness.clone());
        trace.assessments.push(assessment);
        match eligibility {
            Eligibility::Eligible => {
                trace.harness = harness;
                trace.harness_order_position = position;
                trace.source = source;
                trace.match_evidence = evidence;
                return trace;
            }
            Eligibility::Unverified if unverified.is_none() => {
                unverified = Some((harness, position, source, evidence));
            }
            _ => {}
        }
    }
    if let Some((harness, position, source, evidence)) = unverified {
        trace.harness = harness;
        trace.harness_order_position = position;
        trace.source = source;
        trace.match_evidence = evidence;
    } else {
        trace
            .diagnostics
            .push("no fallback harness is available after routing assessments".to_string());
    }
    trace
}

/// The harnesses a route tries, in order, each with its place in `harness_order` and what put it
/// there; denied ones are left out. The order is a preference, never permission.
fn candidate_order(
    input: &RoutingInput<'_>,
    default_harness: Option<String>,
    diagnostics: &mut Vec<String>,
) -> Vec<(String, Option<usize>, RouteSource)> {
    let mut candidates = Vec::new();
    if let Some((harness, source)) = input.preferred_harness {
        candidates.push((harness.to_string(), None, source));
    }
    if let Some(order) = input.settings_harness_order {
        let parsed = models::harness::parse_settings_harness_order(order);
        diagnostics.extend(parsed.warnings);
        if parsed.valid_candidates.is_empty() {
            diagnostics.push("settings.harness_order has no candidates; trying default and remaining permitted harnesses".to_string());
        }
        candidates.extend(
            parsed
                .valid_candidates
                .into_iter()
                .enumerate()
                .map(|(position, harness)| (harness, Some(position), RouteSource::ConfigOrder)),
        );
    } else {
        candidates.extend(
            crate::harness::registry::default_harness_order_names()
                .into_iter()
                .map(|harness| (harness, None, RouteSource::Provider)),
        );
    }
    if let Some(harness) = default_harness {
        candidates.push((harness, None, RouteSource::ConfigDefault));
    }
    candidates.extend(
        mars_schema::harness::ALL
            .iter()
            .map(|id| (id.as_str().to_string(), None, RouteSource::Provider)),
    );
    let mut seen = HashSet::new();
    candidates.retain(|(harness, _, _)| {
        let denial = permission_denial(&input.harness_scope, input.excluded_harnesses, harness);
        denial.is_none() && seen.insert(harness.clone())
    });
    candidates
}

/// Normalize and validate config default_harness. Returns normalized name or None with warning.
pub fn normalize_config_default_harness(
    config_default_harness: Option<&str>,
    warnings: &mut Vec<String>,
) -> Option<String> {
    match config_default_harness {
        Some(value) => match models::harness::normalize_harness_name(value) {
            Some(valid) => Some(valid),
            None => {
                warnings.push(format!(
                    "settings.default_harness `{value}` is invalid; expected one of: {}",
                    mars_schema::harness::names()
                ));
                None
            }
        },
        None => None,
    }
}

fn candidate_match_evidence_with_auth<F, P>(
    input: &RoutingInput<'_>,
    harness: &str,
    provider_order: Option<&[String]>,
    probe_resolver: &mut P,
    auth_check: &F,
) -> CandidateAssessment
where
    F: Fn(&str) -> crate::harness::host::AuthState,
    P: ProbeResolver + ?Sized,
{
    let harness_id = mars_schema::harness::parse(harness);
    let mut assessment =
        candidate_support_evidence(input, harness, harness_id, provider_order, probe_resolver);
    if assessment.skip_reason.is_none()
        && let Some(id) = harness_id
    {
        let slug = assessment.chosen_slug.as_deref().and_then(slug::parse);
        let provider = slug
            .as_ref()
            .map(|slug| slug.provider)
            .or(input.provider_constraint)
            .or(input.provider_for_order);
        let model = slug.as_ref().map_or(input.model_id, |slug| slug.model_id);
        assessment.disabled_by = disabled_by(input, id, provider, model);
        if !assessment.disabled_by.is_empty() {
            assessment.skip_reason = Some("model_disabled");
        }
    }
    if assessment.match_evidence.is_some() && assessment.skip_reason.is_none() {
        let auth = match harness_id.map(|id| registry::descriptor(id).class) {
            Some(HarnessClass::Native { .. }) => auth_check(harness),
            Some(HarnessClass::ProbeBacked(_)) => {
                let listing =
                    probe_resolver.listing_evidence(harness_id.expect("registry harness"));
                if listing.succeeded && !listing.latest_attempt_ok {
                    AuthState::ListingFailed
                } else if listing.succeeded {
                    AuthState::ImpliedByListing
                } else {
                    AuthState::Unchecked
                }
            }
            None => AuthState::Unchecked,
        };
        if auth == crate::harness::host::AuthState::Unauthenticated {
            assessment.skip_reason = Some("native_auth_unavailable");
        }
        assessment.auth = Some(auth);
    }
    assessment
}

/// The entries that disable this route, each with its file.
fn disabled_by(
    input: &RoutingInput<'_>,
    harness: HarnessId,
    provider: Option<&str>,
    model: &str,
) -> Vec<String> {
    input.disabled.map_or_else(Vec::new, |disabled| {
        disabled
            .of_route(harness, provider, model.trim())
            .iter()
            .map(ToString::to_string)
            .collect()
    })
}

/// `find` over the slugs `disabled-models` leaves, else over all of them, so that a model whose
/// every slug is disabled is told apart from one the harness does not list.
fn find_enabled<'a, T>(
    input: &RoutingInput<'_>,
    harness: &str,
    slugs: &'a [String],
    find: impl Fn(Vec<&'a str>) -> Option<T>,
) -> Option<T> {
    let all = || slugs.iter().map(String::as_str);
    if let Some(id) = mars_schema::harness::parse(harness)
        && input.disabled.is_some()
        && let Some(found) = find(
            all()
                .filter(|slug| {
                    let (provider, model) = match slug::parse(slug) {
                        Some(parts) if registry::qualifies_slugs(id) => {
                            (Some(parts.provider), parts.model_id)
                        }
                        _ => (None, *slug),
                    };
                    disabled_by(input, id, provider, model).is_empty()
                })
                .collect(),
        )
    {
        return Some(found);
    }
    find(all().collect())
}

fn candidate_support_evidence<P>(
    input: &RoutingInput<'_>,
    harness: &str,
    harness_id: Option<HarnessId>,
    provider_order: Option<&[String]>,
    probe_resolver: &mut P,
) -> CandidateAssessment
where
    P: ProbeResolver + ?Sized,
{
    if let Some(reason) = permission_denial(&input.harness_scope, input.excluded_harnesses, harness)
    {
        return CandidateAssessment::blocked(
            harness,
            input.installed_harnesses.contains(harness),
            reason,
        );
    }

    if !input.installed_harnesses.contains(harness) {
        return CandidateAssessment::blocked(harness, false, "not_installed");
    }

    if harness_id.is_some_and(|id| registry::native_provider(id).is_some())
        && provider_constraint_excludes_native_harness(input.provider_constraint, harness)
    {
        return CandidateAssessment::blocked(harness, true, "provider_constraint_unsatisfied");
    }

    if input.model_id.trim().is_empty() {
        return CandidateAssessment {
            auth: None,
            harness: harness.to_string(),
            installed: true,
            candidate_slugs: Vec::new(),
            filtered_slugs: Vec::new(),
            chosen_slug: None,
            chosen_model: None,
            match_evidence: Some(
                if harness_id.is_some_and(|id| registry::native_provider(id).is_some()) {
                    MatchEvidence::Confirmed
                } else {
                    MatchEvidence::Passthrough
                },
            ),
            skip_reason: None,
            disabled_by: Vec::new(),
        };
    }

    if harness_id.is_some_and(|id| registry::native_provider(id).is_some()) {
        let native_slugs = catalog_slugs_for_native_harness(harness, input.catalog_model_slugs);
        if !native_slugs.is_empty() {
            let selection = select_probe_slug(
                input.model_id,
                input.provider_constraint,
                effective_provider_for_order(input).as_deref(),
                provider_order,
                native_slugs,
            );
            return assessment_from_slug_selection(harness, selection, input.provider_constraint);
        }

        if is_native_match(effective_provider_for_order(input).as_deref(), harness) {
            return CandidateAssessment {
                auth: None,
                harness: harness.to_string(),
                installed: true,
                candidate_slugs: Vec::new(),
                filtered_slugs: Vec::new(),
                chosen_slug: None,
                chosen_model: Some(input.model_id.to_string()),
                match_evidence: Some(match_evidence_for_match(input.provider_constraint)),
                skip_reason: None,
                disabled_by: Vec::new(),
            };
        }

        return CandidateAssessment::blocked(harness, true, "no_model_match");
    }

    if let Some(spec) = harness_id.and_then(registry::probe_spec) {
        let listing =
            probe_resolver.listing(harness_id.expect("probe-backed harness is registered"));
        return match spec.slugs {
            SlugShape::Qualified => {
                qualified_listing_assessment(input, harness, provider_order, listing.as_ref())
            }
            SlugShape::Bare => bare_listing_assessment(input, harness, listing.as_ref()),
        };
    }

    CandidateAssessment::blocked(harness, true, "unsupported_candidate")
}

/// A harness with bare slugs lists no provider, so a model matches by `slug_tiers::find`: a
/// listed slug, or a family whose effort tiers are listed. The slugs it found are the candidates.
fn bare_listing_assessment(
    input: &RoutingInput<'_>,
    harness: &str,
    listing: Option<&Listing>,
) -> CandidateAssessment {
    let slugs = match listing.map(Listing::usable) {
        Some(UsableListing::Incompatible) => {
            return CandidateAssessment::blocked(harness, true, "incompatible_harness");
        }
        Some(UsableListing::Slugs(slugs)) => slugs,
        Some(UsableListing::NoEvidence) | None => return passthrough_assessment(harness),
    };

    if let Some(found) = find_enabled(input, harness, slugs, |slugs| {
        slug_tiers::find(input.model_id, &slugs)
    }) {
        let candidate_slugs = found.slugs();
        return CandidateAssessment {
            auth: None,
            harness: harness.to_string(),
            installed: true,
            candidate_slugs: candidate_slugs.clone(),
            filtered_slugs: candidate_slugs,
            chosen_slug: Some(input.model_id.to_string()),
            chosen_model: Some(input.model_id.to_string()),
            match_evidence: Some(MatchEvidence::Confirmed),
            skip_reason: None,
            disabled_by: Vec::new(),
        };
    }

    // Probe slugs didn't match, but if the alias declares the harness itself as its provider,
    // trust the constraint over possibly-stale probe cache.
    if input
        .provider_constraint
        .is_some_and(|p| p.eq_ignore_ascii_case(harness))
    {
        return CandidateAssessment {
            auth: None,
            harness: harness.to_string(),
            installed: true,
            candidate_slugs: Vec::new(),
            filtered_slugs: Vec::new(),
            chosen_slug: None,
            chosen_model: None,
            match_evidence: Some(MatchEvidence::Constrained),
            skip_reason: None,
            disabled_by: Vec::new(),
        };
    }

    CandidateAssessment::blocked(harness, true, "no_model_match")
}

/// A `provider/model` listing: the model must appear under a provider the constraint and
/// `provider_order` allow. A harness that cannot be driven, or whose listing failed or is
/// absent, passes the model through.
fn qualified_listing_assessment(
    input: &RoutingInput<'_>,
    harness: &str,
    provider_order: Option<&[String]>,
    listing: Option<&Listing>,
) -> CandidateAssessment {
    let slugs = match listing.map(Listing::usable) {
        Some(UsableListing::Incompatible) => {
            return CandidateAssessment::blocked(harness, true, "incompatible_harness");
        }
        Some(UsableListing::Slugs(slugs)) => slugs,
        Some(UsableListing::NoEvidence) | None => return passthrough_assessment(harness),
    };
    let select = |slugs: Vec<&str>| {
        select_probe_slug(
            input.model_id,
            input.provider_constraint,
            input.provider_for_order,
            provider_order,
            slugs,
        )
    };
    let selection = find_enabled(input, harness, slugs, |slugs| {
        Some(select(slugs)).filter(|selection| selection.chosen_slug.is_some())
    })
    .unwrap_or_else(|| select(slugs.iter().map(String::as_str).collect()));
    assessment_from_slug_selection(harness, selection, input.provider_constraint)
}

fn passthrough_assessment(harness: &str) -> CandidateAssessment {
    CandidateAssessment {
        auth: None,
        harness: harness.to_string(),
        installed: true,
        candidate_slugs: Vec::new(),
        filtered_slugs: Vec::new(),
        chosen_slug: None,
        chosen_model: None,
        match_evidence: Some(MatchEvidence::Passthrough),
        skip_reason: None,
        disabled_by: Vec::new(),
    }
}

fn native_provider_for_harness(harness: &str) -> Option<&'static str> {
    mars_schema::harness::parse(harness).and_then(registry::native_provider)
}

fn is_native_match(provider: Option<&str>, harness: &str) -> bool {
    provider
        .map(|provider| slug::provider_matches_native_harness(provider, harness))
        .unwrap_or(false)
}

fn provider_constraint_excludes_native_harness(
    provider_constraint: Option<&str>,
    harness: &str,
) -> bool {
    let Some(provider_constraint) = provider_constraint else {
        return false;
    };

    !slug::provider_matches_native_harness(provider_constraint, harness)
}

fn match_evidence_for_match(provider_constraint: Option<&str>) -> MatchEvidence {
    if provider_constraint.is_some() {
        MatchEvidence::Constrained
    } else {
        MatchEvidence::Confirmed
    }
}

fn parse_settings_provider_order(provider_order: Option<&[String]>) -> Vec<String> {
    provider_order
        .unwrap_or_default()
        .iter()
        .map(|provider| provider.trim().to_ascii_lowercase())
        .filter(|provider| !provider.is_empty())
        .collect()
}

fn effective_provider_for_order(input: &RoutingInput<'_>) -> Option<String> {
    input
        .provider_for_order
        .map(str::trim)
        .filter(|provider| !provider.is_empty() && !provider.eq_ignore_ascii_case("unknown"))
        .map(str::to_string)
        .or_else(|| models::infer_provider_from_model_id(input.model_id).map(str::to_string))
}

fn catalog_slugs_for_native_harness<'a>(
    harness: &str,
    catalog_model_slugs: Option<&'a [String]>,
) -> Vec<&'a str> {
    let Some(slugs) = catalog_model_slugs else {
        return Vec::new();
    };
    slugs
        .iter()
        .filter(|slug| {
            slug::parse(slug)
                .is_some_and(|parts| slug::provider_matches_native_harness(parts.provider, harness))
        })
        .map(String::as_str)
        .collect()
}

fn assessment_from_slug_selection(
    harness: &str,
    selection: SlugSelection,
    provider_constraint: Option<&str>,
) -> CandidateAssessment {
    if let Some(chosen_slug) = selection.chosen_slug.clone() {
        return CandidateAssessment {
            auth: None,
            harness: harness.to_string(),
            installed: true,
            candidate_slugs: selection.candidate_slugs,
            filtered_slugs: selection.filtered_slugs,
            chosen_model: slug::parse(&chosen_slug).map(|parts| parts.model_id.to_string()),
            chosen_slug: Some(chosen_slug),
            match_evidence: Some(match_evidence_for_match(provider_constraint)),
            skip_reason: None,
            disabled_by: Vec::new(),
        };
    }

    if !selection.candidate_slugs.is_empty() {
        return CandidateAssessment {
            auth: None,
            harness: harness.to_string(),
            installed: true,
            candidate_slugs: selection.candidate_slugs,
            filtered_slugs: selection.filtered_slugs,
            chosen_slug: None,
            chosen_model: None,
            match_evidence: None,
            skip_reason: Some("provider_constraint_unsatisfied"),
            disabled_by: Vec::new(),
        };
    }

    CandidateAssessment {
        auth: None,
        harness: harness.to_string(),
        installed: true,
        candidate_slugs: selection.candidate_slugs,
        filtered_slugs: selection.filtered_slugs,
        chosen_slug: None,
        chosen_model: None,
        match_evidence: None,
        skip_reason: Some("no_model_match"),
        disabled_by: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoProbes;

    impl ProbeResolver for NoProbes {
        fn refresh_stale(&mut self, _: &[HarnessId]) -> bool {
            false
        }

        fn listing(&mut self, _: HarnessId) -> Option<Listing> {
            None
        }

        fn listing_evidence(&mut self, _: HarnessId) -> ListingEvidence {
            ListingEvidence::default()
        }
    }

    fn installed(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    fn routing_input<'a>(
        model_id: &'a str,
        provider_for_order: Option<&'a str>,
        settings_harness_order: Option<&'a [String]>,
        config_default_harness: Option<&'a str>,
        installed_harnesses: &'a HashSet<String>,
        linked_harnesses: Option<&'a [String]>,
    ) -> RoutingInput<'a> {
        routing_input_with_catalog(
            model_id,
            provider_for_order,
            settings_harness_order,
            config_default_harness,
            installed_harnesses,
            linked_harnesses,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn routing_input_with_catalog<'a>(
        model_id: &'a str,
        provider_for_order: Option<&'a str>,
        settings_harness_order: Option<&'a [String]>,
        config_default_harness: Option<&'a str>,
        installed_harnesses: &'a HashSet<String>,
        linked_harnesses: Option<&'a [String]>,
        catalog_model_slugs: Option<&'a [String]>,
    ) -> RoutingInput<'a> {
        RoutingInput {
            preferred_harness: None,
            model_id,
            provider_for_order,
            provider_constraint: None,
            settings_provider_order: None,
            settings_harness_order,
            config_default_harness,
            installed_harnesses,
            excluded_harnesses: &[],
            harness_scope: match linked_harnesses {
                None => HarnessScope::Unrestricted,
                Some(names) => HarnessScope::Only(
                    names
                        .iter()
                        .map(|name| mars_schema::harness::parse(name).unwrap())
                        .collect(),
                ),
            },
            catalog_model_slugs,
            disabled: None,
        }
    }

    #[test]
    fn supported_model_does_not_turn_unknown_auth_into_success_or_rejection() {
        use crate::harness::host::AuthState;
        let installed = installed(&["claude"]);
        let input = routing_input(
            "claude-opus-4-6",
            Some("anthropic"),
            None,
            None,
            &installed,
            None,
        );
        for (auth, verdict, reason) in [
            (AuthState::Authenticated, Eligibility::Eligible, None),
            (
                AuthState::Unauthenticated,
                Eligibility::Blocked,
                Some("native_auth_unavailable"),
            ),
            (
                AuthState::Unknown {
                    reason: "PRIVATE_AUTH_DETAIL".into(),
                },
                Eligibility::Unverified,
                Some("auth_unknown"),
            ),
        ] {
            let assessment = evaluate_fixed_harness_with_auth_and_probes(
                &input,
                "claude",
                &mut NoProbes,
                |_| auth.clone(),
            );
            assert_eq!(assessment.match_evidence, Some(MatchEvidence::Confirmed));
            assert_eq!(assessment.auth, Some(auth));
            assert_eq!(assessment.eligibility(), verdict);
            assert_eq!(assessment.eligibility_reason(), reason);
            let trace = trace_for_fixed_harness(RouteSource::Cli, "claude", assessment, Vec::new());
            let accepted = acceptance::accept_route(
                &trace,
                &installed,
                acceptance::MatchPolicy::AllowPassthrough,
            );
            assert_eq!(accepted.is_ok(), verdict != Eligibility::Blocked);
            assert!(
                !serde_json::to_string(&report::ModelAttemptReport::from_trace(
                    "model", "model", "cli", &trace
                ))
                .unwrap()
                .contains("PRIVATE_AUTH_DETAIL")
            );
        }
    }

    #[test]
    fn a_disabled_provider_leaves_the_model_its_other_routes() {
        use crate::config::{ConfigFile, DisabledModelSource, EffectiveProjectConfig};
        use mars_schema::disabled_models::DisabledModel;

        struct OpenCode;
        impl ProbeResolver for OpenCode {
            fn refresh_stale(&mut self, _: &[HarnessId]) -> bool {
                false
            }
            fn listing(&mut self, _: HarnessId) -> Option<Listing> {
                Some(Listing {
                    slugs: [
                        "deepinfra/kimi-k3",
                        "openrouter/moonshotai/kimi-k3",
                        "zed/kimi-k3",
                    ]
                    .map(String::from)
                    .to_vec(),
                    succeeded: true,
                    ..Listing::default()
                })
            }
            fn listing_evidence(&mut self, _: HarnessId) -> ListingEvidence {
                ListingEvidence::default()
            }
        }
        let route = |providers: &[&str]| {
            let disabled_model_sources = providers
                .iter()
                .map(|provider| DisabledModelSource {
                    entry: DisabledModel::Provider(provider.to_string()),
                    aliases: Vec::new(),
                    tier: ConfigFile::Project,
                    file: None,
                })
                .collect();
            let config = EffectiveProjectConfig {
                disabled_model_sources,
                ..Default::default()
            };
            let catalog = models::catalog::Catalog::default();
            let aliases = models::Aliases::default();
            let installed = installed(&["opencode"]);
            let mut input = routing_input("kimi-k3", None, None, None, &installed, None);
            input.disabled = Some(DisabledModels::new(&config, &catalog, &aliases));
            let trace = evaluate_candidates(&input, &mut OpenCode, |_| AuthState::Unchecked);
            let slug = trace
                .selected_assessment()
                .and_then(|assessment| assessment.chosen_slug.clone());
            (slug, trace.disabled_message("kimi-k3"))
        };
        assert_eq!(route(&[]), (Some("deepinfra/kimi-k3".into()), None));
        assert_eq!(route(&["deepinfra"]), (Some("zed/kimi-k3".into()), None));
        let (slug, message) = route(&["deepinfra", "zed"]);
        assert_eq!(slug, None);
        assert!(
            message
                .unwrap()
                .contains("{ provider = \"deepinfra\" } in mars.toml")
        );
    }
}
