use indexmap::IndexMap;

use crate::build::policy::walk::Candidate;
use crate::build::policy::{Matcher, PolicyLayer, PolicySource, Role};
use crate::error::MarsError;
use crate::models::{self, ModelAlias, ModelsCache};

pub(super) struct ResolvedModel<'a> {
    pub(super) model_token: String,
    pub(super) model_source: PolicySource,
    pub(super) model: String,
    pub(super) alias: Option<&'a ModelAlias>,
    pub(super) provider_for_order: Option<String>,
    pub(super) provider_constraint: Option<String>,
    pub(super) warnings: Vec<String>,
}

/// The model a step of the walk names. The source says where the choice came from: the command
/// line, the default's layer (the config's `default_model` is the project's), or a backup's.
pub(super) fn resolve_candidate<'a>(
    candidate: Candidate<'_>,
    literal_model: bool,
    aliases: &'a IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Result<ResolvedModel<'a>, MarsError> {
    match candidate {
        Candidate::Unset => resolve_model_token(String::new(), PolicySource::Unset, aliases, cache),
        Candidate::Asked(token) if literal_model => {
            Ok(resolve_literal_model(token.to_string(), PolicySource::Cli))
        }
        Candidate::Asked(token) => {
            resolve_model_token(token.to_string(), PolicySource::Cli, aliases, cache)
        }
        Candidate::Entry(entry) => {
            let source = match (entry.role, entry.layer) {
                (Role::Default, PolicyLayer::Overlay) => PolicySource::Overlay,
                (Role::Default, PolicyLayer::Profile) => PolicySource::Profile,
                (Role::Default, PolicyLayer::Settings) => PolicySource::Project,
                (_, PolicyLayer::Overlay) => PolicySource::OverlayModelPolicy,
                (_, _) => PolicySource::ProfileModelPolicy,
            };
            match entry.matcher {
                Matcher::Model => Ok(resolve_literal_model(entry.token.clone(), source)),
                _ => resolve_model_token(entry.token.clone(), source, aliases, cache),
            }
        }
    }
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
            message: format!(
                "alias `{model_token}` has no model: it sets none and no layer below defines `{model_token}`"
            ),
        }));
    }
    let model = if let Some(alias) = alias {
        match models::resolve_model_id_for_alias(alias, cache) {
            Some(model_id) => model_id,
            None => {
                warnings.push(format!(
                    "model alias `{model_token}` did not resolve from cached catalog; using token as model id"
                ));
                raw_model_token.clone()
            }
        }
    } else {
        raw_model_token.clone()
    };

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
    }
}
