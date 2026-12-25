//! `mars outdated` — show available updates without applying.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use indexmap::IndexMap;

use mars_schema::resolve::{Need, Tag, sort_tags};
use serde::Serialize;

use crate::config::EffectiveConfig;
use crate::error::MarsError;
use crate::lock::LockFile;
use crate::resolve::{ResolveMode, ResolveOptions, SourceProvider};
use crate::types::{SourceName, SourceUrl};

use super::output;
use super::progress::TerminalProgress;
use crate::progress::{ProgressSink, SharedProgress};

/// Arguments for `mars outdated`.
#[derive(Debug, clap::Args)]
pub struct OutdatedArgs {}

/// One row in the outdated report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct OutdatedEntry {
    source: String,
    /// Required by another dependency, not named in `mars.toml`.
    transitive: bool,
    locked: String,
    constraint: String,
    updateable: String,
    latest: String,
}

/// Keeps the tags the resolver chose from. A lookup started early and never asked for is not one:
/// LATEST must not name a version of a repository the graph does not take by version.
struct TagCachingProvider<'a> {
    inner: &'a dyn SourceProvider,
    tags: Mutex<BTreeMap<String, Vec<Tag>>>,
}

impl<'a> TagCachingProvider<'a> {
    fn new(inner: &'a dyn SourceProvider) -> Self {
        Self {
            inner,
            tags: Mutex::new(BTreeMap::new()),
        }
    }

    fn cached_tags(&self, url: &SourceUrl) -> Option<Vec<Tag>> {
        self.tags
            .lock()
            .expect("tag cache mutex poisoned")
            .get(url.as_ref())
            .cloned()
    }
}

impl SourceProvider for TagCachingProvider<'_> {
    fn start_early(&self, lookups: &[Need]) {
        self.inner.start_early(lookups);
    }

    fn stop_early(&self) {
        self.inner.stop_early();
    }

    fn list_tags(&self, url: &SourceUrl) -> Result<Vec<Tag>, MarsError> {
        let tags = self.inner.list_tags(url)?;
        self.tags
            .lock()
            .expect("tag cache mutex poisoned")
            .insert(url.as_ref().to_string(), tags.clone());
        Ok(tags)
    }

    fn resolve_ref(&self, url: &SourceUrl, reference: &str) -> Result<String, MarsError> {
        self.inner.resolve_ref(url, reference)
    }

    fn cached_content(&self, url: &SourceUrl, commit: &str) -> Option<PathBuf> {
        self.inner.cached_content(url, commit)
    }

    fn fetch_content(
        &self,
        url: &SourceUrl,
        commit: &str,
        tag: Option<&str>,
    ) -> Result<PathBuf, MarsError> {
        self.inner.fetch_content(url, commit, tag)
    }

    fn fetch_path(&self, path: &Path, source_name: &str) -> Result<PathBuf, MarsError> {
        self.inner.fetch_path(path, source_name)
    }
}

pub fn run(_args: &OutdatedArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let lock = crate::lock::load(&ctx.layout)?;
    let config = crate::config::load(&ctx.layout)?;
    let local = crate::config::load_local(&ctx.layout)?;
    let user = crate::config::load_user_config()?;
    let source_overrides = local.source_overrides(ctx.layout.root());
    let (effective, _) = crate::config::merge_with_root(config, local, &user, ctx.layout.root())?;
    let cache = crate::source::GlobalCache::new()?;
    let provider = crate::resolve::RealSourceProvider::new(&cache, ctx.layout.root());

    let progress = TerminalProgress::new(json);
    let (entries, warnings) = collect_outdated_entries(
        &effective,
        &lock,
        source_overrides,
        &provider,
        Some(progress.shared()),
    )?;
    progress.clear();
    for warning in warnings {
        output::warn("outdated-unchecked", warning);
    }

    if json {
        output::print_json(&entries);
    } else {
        print_outdated_table(&entries);
    }

    Ok(0)
}

