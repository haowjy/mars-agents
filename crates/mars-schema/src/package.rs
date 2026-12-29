//! Versioned package metadata and manifest classification.

use indexmap::IndexMap;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::keys::Floor;
use crate::skill_overlay::PackageAgentExtension;
use crate::tool_rule_map::ToolRuleMap;

/// Parse a `requires-mars` or `requires-meridian` requirement. A bare version means `>=` it
/// (`0.19.0` is `>=0.19.0`), as `mars.toml` documents both fields.
pub fn parse_requirement(raw: &str) -> Result<VersionReq, semver::Error> {
    let raw = raw.trim();
    let parts: Vec<&str> = raw.split('.').collect();
    let normalized = if (1..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
    {
        let mut parts = parts;
        while parts.len() < 3 {
            parts.push("0");
        }
        format!(">={}", parts.join("."))
    } else {
        raw.to_string()
    };
    VersionReq::parse(&normalized)
}

/// Each of `requires-mars` and `requires-meridian` that is set and is not a version requirement:
/// the key and why.
pub fn requirement_errors(package: &PackageMetadata) -> Vec<(&'static str, String)> {
    [
        ("requires-mars", "mars", package.requires_mars.as_deref()),
        (
            "requires-meridian",
            "meridian",
            package.requires_meridian.as_deref(),
        ),
    ]
    .into_iter()
    .filter_map(|(key, engine, raw)| {
        let raw = raw?;
        let error = parse_requirement(raw).err()?;
        Some((
            key,
            format!(
                "invalid {engine} version requirement `{}` in package `{}`: {error}",
                raw.trim(),
                package.name
            ),
        ))
    })
    .collect()
}

/// Whether `running` meets `requirement`. A prerelease or build of a Mars meets what its release
/// does: `0.31.0-rc.1` runs a project that asks for `0.31.0`.
pub fn requirement_matches(requirement: &VersionReq, running: &Version) -> bool {
    let mut stable = running.clone();
    stable.pre = semver::Prerelease::EMPTY;
    stable.build = semver::BuildMetadata::EMPTY;
    requirement.matches(&stable)
}

/// Whether `requirement` demands at least `floor`, so a Mars older than one floor cannot read
/// the package. A range with no lower bound (`<0.25`) does not; an unparseable one cannot say.
pub fn requirement_has_floor(requirement: Option<&str>, floor: &Version) -> bool {
    let Some(raw) = requirement else {
        return false;
    };
    let Ok(requirement) = parse_requirement(raw) else {
        return false;
    };
    requirement
        .comparators
        .iter()
        .any(|comparator| comparator_floor(comparator).is_some_and(|minimum| minimum >= *floor))
}

fn comparator_floor(comparator: &semver::Comparator) -> Option<Version> {
    use semver::Op;

    // Partial strict bounds advance to the next specified component: `>0.18`
    // means `>=0.19.0`, unlike the fully specified `>0.18.0`.
    let (major, minor, patch) = match comparator.op {
        Op::Greater if comparator.minor.is_none() => (comparator.major.checked_add(1)?, 0, 0),
        Op::Greater if comparator.patch.is_none() => {
            (comparator.major, comparator.minor?.checked_add(1)?, 0)
        }
        Op::Exact | Op::Greater | Op::GreaterEq | Op::Tilde | Op::Caret | Op::Wildcard => (
            comparator.major,
            comparator.minor.unwrap_or(0),
            comparator.patch.unwrap_or(0),
        ),
        _ => return None,
    };
    let mut version = Version::new(major, minor, patch);
    version.pre = comparator.pre.clone();
    Some(version)
}

/// `requirement` with its lower bound raised to `floor` and every other bound kept
/// (`>=0.20.0, <1.0.0` becomes `>=0.30.0, <1.0.0`), or `None` when the lower bound is not a
/// plain `>=` comparator or a bare version that can be replaced without guessing (`^0.20`, `~0.20`).
pub fn raised_requirement(requirement: &str, floor: &Floor) -> Option<String> {
    let new = floor.requirement();
    let parts: Vec<&str> = requirement.split(',').map(str::trim).collect();
    let bare = |part: &str| {
        parts.len() == 1 && parse_requirement(part).is_ok() && {
            part.chars().all(|c| c.is_ascii_digit() || c == '.')
        }
    };
    let lower = parts
        .iter()
        .position(|part| part.starts_with(">=") || bare(part))?;
    let mut raised = parts.clone();
    if parts
        .iter()
        .enumerate()
        .any(|(at, part)| at != lower && (part.starts_with(">=") || part.starts_with('>')))
    {
        return None;
    }
    raised[lower] = &new;
    Some(raised.join(", "))
}

/// The error for a `requires-mars` that does not state `floor`, naming the key that sets it and
/// the line to write. `None` when it does, or when it is not a requirement this Mars can read: a
/// broken requirement is its own error.
pub fn requires_mars_shortfall(requirement: Option<&str>, floor: &Floor) -> Option<String> {
    if let Some(raw) = requirement {
        parse_requirement(raw).ok()?;
    }
    if requirement_has_floor(requirement, &floor.since.version()) {
        return None;
    }
    let written = requirement
        .and_then(|raw| raised_requirement(raw, floor))
        .unwrap_or_else(|| floor.requirement());
    let line = format!("requires-mars = \"{written}\"");
    let stated = match requirement {
        Some(raw) => format!(
            "`requires-mars = \"{raw}\"` admits a Mars before {}",
            floor.since
        ),
        None => "`requires-mars` is not set".to_string(),
    };
    Some(format!(
        "[package] {stated}, but {} needs Mars {}: write `{line}`",
        floor.at, floor.since
    ))
}

/// Package metadata carried by `mars.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PackageMetadata {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<u64>,
    #[serde(
        default,
        rename = "uses-providers",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub uses_providers: Vec<String>,
    #[serde(
        default,
        rename = "requires-mars",
        skip_serializing_if = "Option::is_none"
    )]
    pub requires_mars: Option<String>,
    #[serde(
        default,
        rename = "requires-meridian",
        skip_serializing_if = "Option::is_none"
    )]
    pub requires_meridian: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<PackagePrimary>,
    /// `primary-agent`, the deprecated spelling of `[package.primary] agent`. Read
    /// [`PackageMetadata::primary_agent`] instead.
    #[serde(
        default,
        rename = "primary-agent",
        skip_serializing_if = "Option::is_none"
    )]
    pub legacy_primary_agent: Option<String>,
    /// Rules that act as if each entry were written in the `tools:` map of every agent this
    /// package ships; a key the profile already has keeps the profile's action.
    #[serde(default, skip_serializing_if = "ToolRuleMap::is_empty")]
    pub tools: ToolRuleMap,
    /// `[package.agents.<name>]`: what the package adds to an Agent, by the name the package's own
    /// Agents would call it.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub agents: IndexMap<String, PackageAgentExtension>,
}

