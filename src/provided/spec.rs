//! The `--provided-root` spec: `<provider>@<version>=<directory>`, and the `--exclude-provided`
//! names that go with a bundle.

use std::collections::BTreeSet;
use std::path::PathBuf;

use mars_schema::names::ItemName;

use crate::error::MarsError;

/// One provider's bundle, as the host names it on the command line.
#[derive(Debug)]
pub(crate) struct ProvideSpec {
    /// The provider's own namespace, separate from dependency keys.
    pub provider: String,
    /// Opaque: recorded for display and change detection, never parsed or compared as semver.
    pub version: String,
    /// The directory holding `skills/`.
    pub package_dir: PathBuf,
}

impl ProvideSpec {
    pub(crate) fn parse(raw: &str) -> Result<Self, MarsError> {
        let invalid = |message: String| MarsError::InvalidRequest {
            message: format!(
                "provided-spec-invalid: `{raw}` is not a provide spec ({message}); expected `<provider>@<version>=<directory>`"
            ),
        };
        let Some((provider_version, package_dir)) = raw.split_once('=') else {
            return Err(invalid("it has no `=`".to_string()));
        };
        let Some((provider, version)) = provider_version.split_once('@') else {
            return Err(invalid(
                "the provider and version are not separated by `@`".to_string(),
            ));
        };
        if !mars_schema::provider::is_provider_name(provider) {
            return Err(invalid(format!(
                "provider `{provider}` must match `[a-z0-9][a-z0-9-]*`"
            )));
        }
        if version.is_empty() {
            return Err(invalid("the version is empty".to_string()));
        }
        if package_dir.is_empty() {
            return Err(invalid("the directory is empty".to_string()));
        }
        Ok(ProvideSpec {
            provider: provider.to_string(),
            version: version.to_string(),
            package_dir: PathBuf::from(package_dir),
        })
    }
}

/// `--exclude-provided`'s values as one canonical list: paths written with `/` (a Windows host may
/// spell them `\`), sorted and without repeats, so neither spelling nor order changes the lock.
/// Sync, lookup and `HostSkills` all read this list, by the rule
/// `mars_schema::selection::excludes` applies: an entry names a bundle item by slug (`explorer`)
/// or by path (`agents/explorer.md`, `skills/<name>`), an MCP server only by path
/// (`mcp/<directory>`).
pub(crate) fn excluded_items(values: &[String]) -> Result<Vec<ItemName>, MarsError> {
    if values.iter().any(|value| value.trim().is_empty()) {
        return Err(crate::error::ConfigError::Invalid {
            message: "--exclude-provided needs an item name or path".to_string(),
        }
        .into());
    }
    let names: BTreeSet<ItemName> = values
        .iter()
        .map(|value| ItemName::from(crate::resolve::slashed(value)))
        .collect();
    Ok(names.into_iter().collect())
}