fn collect_outdated_entries(
    effective: &EffectiveConfig,
    lock: &LockFile,
    source_overrides: IndexMap<SourceName, PathBuf>,
    provider: &dyn SourceProvider,
    progress: Option<SharedProgress>,
) -> Result<(Vec<OutdatedEntry>, Vec<String>), MarsError> {
    let overridden: Vec<_> = source_overrides.keys().cloned().collect();
    let caching_provider = TagCachingProvider::new(provider);
    let options = ResolveOptions {
        mode: ResolveMode::Upgrade {
            targets: HashSet::new(),
            bump_direct_constraints: false,
        },
        progress,
        ..ResolveOptions::default()
    }
    .with_source_overrides(source_overrides);
    let mut diag = crate::diagnostic::DiagnosticCollector::new();
    let graph = crate::resolve::resolve(
        effective,
        &caching_provider,
        Some(lock),
        &options,
        &mut diag,
    )?;

    let mut entries = Vec::new();
    let mut warnings = Vec::new();

    // Every dependency in the resolved graph, the ones `mars.toml` names first: the same set
    // `mars upgrade <name>` accepts.
    let names = effective
        .dependencies
        .keys()
        .chain(
            graph
                .nodes
                .keys()
                .filter(|name| !effective.dependencies.contains_key(*name)),
        )
        .filter(|name| graph.nodes.contains_key(*name));

    for name in names {
        let node = &graph.nodes[name];
        let direct = effective.dependencies.get(name);
        let transitive = direct.is_none();
        let is_overridden = overridden.contains(name);

        let mut constraint = if is_overridden {
            "-".to_string()
        } else {
            match (direct.map(|dep| &dep.spec), &node.source_id) {
                (Some(crate::config::SourceSpec::Git(git)), _) => {
                    git.version.clone().unwrap_or_else(|| "latest".to_string())
                }
                (Some(crate::config::SourceSpec::Path(_)), _) => continue,
                (None, crate::types::SourceId::Git { .. }) => transitive_constraint(
                    graph
                        .version_constraints
                        .get(name)
                        .map_or(&[], Vec::as_slice),
                ),
                (None, _) => continue,
            }
        };

        let old_lock_dep = lock.dependencies.get(name);
        let old_version = old_lock_dep.and_then(|s| s.version.as_deref());
        let old_commit = old_lock_dep.and_then(|s| s.commit.as_deref());
        let new_version = node.resolved_ref.version_tag.as_deref();
        let new_commit = node.resolved_ref.commit.as_deref();
        let same_label_commit_moved = !is_overridden
            && old_version.is_some()
            && old_version == new_version
            && old_commit != new_commit;

        let format_version = |version: Option<&str>, commit: Option<&str>| match version {
            Some(v) if same_label_commit_moved => {
                let c = commit.map_or_else(|| "-".to_string(), crate::sync::upgrades::short_commit);
                format!("{v}@{c}")
            }
            Some(v) => v.to_string(),
            None => commit
                .map(crate::sync::upgrades::short_commit)
                .unwrap_or_else(|| "-".to_string()),
        };

        let locked = format_version(old_version, old_commit);

        if is_overridden {
            warnings.push(format!(
                "`{name}` is overridden by mars.local.toml; its versions are not checked"
            ));
            entries.push(OutdatedEntry {
                source: name.to_string(),
                transitive,
                locked,
                constraint,
                updateable: "?".to_string(),
                latest: "?".to_string(),
            });
            continue;
        }

        let updateable = format_version(new_version, new_commit);

        let latest = match node
            .fetch_url
            .as_ref()
            .and_then(|url| caching_provider.cached_tags(url))
        {
            Some(tags) => {
                let sorted = sort_tags(tags);
                if let Some(newest) = sorted.last() {
                    if same_label_commit_moved && new_version == Some(newest.tag.as_str()) {
                        updateable.clone()
                    } else {
                        newest.tag.clone()
                    }
                } else {
                    if constraint == "latest" {
                        constraint = "HEAD".to_string();
                    }
                    updateable.clone()
                }
            }
            None => updateable.clone(),
        };

        entries.push(OutdatedEntry {
            source: name.to_string(),
            transitive,
            locked,
            constraint,
            updateable,
            latest,
        });
    }

    Ok((entries, warnings))
}

