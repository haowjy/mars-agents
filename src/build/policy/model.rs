use indexmap::IndexMap;

use crate::build::policy::walk::Candidate;
use crate::build::policy::{Matcher, PolicyLayer, PolicySource, Role};
use crate::error::{ConfigError, MarsError};
use crate::models::{self, ModelAlias, ModelsCache};

pub(super) struct ResolvedModel<'a> {
    pub(super) model_token: String,
    pub(super) model_source: PolicySource,
    pub(super) model: String,
    pub(super) alias: Option<&'a ModelAlias>,
    pub(super) provider_for_order: Option<String>,
    pub(super) provider_constraint: Option<String>,
    pub(super) warnings: Vec<String>,
    /// An alias the cached catalog resolves to no model: the token stands in as the model ID.
    pub(super) unresolved_alias: bool,
}

/// A model token as a launch resolves it: the model ID and the providers routing reads.
#[derive(Debug, Clone)]
pub(crate) struct RoutedModel {
    pub token: String,
    pub model_id: String,
    pub provider_for_order: Option<String>,
    pub provider_constraint: Option<String>,
}

impl RoutedModel {
    pub(super) fn of(model: ResolvedModel<'_>) -> Self {
        Self {
            token: model.model_token,
            model_id: model.model,
            provider_for_order: model.provider_for_order,
            provider_constraint: model.provider_constraint,
        }
    }

    /// What `token` names in `cache`; `None` for an alias the catalog resolves to no model.
    pub(crate) fn resolve(
        token: &str,
        aliases: &IndexMap<String, ModelAlias>,
        cache: &ModelsCache,
    ) -> Option<Self> {
        resolve_candidate(Candidate::Asked(token), false, aliases, cache)
            .ok()
            .filter(|model| !model.unresolved_alias && !model.model.trim().is_empty())
            .map(Self::of)
    }
}

/// Where a step of the walk's model came from: the command line, the default's layer (the
/// config's `default_model` is the project's), or a backup's.
pub(super) fn candidate_source(candidate: Candidate<'_>) -> PolicySource {
    match candidate {
        Candidate::Unset => PolicySource::Unset,
        Candidate::Asked(_) => PolicySource::Cli,
        Candidate::Entry(entry) => match (entry.role, entry.layer) {
            (Role::Default, PolicyLayer::Overlay) => PolicySource::Overlay,
            (Role::Default, PolicyLayer::Profile) => PolicySource::Profile,
            (Role::Default, PolicyLayer::Settings) => PolicySource::Project,
            (_, PolicyLayer::Overlay) => PolicySource::OverlayModelPolicy,
            (_, _) => PolicySource::ProfileModelPolicy,
        },
    }
}

/// The model a step of the walk names.
pub(super) fn resolve_candidate<'a>(
    candidate: Candidate<'_>,
    literal_model: bool,
    aliases: &'a IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Result<ResolvedModel<'a>, MarsError> {
    let source = candidate_source(candidate);
    let token = candidate.token().unwrap_or_default().to_string();
    match candidate {
        Candidate::Asked(_) if literal_model => Ok(resolve_literal_model(token, source)),
        Candidate::Entry(entry) if entry.matcher == Matcher::Model => {
            Ok(resolve_literal_model(token, source))
        }
        _ => resolve_model_token(token, source, aliases, cache),
    }
}

/// The model ID a token names: an alias's, or the token itself when it is no alias. `None` for
/// an alias the cached catalog cannot resolve.
pub(crate) fn model_id_of_token(
    token: &str,
    aliases: &IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Option<String> {
    match aliases.get(token) {
        Some(alias) => models::resolve_model_id_for_alias(alias, cache),
        None => Some(models::split_provider_constrained_model_token(token).0),
    }
}

/// The pattern alias the step names that matches no row of `cache`, which has rows.
/// `resolve_model_token` would use the token as a model id; pass 1 passes the entry over
/// instead, so pass 2 can try every provider's rows before that fallback.
pub(crate) fn pattern_miss<'a>(
    candidate: Candidate<'_>,
    literal_model: bool,
    aliases: &'a IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Option<&'a ModelAlias> {
    let literal = match candidate {
        Candidate::Unset => return None,
        Candidate::Asked(_) => literal_model,
        Candidate::Entry(entry) => entry.matcher == Matcher::Model,
    };
    let token = candidate.token().filter(|_| !literal)?;
    let alias = aliases.get(token)?;
    let pattern =
        alias.pinned_model_id().is_none() && !matches!(alias.spec, models::ModelSpec::Inherit);
    (pattern && !cache.models.is_empty() && alias.resolve(&cache.models).is_none()).then_some(alias)
}

pub(super) fn resolve_model_token<'a>(
    model_token: String,
    model_source: PolicySource,
    aliases: &'a IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Result<ResolvedModel<'a>, MarsError> {
    let mut warnings = Vec::new();
    let alias = aliases.get(&model_token);
    let (raw_model_token, token_provider_constraint) =
        models::split_provider_constrained_model_token(&model_token);
    if let Some(alias) = alias
        && matches!(alias.spec, models::ModelSpec::Inherit)
    {
        return Err(MarsError::Config(ConfigError::Invalid {
            message: models::alias_has_no_model(&model_token),
        }));
    }
    let resolved = model_id_of_token(&model_token, aliases, cache);
    let unresolved_alias = resolved.is_none();
    let model = resolved.unwrap_or_else(|| {
        warnings.push(format!(
            "model alias `{model_token}` did not resolve from cached catalog; using token as model id"
        ));
        raw_model_token.clone()
    });

    let provider_constraint = alias
        .and_then(models::provider_constraint_for_alias)
        .or(token_provider_constraint.clone());
    let provider_for_order = if let Some(entry) = alias {
        models::resolve_provider_for_alias(entry, cache)
            .or_else(|| models::infer_provider_from_model_id(&model).map(str::to_string))
    } else {
        token_provider_constraint
            .or_else(|| models::infer_provider_from_model_id(&model).map(str::to_string))
    };

    Ok(ResolvedModel {
        model_token,
        model_source,
        model,
        alias,
        provider_for_order,
        provider_constraint,
        warnings,
        unresolved_alias,
    })
}

pub(super) fn resolve_literal_model(
    model_token: String,
    model_source: PolicySource,
) -> ResolvedModel<'static> {
    let (model, token_provider_constraint) =
        models::split_provider_constrained_model_token(&model_token);
    let provider_constraint = token_provider_constraint.clone();
    let provider_for_order = token_provider_constraint
        .or_else(|| models::infer_provider_from_model_id(&model).map(str::to_string));

    ResolvedModel {
        model_token,
        model_source,
        model,
        alias: None,
        provider_for_order,
        provider_constraint,
        warnings: Vec::new(),
        unresolved_alias: false,
    }
}
