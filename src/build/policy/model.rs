use indexmap::IndexMap;

use crate::build::policy::walk::Candidate;
use crate::build::policy::{Matcher, PolicyLayer, PolicySource, Role};
use crate::error::{ConfigError, MarsError};
use crate::models::{ModelAlias, ModelsCache};
use mars_schema::alias::{NamedModel, name_literal_model, name_model};

pub(super) struct ResolvedModel {
    pub(super) model_token: String,
    pub(super) model_source: PolicySource,
    pub(super) model: String,
    /// Named by an alias, which the token is, rather than by its ID.
    pub(super) by_alias: bool,
    pub(super) provider_for_order: Option<String>,
    pub(super) provider_constraint: Option<String>,
    pub(super) warnings: Vec<String>,
    /// An alias the cached catalog resolves to no model: the token stands in as the model ID.
    pub(super) unresolved_alias: bool,
}

impl ResolvedModel {
    fn of(
        model_token: String,
        model_source: PolicySource,
        named: NamedModel<'_>,
        warnings: Vec<String>,
    ) -> Self {
        Self {
            model_token,
            model_source,
            model: named.id,
            by_alias: named.alias.is_some(),
            provider_for_order: named.provider,
            provider_constraint: named.provider_constraint,
            warnings,
            unresolved_alias: named.unresolved,
        }
    }
}

/// Where a step of the walk's model came from: the command line, the default's layer (the
/// config's `default_model` is the project's), or a backup's.
pub(super) fn candidate_source(candidate: Candidate<'_>) -> PolicySource {
    match candidate {
        Candidate::Unset => PolicySource::Unset,
        Candidate::Asked(_) => PolicySource::Cli,
        Candidate::Inherited(_) => PolicySource::Inherited,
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
pub(super) fn resolve_candidate(
    candidate: Candidate<'_>,
    literal_model: bool,
    aliases: &IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Result<ResolvedModel, MarsError> {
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
    let named = name_model(token, aliases, &cache.models).ok()?;
    (!named.unresolved).then_some(named.id)
}

pub(super) fn resolve_model_token(
    model_token: String,
    model_source: PolicySource,
    aliases: &IndexMap<String, ModelAlias>,
    cache: &ModelsCache,
) -> Result<ResolvedModel, MarsError> {
    let named = name_model(&model_token, aliases, &cache.models)
        .map_err(|message| MarsError::Config(ConfigError::Invalid { message }))?;
    let warnings = named.unresolved.then(|| {
        format!("model alias `{model_token}` did not resolve from cached catalog; using token as model id")
    });
    Ok(ResolvedModel::of(
        model_token,
        model_source,
        named,
        warnings.into_iter().collect(),
    ))
}

pub(super) fn resolve_literal_model(
    model_token: String,
    model_source: PolicySource,
) -> ResolvedModel {
    let named = name_literal_model(&model_token);
    ResolvedModel::of(model_token, model_source, named, Vec::new())
}
