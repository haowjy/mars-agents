//! Human model inventory. Curation is confined to this display command.

use crate::config::routing_settings::ResolvedRoutingSettings;
use crate::curation::{CuratedRow, CuratedRules, Decision};
use crate::diagnostic::Diagnostic;
use crate::error::{ConfigError, MarsError};
use crate::harness::host::{CapabilityCollectionOptions, CapabilitySession, NativeAuthCache};
use crate::harness::registry;
use crate::models::catalog::Catalog;
use crate::models::harness_model::resolve_harness_model;
use crate::models::possible::{ListingIssue, Provenance, SessionPossibleSource};
use crate::models::reasoning;
use crate::models::{self, ModelsCache};
use crate::routing::{self, RoutingInput, slug};
use crate::types::MarsContext;
use mars_schema::effort::Levels;

use super::models::{CatalogViewArgs, ListArgs};
use super::models_common::{
    Aliases, alias_instructions_for, catalog_providers, load_aliases,
    load_project_config_layers_optional, models_cache_ttl_hours, print_alias_instructions_text,
};
use super::output;

fn catalog(
    ctx: &MarsContext,
    config: Option<&crate::config::LoadedProjectConfig>,
    refresh_models: bool,
    no_refresh_models: bool,
) -> Result<(ModelsCache, models::RefreshOutcome), MarsError> {
    let refresh = models::resolve_models_refresh_control(refresh_models, no_refresh_models)?;
    models::ensure_fresh_with_catalog_providers(
        ctx.layout.store(),
        models_cache_ttl_hours(config),
        refresh.catalog_mode,
        &catalog_providers(config),
    )
}

pub(super) fn run_catalog(
    args: &CatalogViewArgs,
    ctx: &MarsContext,
    json: bool,
) -> Result<i32, MarsError> {
    let config = load_project_config_layers_optional(&ctx.layout)?;
    let (cache, outcome) = catalog(
        ctx,
        config.as_ref(),
        args.refresh_models,
        args.no_refresh_models,
    )?;
    if json {
        let entries = cache
            .models
            .iter()
            .map(|model| {
                serde_json::json!({
                    "id": model.id,
                    "provider": model.provider,
                    "provider_key": model.provider_key,
                    "release_date": model.release_date,
                    "description": model.description,
                    "context_window": model.context_window,
                    "max_output": model.max_output,
                    "cost_input": model.cost_input,
                    "cost_output": model.cost_output,
                    "cost_cache_read": model.cost_cache_read,
                    "cost_cache_write": model.cost_cache_write,
                    "cost_reasoning": model.cost_reasoning,
                    "reasoning": reasoning::listing(Some(model), &Levels::Any),
                })
            })
            .collect::<Vec<_>>();
        super::output::print_json_pretty(&serde_json::json!({
            "catalog": entries,
            "fetched_at": cache.fetched_at,
            "cache_available": cache.fetched_at.is_some(),
            "cache_warning": warning(&outcome),
            "cache_refresh": outcome,
        }));
    } else {
        print_cache_warning(&outcome);
        println!(
            "{:<18} {:<36} {:<12} {:>10} {:>10} DESCRIPTION",
            "PROVIDER", "MODEL", "RELEASE", "INPUT", "OUTPUT"
        );
        for model in &cache.models {
            println!(
                "{:<18} {:<36} {:<12} {:>10} {:>10} {}",
                model.provider,
                model.id,
                model.release_date.as_deref().unwrap_or("—"),
                cost(model.cost_input),
                cost(model.cost_output),
                model.description.as_deref().unwrap_or("")
            );
        }
    }
    Ok(0)
}

