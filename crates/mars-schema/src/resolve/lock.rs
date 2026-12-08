use serde::{Deserialize, Serialize};

use crate::claude::manifest::PluginSource;
use crate::inspect::PluginHint;
use crate::names::SourceSubpath;

/// One `[dependencies.<name>]` row of `mars.lock`: where a dependency came from and the commit it
/// was resolved to. The serialized form is the lock file's, so a field is added only with a
/// default and never reordered.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LockedDependency {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpath: Option<SourceSubpath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The marketplace plugin installed from this source. `url`, `version` and `commit` above
    /// are then the marketplace's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// Where `plugin`'s files came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<LockedContent>,
    /// The items a host's bundle is installed without (`--exclude-provided`), by slug or path.
    /// Only a `_provided-<host>` row in `.mars/machine.lock` has any; a plain sync replays them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<crate::names::ItemName>,
}

/// The tree a marketplace plugin was read from. A plugin in the marketplace's own repository
/// repeats the marketplace's `url` and `commit` with its path as `subpath`; with a marketplace
/// at a local path, a local plugin has only its `subpath`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LockedContent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpath: Option<SourceSubpath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// A plugin rooted at its content tree. Installation needs the listing entry; replaying the
/// graph of a kept plugin only needs the content location.
#[derive(Debug, Clone)]
pub enum PluginRoot {
    Listed {
        hint: Box<PluginHint>,
        content: LockedContent,
        /// If not named, the dependency's marketplace lists only this plugin.
        named: bool,
    },
    Kept {
        name: String,
        content: LockedContent,
    },
}

impl PluginRoot {
    pub fn name(&self) -> &str {
        match self {
            Self::Listed { hint, .. } => &hint.entry.name,
            Self::Kept { name, .. } => name,
        }
    }

    /// Only record a name the dependency asked for, not an implicit single plugin.
    pub fn locked_name(&self) -> Option<&str> {
        (!matches!(self, Self::Listed { named: false, .. })).then(|| self.name())
    }

    /// An implicit single plugin in the marketplace's own tree needs no separate content row.
    pub fn locked_content(&self) -> Option<&LockedContent> {
        match self {
            Self::Listed {
                hint,
                content,
                named,
            } => (*named || matches!(hint.entry.source, PluginSource::Remote { .. }))
                .then_some(content),
            Self::Kept { content, .. } => Some(content),
        }
    }
}
