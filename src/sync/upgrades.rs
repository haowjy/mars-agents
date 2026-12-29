//! Version step summaries for sync reports.

use crate::config::EffectiveConfig;
use crate::lock::LockFile;
use crate::resolve::ResolvedGraph;
use crate::types::SourceName;

/// A dependency whose version differs from the one the lock had (a move). `from` and `to` are a
/// tag, or a short commit for a dependency with no tag.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VersionStep {
    pub name: SourceName,
    pub from: String,
    pub to: String,
    /// Required by another dependency and not named in `mars.toml`.
    pub transitive: bool,
    /// In a dry run: `mars sync` would keep the locked version, so the move is the user's choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional: Option<bool>,
}

impl VersionStep {
    pub fn describe(&self) -> String {
        let marker = if self.transitive { " (transitive)" } else { "" };
        format!("{} {} → {}{marker}", self.name, self.from, self.to)
    }
}

pub(crate) fn short_commit(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// The dependencies this run resolved to a different commit than `old_lock` had. A move that
/// keeps its version label (a branch that advanced, a tag pointed at a new commit) is labelled
/// with both commits, so the two sides differ.
pub(crate) fn moved_dependencies(
    old_lock: &LockFile,
    graph: &ResolvedGraph,
    effective: &EffectiveConfig,
) -> Vec<VersionStep> {
    graph
        .nodes
        .values()
        .filter_map(|node| {
            let old = old_lock.dependency(node.source_name.as_str())?;
            let new_commit = node.resolved_ref.commit.as_ref().map(AsRef::as_ref)?;
            let old_commit = old.commit.as_deref();
            if old_commit == Some(new_commit) {
                return None;
            }
            let old_version = old.version.as_deref();
            let new_version = node.resolved_ref.version_tag.as_deref();
            let label = |version: Option<&str>, commit: Option<&str>| {
                let commit = commit.map_or_else(|| "-".to_string(), short_commit);
                match version {
                    Some(version) if old_version == new_version => format!("{version}@{commit}"),
                    Some(version) => version.to_string(),
                    None => commit,
                }
            };
            Some(VersionStep {
                name: node.source_name.clone(),
                from: label(old_version, old_commit),
                to: label(new_version, Some(new_commit)),
                transitive: !effective.dependencies.contains_key(&node.source_name),
                optional: None,
            })
        })
        .collect()
}