pub(super) fn run_aliases(
    args: &CatalogViewArgs,
    ctx: &MarsContext,
    json: bool,
) -> Result<i32, MarsError> {
    let config = load_project_config_layers_optional(&ctx.layout)?;
    let lock = crate::lock::load_for_runtime_aliases(&ctx.layout)?;
    let aliases = models::merged_runtime_aliases(
        &lock.dependency_model_aliases,
        config.as_ref().map(|loaded| &loaded.effective.models),
    );
    let (cache, outcome) = catalog(
        ctx,
        config.as_ref(),
        args.refresh_models,
        args.no_refresh_models,
    )?;
    let outside = outside_catalog_providers(config.as_ref());
    let mut resolved = models::resolve_all_static(&aliases, &cache);
    let before = resolved.len();
    resolved.retain(|name, _| {
        aliases.get(name).is_none_or(|alias| {
            !outside(models::resolve_provider_for_alias(alias, &cache.models).as_deref())
        })
    });
    let left_out = (before > resolved.len()).then(|| {
        let count = before - resolved.len();
        format!(
            "{count} {} left out: {} provider is outside catalog_providers",
            if count == 1 { "alias" } else { "aliases" },
            if count == 1 { "its" } else { "their" },
        )
    });
    let disabled_entries = config
        .as_ref()
        .map(|config| config.effective.disabled_model_sources.as_slice())
        .unwrap_or_default();
    let disabled = models::disabled::DisabledModels::new(
        disabled_entries,
        &cache.catalog,
        &lock.dependency_model_aliases,
    );
    // A disabled model never runs, so its alias's text reaches nothing.
    let instructions_for = |alias: &models::ResolvedAlias| {
        if disabled
            .of_model(&alias.model_id, Some(&alias.provider))
            .is_empty()
        {
            alias_instructions_for(&alias.name, &lock.dependency_model_aliases, config.as_ref())
        } else {
            Default::default()
        }
    };
    if json {
        let rows = resolved
            .values()
            .map(|alias| {
                let mut value = serde_json::to_value(alias).unwrap();
                // Static aliases have no routing assessment. The shared
                // ResolvedAlias default `harness_source=unavailable` is not an
                // authored source and would mislead machine consumers here.
                value.as_object_mut().unwrap().remove("harness_source");
                value["resolved_model"] = serde_json::json!(alias.model_id);
                value["description"] = serde_json::json!(alias.description);
                value["mode"] = serde_json::json!(alias_mode(aliases.get(&alias.name)));
                let mars_schema::append_instructions::ResolvedInstructions { pieces, replaced } =
                    instructions_for(alias);
                if !pieces.is_empty() {
                    value["append_instructions"] = serde_json::json!(pieces);
                }
                if !replaced.is_empty() {
                    value["replaced_append_instructions"] = serde_json::json!(replaced);
                }
                value
            })
            .collect::<Vec<_>>();
        let mut out = serde_json::json!({
            "aliases": rows,
            "cache_available": cache.fetched_at.is_some(),
            "cache_warning": warning(&outcome),
            "cache_refresh": outcome,
        });
        if let Some(left_out) = &left_out {
            out["left_out"] = serde_json::json!(left_out);
        }
        super::output::print_json_pretty(&out);
    } else {
        print_cache_warning(&outcome);
        println!(
            "{:<18} {:<14} {:<36} DESCRIPTION [NOTE]",
            "ALIAS", "MODE", "RESOLVED"
        );
        let mut extra_instructions = Vec::new();
        for alias in resolved.values() {
            let mode = alias_mode(aliases.get(&alias.name));
            println!(
                "{:<18} {:<14} {:<36} {}",
                alias.name,
                mode,
                alias.model_id,
                output::with_note(
                    alias.description.as_deref().unwrap_or(""),
                    alias.note.as_deref()
                )
            );
            let mars_schema::append_instructions::ResolvedInstructions { pieces, replaced } =
                instructions_for(alias);
            if !pieces.is_empty() || !replaced.is_empty() {
                extra_instructions.push((pieces, replaced));
            }
        }
        if let Some(left_out) = &left_out {
            println!("{left_out}");
        }
        if !extra_instructions.is_empty() {
            println!();
            let all_pieces: Vec<_> = extra_instructions
                .iter()
                .flat_map(|(pieces, _)| pieces.iter().cloned())
                .collect();
            let all_replaced: Vec<_> = extra_instructions
                .iter()
                .flat_map(|(_, replaced)| replaced.iter().cloned())
                .collect();
            print_alias_instructions_text(&all_pieces, &all_replaced, "");
        }
    }
    Ok(0)
}