/// What the packages that require `name` ask of its version: the ranges and pins, or `latest`.
fn transitive_constraint(constraints: &[(String, mars_schema::version::Constraint)]) -> String {
    let mut seen = HashSet::new();
    let asked: Vec<String> = constraints
        .iter()
        .filter(|(_, constraint)| !matches!(constraint, mars_schema::version::Constraint::Latest))
        .map(|(_, constraint)| constraint.to_string())
        .filter(|clause| seen.insert(clause.clone()))
        .collect();
    if asked.is_empty() {
        "latest".to_string()
    } else {
        asked.join(", ")
    }
}

fn print_outdated_table(entries: &[OutdatedEntry]) {
    if entries.is_empty() {
        output::print_info("no git dependencies to check");
        return;
    }

    let labels: Vec<String> = entries.iter().map(source_label).collect();
    let name_w = labels.iter().map(String::len).max().unwrap_or(6).max(6);
    let locked_w = entries
        .iter()
        .map(|e| e.locked.len())
        .max()
        .unwrap_or(6)
        .max(6);
    let constraint_w = entries
        .iter()
        .map(|e| e.constraint.len())
        .max()
        .unwrap_or(10)
        .max(10);
    let update_w = entries
        .iter()
        .map(|e| e.updateable.len())
        .max()
        .unwrap_or(10)
        .max(10);

    println!(
        "{:<name_w$}  {:<locked_w$}  {:<constraint_w$}  {:<update_w$}  LATEST",
        "SOURCE", "LOCKED", "CONSTRAINT", "UPDATEABLE"
    );

    for (entry, label) in entries.iter().zip(&labels) {
        println!(
            "{label:<name_w$}  {:<locked_w$}  {:<constraint_w$}  {:<update_w$}  {}",
            entry.locked, entry.constraint, entry.updateable, entry.latest
        );
    }
}