/// `[package.primary]`, in the shape of `[primary]` in Meridian's `meridian.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagePrimary {
    /// The agent of this package that a program starts by default, by the name the package ships
    /// it under. Mars reports it (`mars list --json`) and starts nothing itself.
    pub agent: String,
}

impl PackageMetadata {
    /// The agent the package names as the default, in either spelling.
    pub fn primary_agent(&self) -> Option<&str> {
        (self.primary.as_ref())
            .map(|primary| primary.agent.as_str())
            .or(self.legacy_primary_agent.as_deref())
    }
}

/// The schema dispatch result for a package root's optional `mars.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestClassification {
    Schema1,
    SchemaNewer {
        schema: u64,
    },
    /// A `[package]` with no `schema`: a package written before schema 1.
    NoSchema,
    /// A `mars.toml` with no `[package]`: a consumer project's configuration, which makes the
    /// directory a project and not a package.
    ConsumerConfig,
    Invalid {
        message: String,
    },
    NoManifest,
}

/// Classify manifest bytes before any package content is lifted or discovered.
pub fn classify_manifest(bytes: Option<&[u8]>) -> ManifestClassification {
    let Some(bytes) = bytes else {
        return ManifestClassification::NoManifest;
    };
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            return ManifestClassification::Invalid {
                message: format!("mars.toml is not UTF-8: {error}"),
            };
        }
    };
    let manifest: toml::Value = match toml::from_str(text) {
        Ok(manifest) => manifest,
        Err(error) => {
            return ManifestClassification::Invalid {
                message: format!("failed to parse mars.toml: {error}"),
            };
        }
    };
    let Some(package) = manifest.get("package") else {
        return ManifestClassification::ConsumerConfig;
    };
    let Some(package) = package.as_table() else {
        return ManifestClassification::Invalid {
            message: "mars.toml at a package root must contain [package]".to_string(),
        };
    };
    let Some(schema) = package.get("schema") else {
        return ManifestClassification::NoSchema;
    };
    let Some(schema) = schema
        .as_integer()
        .and_then(|value| u64::try_from(value).ok())
    else {
        return ManifestClassification::Invalid {
            message: "[package] schema must be a positive integer".to_string(),
        };
    };
    match schema {
        0 => ManifestClassification::Invalid {
            message: "[package] schema must be a positive integer".to_string(),
        },
        1 => ManifestClassification::Schema1,
        schema => ManifestClassification::SchemaNewer { schema },
    }
}