pub(super) fn run_list(args: &ListArgs, ctx: &MarsContext, json: bool) -> Result<i32, MarsError> {
    let harness = args
        .harness
        .as_deref()
        .map(|name| {
            mars_schema::harness::parse(name).ok_or_else(|| {
                MarsError::Config(ConfigError::Invalid {
                    message: format!(
                        "unknown harness `{name}`; valid harnesses: {}",
                        mars_schema::harness::names()
                    ),
                })
            })
        })
        .transpose()?;
    let config = load_project_config_layers_optional(&ctx.layout)?;
    let defaults = crate::config::Settings::default();
    let settings = config
        .as_ref()
        .map(|c| &c.effective.settings)
        .unwrap_or(&defaults);
    let mut routing_settings = ResolvedRoutingSettings::from_settings(settings);
    routing_settings.target_source = config
        .as_ref()
        .map(|c| c.effective.target_source.clone())
        .unwrap_or_default();
    let mut routing_diagnostics = routing_settings.diagnostic_messages();
    if !json {
        print_warnings(&routing_diagnostics);
    }
    let scope = &routing_settings.harness_scope;
    let rules = CuratedRules::load(&ctx.layout)?;
    let Aliases {
        merged: aliases,
        dependency: dependency_aliases,
    } = load_aliases(
        &ctx.layout,
        config.as_ref().map(|loaded| &loaded.effective.models),
    )?;
    let (cache, outcome) = match catalog(
        ctx,
        config.as_ref(),
        args.refresh_models,
        args.no_refresh_models,
    ) {
        Ok(value) => value,
        Err(err @ MarsError::ModelCacheUnavailable { .. }) if json => {
            super::output::print_json_pretty(&serde_json::json!({
                "error": {"code": "model_cache_unavailable", "message": err.to_string()},
                "routing_diagnostics": routing_diagnostics,
            }));
            return Ok(1);
        }
        Err(err) => return Err(err),
    };
    let refresh =
        models::resolve_models_refresh_control(args.refresh_models, args.no_refresh_models)?;
    let mut session = CapabilitySession::collect(&CapabilityCollectionOptions {
        offline: models::is_mars_offline(),
        probe_refresh: refresh.probe_refresh,
        ..Default::default()
    });
    let installed = session.installed_harnesses();
    let (possible, listing_diagnostics) = {
        let mut source = SessionPossibleSource::new(&cache, &mut session, scope);
        let rows = source.all_rows();
        let diagnostics = source
            .listing_issues()
            .into_iter()
            .map(|issue| match issue {
                ListingIssue::Unavailable {
                    harness,
                    last_error,
                } => match last_error {
                    Some(error) => format!("{harness}: listing unavailable: {error}"),
                    None => format!("{harness}: listing unavailable"),
                },
                ListingIssue::RetainedAfterFailedRefresh {
                    harness,
                    last_error,
                } => match last_error {
                    Some(error) => format!(
                        "{harness}: refresh failed; serving last successful listing: {error}"
                    ),
                    None => format!("{harness}: refresh failed; serving last successful listing"),
                },
            })
            .collect::<Vec<_>>();
        (rows, diagnostics)
    };
    let provider_order = settings.provider_order.as_deref().unwrap_or_default();
    // Listing above has loaded the probes this reads; the check never loads any itself.
    if let Some(known) =
        session.known_providers(provider_order, &models::catalog_model_slugs(&cache))
    {
        let unknown = crate::harness::known_providers::unknown_provider_order_warnings(
            provider_order,
            &known,
        );
        if !json {
            print_warnings(&unknown);
        }
        routing_diagnostics.extend(unknown);
    }
    let disabled_entries = config
        .as_ref()
        .map(|config| config.effective.disabled_model_sources.as_slice())
        .unwrap_or_default();
    let disabled = models::disabled::DisabledModels::new(
        disabled_entries,
        &cache.catalog,
        &dependency_aliases,
    );
    let unknown_disabled = disabled.unknown_entries();
    if !json {
        print_warnings(&unknown_disabled);
    }
    routing_diagnostics.extend(unknown_disabled);
    let view = rules.project(&possible, scope);
    let diagnostics = view
        .diagnostics
        .iter()
        .cloned()
        .chain(listing_diagnostics)
        .collect::<Vec<_>>();
    let resolved = models::resolve_all_static(&aliases, &cache);
    let native_auth = NativeAuthCache::default();
    let catalog_slugs = models::catalog_model_slugs(&cache);
    let outside = outside_catalog_providers(config.as_ref());
    let mut rows = Vec::new();
    let mut effort_texts = Vec::new();
    let mut disabled_rows = 0;
    for row in &view.rows {
        // A provider `catalog_providers` leaves out is hidden, like a curated hide: `--all` shows it.
        let hidden = outside(row.key.provider.as_deref());
        if !args.all && (hidden || !matches!(row.decision, Decision::Shown { .. })) {
            continue;
        }
        if harness.is_some_and(|id| id != row.key.harness) {
            continue;
        }
        if args.r#match.as_ref().is_some_and(|pattern| {
            !models::glob_match(
                &pattern.to_lowercase(),
                &row.key.harness_model_id.to_lowercase(),
            )
        }) {
            continue;
        }
        let disabled_by = disabled.of_route(
            row.key.harness,
            row.key.provider.as_deref(),
            &row.key.model_id,
        );
        if !args.all && !disabled_by.is_empty() {
            disabled_rows += 1;
            continue;
        }
        let alias_names = resolved
            .values()
            .filter(|alias| {
                slug::model_ids_match(
                    slug::parse(&alias.model_id)
                        .map_or(alias.model_id.as_str(), |parts| parts.model_id),
                    &row.key.model_id,
                ) && row
                    .key
                    .provider
                    .as_deref()
                    .is_none_or(|provider| slug::providers_match(&alias.provider, provider))
            })
            .map(|alias| alias.name.clone())
            .collect::<Vec<_>>();
        let assessment = args
            .live
            .then(|| {
                assess(
                    row,
                    &installed,
                    &routing_settings,
                    &catalog_slugs,
                    &mut session,
                    &native_auth,
                )
            })
            .flatten();
        let disabled_reason = (!disabled_by.is_empty()).then(|| {
            models::disabled::message(&format!("model `{}`", row.key.model_id), &disabled_by)
        });
        let (eligibility, reason) = if disabled_reason.is_some() {
            (Some("disabled".to_owned()), disabled_reason.clone())
        } else {
            assessment.map_or((None, None), |(state, reason)| {
                (Some(state), reason.map(str::to_owned))
            })
        };
        let (decision, tier) = match row.decision {
            Decision::Shown { tier } if hidden => ("hidden", tier),
            Decision::Shown { tier } => ("shown", tier),
            Decision::Hidden { tier } => ("hidden", tier),
            Decision::Unmatched => ("unmatched", None),
        };
        let reasoning = reasoning_of(row, &cache.catalog);
        effort_texts.push(
            reasoning
                .as_ref()
                .map(|listing| listing.text())
                .unwrap_or_default(),
        );
        let entry = serde_json::json!({
            "harness": row.key.harness,
            "harness_model_id": row.key.harness_model_id,
            "model_id": row.key.model_id,
            "provider": row.key.provider,
            "origin": row.origin,
            "provenance": row.possible.as_ref().map(|p| &p.provenance),
            "via": via(row),
            "aliases": alias_names,
            "curated": {"decision": decision, "tier": tier},
            "disabled": disabled_reason.is_some(),
            "disabled_reason": disabled_reason,
            "eligibility": eligibility,
            "reason": reason,
            "reasoning": reasoning,
        });
        rows.push(entry);
    }
    let left_out = (disabled_rows > 0).then(|| {
        format!(
            "{disabled_rows} {} left out by disabled-models: `mars models list --all` shows {}",
            if disabled_rows == 1 { "row" } else { "rows" },
            if disabled_rows == 1 { "it" } else { "them" },
        )
    });
    if json {
        let mut out = serde_json::json!({
            "models": rows,
            "diagnostics": diagnostics,
            "routing_diagnostics": routing_diagnostics,
            "cache_warning": warning(&outcome),
            "cache_refresh": outcome,
        });
        if let Some(left_out) = &left_out {
            out["left_out"] = serde_json::json!(left_out);
        }
        super::output::print_json_pretty(&out);
    } else {
        print_cache_warning(&outcome);
        print_warnings(&diagnostics);
        let via_width = rows
            .iter()
            .filter_map(|row| row["via"].as_str().map(str::len))
            .max()
            .unwrap_or(0)
            .max(18);
        println!(
            "{:<10} {:<36} {:<16} {:<10} {:<via_width$} {:<18} {:<12} {:<32} ALIASES",
            "HARNESS", "MODEL", "PROVIDER", "ORIGIN", "VIA", "CURATION", "ELIGIBILITY", "EFFORT"
        );
        for (row, effort) in rows.iter().zip(&effort_texts) {
            let mut line = format!(
                "{:<10} {:<36} {:<16} {:<10} {:<via_width$} {:<18} {:<12} {:<32} {}",
                row["harness"].as_str().unwrap_or(""),
                row["harness_model_id"].as_str().unwrap_or(""),
                row["provider"].as_str().unwrap_or("—"),
                row["origin"].as_str().unwrap_or(""),
                row["via"].as_str().unwrap_or(""),
                curated_text(row),
                row["eligibility"].as_str().unwrap_or("—"),
                effort,
                row["aliases"]
                    .as_array()
                    .map(|a| a
                        .iter()
                        .filter_map(|v| v.as_str())
                        .collect::<Vec<_>>()
                        .join(","))
                    .unwrap_or_default()
            );
            if let Some(reason) = row["disabled_reason"].as_str() {
                line.push_str(&format!("  [{reason}]"));
            }
            println!("{line}");
        }
        if let Some(left_out) = &left_out {
            println!("{left_out}");
        }
    }
    Ok(0)
}

