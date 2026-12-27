use indexmap::IndexMap;

use crate::build::policy::ModelList;
use crate::build::policy::walk::{Evaluation, Reason, walk};
use crate::compiler::agents::lower::NativeModel;
use crate::models::{ModelAlias, ModelSpec};
use mars_schema::HarnessId;
use mars_schema::alias::resolve_model_and_provider;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModelFallbackReason {
    NotPackageAlias,
    NoDeterministicId,
}

pub(super) struct ResolvedModel {
    pub native: NativeModel,
    pub fallback: Option<ModelFallbackReason>,
    /// The token `native` names: the list's default, or the first backup that runs on the
    /// harness. `None` when no model is set.
    pub token: Option<String>,
    /// Whether `token` is a backup instead of the list's default.
    pub from_policy: bool,
}

/// The list's default on this harness; when that doesn't run here, the first backup, in list
/// order, whose model does. An on-request entry is skipped, as launch fallback skips it. `when`
/// is guidance for the caller, not a condition. With no entry that fits, the result is the
/// harness default and the reason the default didn't resolve.
pub(super) fn resolve_model(
    list: &ModelList,
    harness: HarnessId,
    native_aliases: &[&str],
    aliases: &IndexMap<String, ModelAlias>,
) -> ResolvedModel {
    let walked = walk(list, None, None, false, |candidate| {
        let token = candidate.token();
        let resolved = resolve_token(token, harness, native_aliases, aliases);
        Ok::<_, std::convert::Infallible>(match (token, resolved.token.is_some()) {
            (Some(token), false) => Evaluation::Unroutable {
                reason: Reason::new(
                    "no_route",
                    format!("`{token}` has no model Mars can name on {harness}"),
                ),
                detail: resolved.fallback,
            },
            _ => Evaluation::eligible(resolved),
        })
    })
    .unwrap_or_else(|never| match never {});
    // The default is the first candidate walked, so when none runs its reason is the first.
    let default_fallback = walked
        .evaluations()
        .find_map(|evaluation| match evaluation {
            Evaluation::Unroutable { detail, .. } => *detail,
            Evaluation::Routable { .. } => None,
        });
    match walked.into_selected() {
        Some(selected) => ResolvedModel {
            from_policy: selected.position > 0,
            ..selected.value
        },
        None => ResolvedModel {
            native: NativeModel::Clear,
            fallback: default_fallback,
            token: None,
            from_policy: false,
        },
    }
}

fn resolve_token(
    token: Option<&str>,
    harness: HarnessId,
    native_aliases: &[&str],
    aliases: &IndexMap<String, ModelAlias>,
) -> ResolvedModel {
    let Some(token) = token else {
        return ResolvedModel {
            native: NativeModel::Clear,
            fallback: None,
            token: None,
            from_policy: false,
        };
    };
    let Some(alias) = aliases.get(token) else {
        return ResolvedModel {
            native: NativeModel::Clear,
            fallback: Some(ModelFallbackReason::NotPackageAlias),
            token: None,
            from_policy: false,
        };
    };

    let target = alias_target(alias);
    // A file-less OpenCode agent names its model as provider and id, so a bare id cannot be set.
    // The other harnesses take the id alone.
    let pinned = match harness {
        HarnessId::OpenCode => alias
            .pinned_model_id()
            .filter(|model| model.contains('/'))
            .map(str::to_owned),
        _ => alias
            .pinned_model_id()
            .and_then(|_| Some(resolve_model_and_provider(alias, &[])?.0)),
    };
    if let Some(model) = pinned
        && target == Some(harness)
    {
        return ResolvedModel {
            native: NativeModel::Set(model),
            fallback: None,
            token: Some(token.to_string()),
            from_policy: false,
        };
    }
    if native_aliases.contains(&token) && target == Some(harness) {
        return ResolvedModel {
            native: NativeModel::Set(token.to_string()),
            fallback: None,
            token: Some(token.to_string()),
            from_policy: false,
        };
    }

    ResolvedModel {
        native: NativeModel::Clear,
        fallback: Some(ModelFallbackReason::NoDeterministicId),
        token: None,
        from_policy: false,
    }
}

fn alias_target(alias: &ModelAlias) -> Option<HarnessId> {
    if let Some(harness) = alias.harness.as_deref() {
        return mars_schema::harness::parse(harness);
    }

    let provider = match &alias.spec {
        ModelSpec::Pinned { model, provider }
        | ModelSpec::PinnedWithMatch {
            model, provider, ..
        } => provider
            .as_deref()
            .or_else(|| crate::models::infer_provider_from_model_id(model)),
        ModelSpec::AutoResolve { provider, .. } => provider.as_deref(),
        ModelSpec::Inherit => None,
    }?;
    crate::harness::registry::native_harness_for_provider(provider)
}