fn source_label(entry: &OutdatedEntry) -> String {
    if entry.transitive {
        format!("{} (transitive)", entry.source)
    } else {
        entry.source.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{EffectiveDependency, GitSpec, SourceSpec};
    use crate::lock::LockedDependency;
    use crate::types::SourceId;
    use indexmap::IndexMap;
    use mars_schema::filter::FilterMode;
    use mars_schema::names::RenameMap;
    use std::collections::HashMap;
    use tempfile::TempDir;

    struct FakeProvider {
        tags: HashMap<String, Vec<Tag>>,
        refs: HashMap<(String, String), String>,
        trees: HashMap<(String, String), PathBuf>,
    }

    impl SourceProvider for FakeProvider {
        fn list_tags(&self, url: &SourceUrl) -> Result<Vec<Tag>, MarsError> {
            Ok(self.tags.get(url.as_ref()).cloned().unwrap_or_default())
        }

        fn resolve_ref(&self, url: &SourceUrl, reference: &str) -> Result<String, MarsError> {
            Ok(self
                .refs
                .get(&(url.as_ref().to_string(), reference.to_string()))
                .cloned()
                .unwrap_or_else(|| format!("ref:{reference}")))
        }

        fn cached_content(&self, _url: &SourceUrl, _commit: &str) -> Option<PathBuf> {
            None
        }

        fn fetch_content(
            &self,
            url: &SourceUrl,
            commit: &str,
            _tag: Option<&str>,
        ) -> Result<PathBuf, MarsError> {
            Ok(self
                .trees
                .get(&(url.as_ref().to_string(), commit.to_string()))
                .cloned()
                .expect("fake tree registered"))
        }

        fn fetch_path(&self, path: &Path, _source_name: &str) -> Result<PathBuf, MarsError> {
            Ok(path.to_path_buf())
        }
    }

    #[test]
    fn outdated_resolves_with_upgrade_mode_for_direct_and_transitive_deps() {
        let dir = TempDir::new().unwrap();
        let app_dir = dir.path().join("app");
        let lib_dir = dir.path().join("lib");
        std::fs::create_dir_all(app_dir.join("agents")).unwrap();
        std::fs::create_dir_all(lib_dir.join("agents")).unwrap();
        std::fs::write(
            app_dir.join("mars.toml"),
            "[package]\nname = \"app\"\nversion = \"1.2.0\"\nschema = 1\n\n[dependencies.lib]\nurl = \"https://example.com/lib\"\nversion = \"^1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            app_dir.join("agents/app.md"),
            "---\nname: app\n---\n# App\n",
        )
        .unwrap();
        std::fs::write(
            lib_dir.join("agents/lib.md"),
            "---\nname: lib\n---\n# Lib\n",
        )
        .unwrap();

        let app_url = "https://example.com/app";
        let lib_url = "https://example.com/lib";
        let mut provider = FakeProvider {
            tags: HashMap::new(),
            refs: HashMap::new(),
            trees: HashMap::new(),
        };
        provider.tags.insert(
            app_url.to_string(),
            vec![
                Tag {
                    tag: "v1.0.0".to_string(),
                    commit: "app-100".to_string(),
                },
                Tag {
                    tag: "v1.2.0".to_string(),
                    commit: "app-120".to_string(),
                },
                Tag {
                    tag: "v2.0.0".to_string(),
                    commit: "app-200".to_string(),
                },
            ],
        );
        provider.tags.insert(
            lib_url.to_string(),
            vec![
                Tag {
                    tag: "v1.0.0".to_string(),
                    commit: "lib-100".to_string(),
                },
                Tag {
                    tag: "v1.1.0".to_string(),
                    commit: "lib-110".to_string(),
                },
                Tag {
                    tag: "v2.0.0".to_string(),
                    commit: "lib-200".to_string(),
                },
            ],
        );
        provider
            .trees
            .insert((app_url.to_string(), "app-120".to_string()), app_dir);
        provider
            .trees
            .insert((lib_url.to_string(), "lib-110".to_string()), lib_dir);

        let mut dependencies = IndexMap::new();
        let app_spec = SourceSpec::Git(GitSpec {
            url: SourceUrl::from(app_url),
            version: Some("^1.0".to_string()),
        });
        let app_id = SourceId::Git {
            url: SourceUrl::from(app_url),
            subpath: None,
            plugin: None,
        };
        dependencies.insert(
            SourceName::from("app"),
            EffectiveDependency {
                declared_source_id: app_id.clone(),
                source_id: app_id,
                spec: app_spec,
                subpath: None,
                filter: FilterMode::All,
                rename: RenameMap::new(),
                dialect: None,
                items_only: false,
            },
        );
        let effective = EffectiveConfig {
            dependencies,
            project: Default::default(),
        };

        let mut lock = LockFile::empty();
        lock.dependencies.insert(
            SourceName::from("app"),
            LockedDependency {
                url: Some(app_url.to_string()),
                path: None,
                subpath: None,
                plugin: None,
                version: Some("v1.0.0".to_string()),
                commit: Some("app-100".to_string()),
                content: None,
                exclude: Vec::new(),
            },
        );
        lock.dependencies.insert(
            SourceName::from("lib"),
            LockedDependency {
                url: Some(lib_url.to_string()),
                path: None,
                subpath: None,
                plugin: None,
                version: Some("v1.0.0".to_string()),
                commit: Some("lib-100".to_string()),
                content: None,
                exclude: Vec::new(),
            },
        );

        let (entries, warnings) =
            collect_outdated_entries(&effective, &lock, IndexMap::new(), &provider, None).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            entries,
            vec![
                OutdatedEntry {
                    source: "app".to_string(),
                    transitive: false,
                    locked: "v1.0.0".to_string(),
                    constraint: "^1.0".to_string(),
                    updateable: "v1.2.0".to_string(),
                    latest: "v2.0.0".to_string(),
                },
                OutdatedEntry {
                    source: "lib".to_string(),
                    transitive: true,
                    locked: "v1.0.0".to_string(),
                    constraint: "^1.0".to_string(),
                    updateable: "v1.1.0".to_string(),
                    latest: "v2.0.0".to_string(),
                },
            ]
        );
    }

    #[test]
    fn outdated_detects_commit_advance_for_ref_pinned_dependency() {
        let dir = TempDir::new().unwrap();
        let moved_dir = dir.path().join("moved");
        let steady_dir = dir.path().join("steady");
        std::fs::create_dir_all(moved_dir.join("agents")).unwrap();
        std::fs::create_dir_all(steady_dir.join("agents")).unwrap();
        std::fs::write(
            moved_dir.join("agents/moved.md"),
            "---\nname: moved\n---\n# Moved\n",
        )
        .unwrap();
        std::fs::write(
            steady_dir.join("agents/steady.md"),
            "---\nname: steady\n---\n# Steady\n",
        )
        .unwrap();

        let moved_url = "https://example.com/moved";
        let steady_url = "https://example.com/steady";
        let old_sha = "111111111111aaaa111111111111aaaa11111111";
        let new_sha = "222222222222bbbb222222222222bbbb22222222";
        let steady_sha = "333333333333cccc333333333333cccc33333333";

        let mut provider = FakeProvider {
            tags: HashMap::new(),
            refs: HashMap::new(),
            trees: HashMap::new(),
        };
        provider.refs.insert(
            (moved_url.to_string(), "main".to_string()),
            new_sha.to_string(),
        );
        provider.refs.insert(
            (steady_url.to_string(), "main".to_string()),
            steady_sha.to_string(),
        );
        provider
            .trees
            .insert((moved_url.to_string(), new_sha.to_string()), moved_dir);
        provider
            .trees
            .insert((steady_url.to_string(), steady_sha.to_string()), steady_dir);

        let mut dependencies = IndexMap::new();
        for (name, url) in [("moved", moved_url), ("steady", steady_url)] {
            let id = SourceId::Git {
                url: SourceUrl::from(url),
                subpath: None,
                plugin: None,
            };
            dependencies.insert(
                SourceName::from(name),
                EffectiveDependency {
                    declared_source_id: id.clone(),
                    source_id: id,
                    spec: SourceSpec::Git(GitSpec {
                        url: SourceUrl::from(url),
                        version: Some("main".to_string()),
                    }),
                    subpath: None,
                    filter: FilterMode::All,
                    rename: RenameMap::new(),
                    dialect: None,
                    items_only: false,
                },
            );
        }
        let effective = EffectiveConfig {
            dependencies,
            project: Default::default(),
        };

        let mut lock = LockFile::empty();
        lock.dependencies.insert(
            SourceName::from("moved"),
            LockedDependency {
                url: Some(moved_url.to_string()),
                path: None,
                subpath: None,
                plugin: None,
                version: Some("main".to_string()),
                commit: Some(old_sha.to_string()),
                content: None,
                exclude: Vec::new(),
            },
        );
        lock.dependencies.insert(
            SourceName::from("steady"),
            LockedDependency {
                url: Some(steady_url.to_string()),
                path: None,
                subpath: None,
                plugin: None,
                version: Some("main".to_string()),
                commit: Some(steady_sha.to_string()),
                content: None,
                exclude: Vec::new(),
            },
        );

        let (entries, warnings) =
            collect_outdated_entries(&effective, &lock, IndexMap::new(), &provider, None).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            entries,
            vec![
                OutdatedEntry {
                    source: "moved".to_string(),
                    transitive: false,
                    locked: "main@111111111111".to_string(),
                    constraint: "main".to_string(),
                    updateable: "main@222222222222".to_string(),
                    latest: "main@222222222222".to_string(),
                },
                OutdatedEntry {
                    source: "steady".to_string(),
                    transitive: false,
                    locked: "main".to_string(),
                    constraint: "main".to_string(),
                    updateable: "main".to_string(),
                    latest: "main".to_string(),
                },
            ]
        );
    }

    #[test]
    fn transitive_constraint_deduplicates_preserving_first_seen_order() {
        use mars_schema::version::parse_constraint;

        let shared = parse_constraint(Some(">=0.32.0, <0.33.0"));
        let newer = parse_constraint(Some(">=0.32.1"));
        let latest = parse_constraint(None);

        let repeated = vec![
            ("pkg-a".to_string(), shared.clone()),
            ("pkg-b".to_string(), shared.clone()),
            ("pkg-c".to_string(), shared.clone()),
        ];
        assert_eq!(transitive_constraint(&repeated), ">=0.32.0, <0.33.0");

        let mixed = vec![
            ("pkg-a".to_string(), latest.clone()),
            ("pkg-b".to_string(), shared.clone()),
            ("pkg-c".to_string(), newer.clone()),
            ("pkg-d".to_string(), shared),
            ("pkg-e".to_string(), newer),
        ];
        assert_eq!(transitive_constraint(&mixed), ">=0.32.0, <0.33.0, >=0.32.1");

        assert_eq!(
            transitive_constraint(&[("pkg-a".to_string(), latest)]),
            "latest"
        );
        assert_eq!(transitive_constraint(&[]), "latest");
    }
}