/// Whether `catalog_providers`, when the project sets it, leaves a provider out: the model views
/// hide such rows. An unknown provider is not hidden.
fn outside_catalog_providers(
    config: Option<&crate::config::LoadedProjectConfig>,
) -> impl Fn(Option<&str>) -> bool {
    let listed = config.and_then(|loaded| loaded.effective.settings.catalog_providers.clone());
    move |provider| match (&listed, provider) {
        (Some(listed), Some(provider)) => !mars_schema::models::provider_filter(listed)(provider),
        _ => false,
    }
}

/// The levels a row can send.
fn reasoning_of(row: &CuratedRow, catalog: &Catalog) -> Option<reasoning::ReasoningListing> {
    let harness = row.key.harness;
    let identity =
        reasoning::catalog_identity(harness, &row.key.model_id, &row.key.harness_model_id)?;
    reasoning::listing(
        reasoning::catalog_row(catalog, &identity),
        &reasoning::harness_set(harness),
    )
}

fn assess(
    row: &CuratedRow,
    installed: &std::collections::HashSet<String>,
    settings: &ResolvedRoutingSettings,
    catalog_slugs: &[String],
    session: &mut CapabilitySession,
    auth: &NativeAuthCache,
) -> Option<(String, Option<&'static str>)> {
    if !installed.contains(row.key.harness.as_str()) {
        return Some(("blocked".into(), Some("not_installed")));
    }
    // Probe-backed inventories are keyed by exact launch slug. A broad
    // provider constraint intentionally groups variants for ordinary routing,
    // but would score the wrong displayed row here.
    let model_id = if registry::native_provider(row.key.harness).is_none() {
        &row.key.harness_model_id
    } else {
        &row.key.model_id
    };
    let evidence = routing::RoutingSettingsEvidence::new(
        model_id,
        row.key.provider.as_deref(),
        row.key.provider.as_deref(),
        installed,
        Some(catalog_slugs),
        // The listing marks a disabled row itself.
        None,
        settings,
    );
    let input: RoutingInput<'_> = evidence.routing_input();
    let result = routing::evaluate_fixed_harness_with_auth_and_probes(
        &input,
        row.key.harness.as_str(),
        session,
        |harness| auth.state(harness),
    );
    associated_verdict(row, &result)
}

fn associated_verdict(
    row: &CuratedRow,
    result: &routing::CandidateAssessment,
) -> Option<(String, Option<&'static str>)> {
    let projected = resolve_harness_model(
        row.key.harness,
        &row.key.model_id,
        result.chosen_slug.as_deref(),
        result.chosen_model.as_deref(),
        row.key.provider.as_deref(),
        row.key.provider.as_deref(),
    );
    if !slug::model_ids_match(&projected.harness_model_id, &row.key.harness_model_id) {
        return None;
    }
    Some((
        result.eligibility().label().into(),
        result.eligibility_reason(),
    ))
}

fn via(row: &CuratedRow) -> String {
    match row.possible.as_ref().map(|p| &p.provenance) {
        Some(Provenance::Enumerated {
            observed_at,
            latest_attempt_ok,
            ..
        }) => {
            let age = models::now_unix_secs_value().saturating_sub(*observed_at);
            let age = if age < 60 {
                format!("{age}s")
            } else if age < 3600 {
                format!("{}m", age / 60)
            } else {
                format!("{}h", age / 3600)
            };
            if *latest_attempt_ok {
                format!("listed {age}")
            } else {
                format!("listed {age}, refresh failed")
            }
        }
        Some(Provenance::Inferred { .. }) => "catalog".into(),
        None => "—".into(),
    }
}

fn curated_text(row: &serde_json::Value) -> String {
    let decision = row["curated"]["decision"].as_str().unwrap_or("unmatched");
    match row["curated"]["tier"].as_str() {
        Some(tier) => format!("{decision} ({tier})"),
        None => decision.to_string(),
    }
}

fn warning(outcome: &models::RefreshOutcome) -> Option<String> {
    models::refresh_diagnostic(outcome).map(|diagnostic| diagnostic.message)
}
fn print_cache_warning(outcome: &models::RefreshOutcome) {
    let shown: Vec<Diagnostic> = models::refresh_diagnostic(outcome).into_iter().collect();
    output::print_diagnostics(&shown, false);
}
fn print_warnings(messages: &[String]) {
    let diagnostics: Vec<Diagnostic> = messages
        .iter()
        .map(|message| Diagnostic::warning("routing-settings", message.as_str()))
        .collect();
    output::print_diagnostics(&diagnostics, false);
}
fn cost(value: Option<f64>) -> String {
    value
        .map(|v| format!("${v:.2}"))
        .unwrap_or_else(|| "—".into())
}

fn alias_mode(alias: Option<&models::ModelAlias>) -> &'static str {
    match alias.map(|value| &value.spec) {
        Some(models::ModelSpec::Pinned { .. } | models::ModelSpec::PinnedWithMatch { .. }) => {
            "pinned"
        }
        Some(models::ModelSpec::AutoResolve { .. }) => "auto-resolve",
        Some(models::ModelSpec::Inherit) | None => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curation::{RowKey, RowOrigin};
    use crate::routing::MatchEvidence;

    #[test]
    fn live_verdict_cannot_cross_provider_or_model_spelling() {
        let row = CuratedRow {
            key: RowKey {
                harness: mars_schema::HarnessId::OpenCode,
                harness_model_id: "openai/gpt-5".into(),
                provider: Some("openai".into()),
                model_id: "gpt-5".into(),
            },
            possible: None,
            origin: RowOrigin::Declared,
            decision: Decision::Shown { tier: None },
        };
        let mut assessment = routing::CandidateAssessment {
            auth: Some(crate::harness::host::AuthState::Unchecked),
            harness: "opencode".into(),
            installed: true,
            candidate_slugs: vec![],
            filtered_slugs: vec![],
            chosen_slug: Some("xai/gpt-5".into()),
            chosen_model: Some("gpt-5".into()),
            match_evidence: Some(MatchEvidence::Confirmed),
            skip_reason: None,
            disabled_by: vec![],
        };
        assert!(associated_verdict(&row, &assessment).is_none());
        assessment.chosen_slug = Some("openai/gpt-6".into());
        assert!(associated_verdict(&row, &assessment).is_none());
        assessment.chosen_slug = Some("openai/GPT.5".into());
        assert_eq!(
            associated_verdict(&row, &assessment).unwrap().0,
            "unverified"
        );
    }
}
