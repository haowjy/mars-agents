//! Which version of one source: the lock replay rules and the ladder of attempts (pin, lock,
//! tags, default branch), each an ordered fallback that warns instead of failing, except under
//! `--frozen`, where every fallback is an error.

use std::collections::HashSet;

use semver::Version;

use super::package::{Flow, Pending, Run, Scope, Stop};
use super::{
    Dependency, Failure, Level, LockedDependency, Mode, Need, Origin, PluginRoot, Ref, Requester,
    Rooted, SourceId, Spec,
};
use crate::git_url::{canonicalize_git_url, with_default_scheme};
use crate::version::{
    Constraint, SelectError, SelectionPolicy, allows, keeps_lock, parse_tag, select, settle,
};

/// How a source's version is decided: the choice among tags, or `--frozen`, which replays the
/// lock exactly and is the resolver's own rule, not a way of choosing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VersionMode {
    Choose(SelectionPolicy),
    Frozen,
}

impl Mode {
    pub(super) fn version_mode(&self, name: &str) -> VersionMode {
        match self {
            Self::Frozen => VersionMode::Frozen,
            Self::Upgrade { targets } if targets.is_empty() || targets.contains(name) => {
                VersionMode::Choose(SelectionPolicy::LatestOnly)
            }
            Self::Sync | Self::Upgrade { .. } => {
                VersionMode::Choose(SelectionPolicy::PreferLockThenLatest)
            }
        }
    }
}

/// A selection can fail as a conflict, which the caller may report as the engine exclusions that
/// caused it.
pub(super) enum SingleError {
    Conflict(Box<Failure>),
    Stop(Stop),
}

impl From<Stop> for SingleError {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

impl SingleError {
    pub(super) fn stop(self, run: &mut Run<'_>) -> Stop {
        match self {
            Self::Stop(stop) => stop,
            Self::Conflict(failure) => match run.fail::<()>(*failure) {
                Err(stop) => stop,
                Ok(()) => unreachable!("a failure always leaves the branch"),
            },
        }
    }
}

type Single<T> = Result<T, SingleError>;

pub(super) struct Selected {
    pub reference: Ref,
    pub kept_plugin: Option<(Rooted, PluginRoot)>,
}

impl From<Ref> for Selected {
    fn from(reference: Ref) -> Self {
        Self {
            reference,
            kept_plugin: None,
        }
    }
}

/// The path a package's files are read at: a plugin reads the whole repository (the marketplace's
/// root manifest, sentinel and local plugin folders), anything else its own folder.
fn read_path(dep: &Dependency) -> Option<&str> {
    if dep.plugin.is_some() {
        None
    } else {
        dep.subpath.as_ref().map(|subpath| subpath.as_str())
    }
}

impl<'a> Run<'a> {
    pub(super) fn resolve_single_source(&mut self, pending: &Pending<'_>) -> Single<Selected> {
        let dep = pending.dep;
        let mode = self.req.mode.version_mode(&dep.name);
        match &dep.spec {
            Spec::Path(path) => {
                let (canonical, _) = self.path_source(dep, path, None, dep.declared_in.as_ref())?;
                Ok(Ref {
                    version: None,
                    tag: None,
                    commit: None,
                    origin: Origin::Path { dir: canonical },
                }
                .into())
            }
            Spec::Git { url, .. } => {
                // Upgrade targets intentionally ignore lock replay.
                let locked = match mode {
                    VersionMode::Choose(SelectionPolicy::LatestOnly) => None,
                    _ => self.locked_for(pending, mode)?,
                };
                self.resolve_git_source(pending, url, locked, mode)
            }
        }
    }

    pub(super) fn locked_for(
        &mut self,
        pending: &Pending<'_>,
        mode: VersionMode,
    ) -> Single<Option<&'a LockedDependency>> {
        let req = self.req;
        let Some(locked) = req.locked.get(&pending.dep.name) else {
            return Ok(None);
        };
        if locked_matches(locked, pending.id) {
            return Ok(Some(locked));
        }
        let locked_identity = identity_string(locked);
        let expected = pending.id.to_string();
        if mode == VersionMode::Frozen {
            return Err(self
                .fail::<()>(Failure::Frozen {
                    message: format!(
                        "--frozen lock entry for source `{}` does not match current source identity (lock: {locked_identity}, current: {expected})",
                        pending.dep.name
                    ),
                })
                .unwrap_err()
                .into());
        }
        self.note(
            Level::Warning,
            "stale-lock-source-identity",
            format!(
                "ignoring stale lock entry for `{}`: lock identity {locked_identity} does not match current identity {expected}",
                pending.dep.name
            ),
            false,
        );
        Ok(None)
    }

    /// What this machine took before in place of the locked row ([`super::Request::stand_ins`]).
    pub(super) fn stand_in(&self, pending: &Pending<'_>) -> Option<&'a LockedDependency> {
        let req = self.req;
        req.stand_ins
            .get(&pending.dep.name)
            .filter(|row| locked_matches(row, pending.id))
    }

    /// Whether a locked commit that is gone stops the run, instead of resolving again.
    pub(super) fn keeps_locked_commits(&self, mode: VersionMode) -> bool {
        mode == VersionMode::Frozen || self.req.for_everyone
    }

    fn frozen<T>(&mut self, message: String) -> Single<T> {
        Err(self
            .fail::<T>(Failure::Frozen { message })
            .err()
            .expect("fail never returns a value")
            .into())
    }

    /// The commit's files, or `None` when the repository does not have it.
    fn fetch_commit(&mut self, dep: &Dependency, url: &str, commit: &str) -> Flow<Option<()>> {
        Ok(self.tree(url, commit, read_path(dep))?.map(|_| ()))
    }

    fn unreachable<T>(&mut self, dep: &Dependency, url: &str, commit: &str) -> Flow<T> {
        let package = self.current_package();
        self.fail(Failure::Unavailable {
            package,
            need: Need::Tree {
                url: url.to_string(),
                commit: commit.to_string(),
                path: read_path(dep).map(str::to_string),
            },
            reason: "the commit does not exist".to_string(),
        })
    }

    /// A commit known to exist, fetched as `commit` of `url`.
    fn at_commit(&mut self, dep: &Dependency, url: &str, commit: &str) -> Flow<Ref> {
        if self.fetch_commit(dep, url, commit)?.is_none() {
            return self.unreachable(dep, url, commit);
        }
        Ok(git_ref(url, commit))
    }

    fn fetch_ref(&mut self, dep: &Dependency, url: &str, name: &str) -> Flow<Ref> {
        let commit = self.reference(url, name)?;
        self.at_commit(dep, url, &commit)
    }

    /// The lock row names a commit the remote lacks: say so, and resolve from the tags.
    fn locked_unreachable(&mut self, url: &str, commit: &str) {
        self.note(
            Level::Warning,
            "locked-commit-unreachable",
            format!(
                "locked commit {commit} for {url} is unreachable; re-resolving from current tags"
            ),
            false,
        );
    }

    /// A matching lock can answer where a kept plugin's files are without reading the listing.
    /// Only the graph API can do that: installation also needs the listing's component rules.
    fn replay(
        &mut self,
        dep: &Dependency,
        row: &LockedDependency,
        reference: Ref,
    ) -> Flow<Option<Selected>> {
        let Origin::Git { url, commit } = &reference.origin else {
            unreachable!("only git commits are replayed here");
        };
        if self.scope == Scope::Graph
            && let Some(name) = &row.plugin
            && let Some(content) = &row.content
            && let (Some(content_url), Some(content_commit)) = (&content.url, &content.commit)
        {
            let same_repo = canonicalize_git_url(url) == canonicalize_git_url(content_url);
            let content_url = if same_repo {
                url.clone()
            } else {
                with_default_scheme(content_url)
            };
            let path = content.subpath.as_ref().map(|path| path.as_str());
            if self.tree(&content_url, content_commit, path)?.is_some() {
                let rooted = Rooted {
                    checkout: Origin::Git {
                        url: content_url,
                        commit: content_commit.clone(),
                    },
                    subpath: path.map(str::to_string),
                };
                let plugin = PluginRoot::Kept {
                    name: name.clone(),
                    content: content.clone(),
                };
                return Ok(Some(Selected {
                    reference,
                    kept_plugin: Some((rooted, plugin)),
                }));
            }
            if same_repo && content_commit == commit {
                return Ok(None);
            }
            // A missing external content commit does not invalidate the marketplace pin.
            // Its listing can still resolve the plugin from its ref.
        }
        Ok(self
            .fetch_commit(dep, url, commit)?
            .map(|_| reference.into()))
    }

    fn resolve_ref_pin(
        &mut self,
        pending: &Pending<'_>,
        url: &str,
        ref_name: &str,
        locked: Option<&LockedDependency>,
        mode: VersionMode,
    ) -> Single<Selected> {
        let dep = pending.dep;
        let name = &dep.name;
        let locked_commit = locked.and_then(|source| source.commit.as_deref());
        let locked_selector = locked.and_then(|source| source.version.as_deref());
        let selector_matches_lock = locked_selector.is_some_and(|selector| selector == ref_name);
        let preferred = match mode {
            VersionMode::Choose(SelectionPolicy::LatestOnly) => None,
            VersionMode::Choose(SelectionPolicy::PreferLockThenLatest) => {
                if locked_commit.is_some() && !selector_matches_lock {
                    let selector = locked_selector.unwrap_or("<missing>");
                    self.note(
                        Level::Warning,
                        "locked-ref-selector-mismatch",
                        format!(
                            "ignoring locked commit for ref-pinned source `{name}` ({url}): lock selector `{selector}` does not match requested selector `{ref_name}`"
                        ),
                        false,
                    );
                    None
                } else {
                    locked_commit
                }
            }
            VersionMode::Frozen => {
                let Some(source) = locked else {
                    return self.frozen(format!(
                        "--frozen requires lock entry for ref-pinned source `{name}` ({url})"
                    ));
                };
                let Some(selector) = source.version.as_deref() else {
                    return self.frozen(format!(
                        "--frozen requires locked ref selector for ref-pinned source `{name}` ({url})"
                    ));
                };
                if selector != ref_name {
                    return self.frozen(format!(
                        "--frozen lock selector `{selector}` for ref-pinned source `{name}` ({url}) does not match requested selector `{ref_name}`"
                    ));
                }
                let Some(commit) = source.commit.as_deref() else {
                    return self.frozen(format!(
                        "--frozen requires locked commit for ref-pinned source `{name}` ({url})"
                    ));
                };
                Some(commit)
            }
        };

        // Ref-pinned resolutions are not semver selections, but the selector is kept as the tag
        // so lock replay can verify selector equality.
        let pinned = |resolved: Ref| Ref {
            version: None,
            tag: Some(ref_name.to_string()),
            ..resolved
        };
        let stand_in = match mode {
            VersionMode::Choose(SelectionPolicy::PreferLockThenLatest) => self
                .stand_in(pending)
                .filter(|row| row.version.as_deref() == Some(ref_name)),
            _ => None,
        }
        .and_then(|row| Some((row, row.commit.as_deref()?)));
        for (row, commit) in locked.zip(preferred).into_iter().chain(stand_in) {
            if let Some(selected) = self.replay(dep, row, pinned(git_ref(url, commit)))? {
                return Ok(selected);
            }
            if self.keeps_locked_commits(mode) {
                return Err(self.unreachable::<()>(dep, url, commit).unwrap_err().into());
            }
            self.note(
                Level::Warning,
                "locked-commit-unreachable",
                format!(
                    "locked commit {commit} for {url} is unreachable; re-resolving ref `{ref_name}`"
                ),
                false,
            );
        }
        Ok(pinned(self.fetch_ref(dep, url, ref_name)?).into())
    }

    fn resolve_untagged(
        &mut self,
        dep: &Dependency,
        url: &str,
        locked: Option<&LockedDependency>,
        locked_unreachable: bool,
        policy: SelectionPolicy,
    ) -> Single<Selected> {
        let preferred = match policy {
            SelectionPolicy::LatestOnly => None,
            SelectionPolicy::PreferLockThenLatest if locked_unreachable => None,
            SelectionPolicy::PreferLockThenLatest => locked,
        };
        if let Some(row) = preferred
            && let Some(commit) = row.commit.as_deref()
        {
            if let Some(selected) = self.replay(dep, row, git_ref(url, commit))? {
                return Ok(selected);
            }
            if self.req.for_everyone {
                return Err(self.unreachable::<()>(dep, url, commit).unwrap_err().into());
            }
            self.note(
                Level::Warning,
                "locked-commit-unreachable",
                format!("locked commit {commit} for {url} is unreachable; re-resolving from HEAD"),
                false,
            );
        }
        Ok(self.fetch_ref(dep, url, "HEAD")?.into())
    }

    fn resolve_git_source(
        &mut self,
        pending: &Pending<'_>,
        url: &str,
        locked: Option<&LockedDependency>,
        mode: VersionMode,
    ) -> Single<Selected> {
        let dep = pending.dep;
        let name = &dep.name;
        let constraints = self.constraints_of(name);
        let requests: Vec<(&str, &Constraint)> = constraints
            .iter()
            .map(|(requester, constraint)| (requester.as_str(), constraint))
            .collect();
        let conflict = |detail: String| {
            SingleError::Conflict(Box::new(Failure::Conflict {
                name: name.clone(),
                requesters: constraints
                    .iter()
                    .map(|(by, constraint)| Requester {
                        by: by.clone(),
                        constraint: constraint.to_string(),
                    })
                    .collect(),
                detail,
            }))
        };
        if let Some(reference) = settle(&requests).map_err(|error| conflict(error.to_string()))? {
            return self.resolve_ref_pin(pending, url, reference, locked, mode);
        }

        let locked_commit = locked.and_then(|source| source.commit.as_deref());
        let locked_version_raw = locked.and_then(|source| source.version.as_deref());
        let locked_version = locked_version_raw.and_then(parse_tag);
        let excluded: HashSet<Version> = self
            .exclusions
            .keys()
            .filter(|(source, _)| source == pending.id)
            .map(|(_, version)| version.clone())
            .collect();

        let policy = match mode {
            VersionMode::Choose(policy) => policy,
            VersionMode::Frozen => {
                let has_semver = requests
                    .iter()
                    .any(|(_, constraint)| matches!(constraint, Constraint::Semver(_)));
                // A lock row with a selector that is no version was written under a ref request
                // the walk has not met yet (a package that asks for itself at a ref, later): the
                // commit is replayed, and that request checks the selector when it comes.
                if locked_version.is_none() && !has_semver {
                    let Some((row, commit)) = locked.zip(locked_commit) else {
                        return self.frozen(format!(
                            "--frozen requires locked commit for unpinned source `{name}` ({url})"
                        ));
                    };
                    return self.frozen_replay(dep, row, git_ref(url, commit), url, commit);
                }
                let Some(row) = locked else {
                    return self.frozen(format!(
                        "--frozen requires lock entry for source `{name}` ({url})"
                    ));
                };
                let Some(locked_version) = locked_version else {
                    return self.frozen(format!(
                        "--frozen requires parseable locked semver version for source `{name}` ({url}); found {locked_version_raw:?}"
                    ));
                };
                let Some(commit) = locked_commit else {
                    return self.frozen(format!(
                        "--frozen requires locked commit for semver source `{name}` ({url})"
                    ));
                };
                if !allows(&requests, &locked_version, &excluded) {
                    let why = if excluded.contains(&locked_version) {
                        "its engine requirements"
                    } else {
                        "current constraints"
                    };
                    return self.frozen(format!(
                        "--frozen lock version {locked_version} for `{name}` is incompatible with {why}"
                    ));
                }
                let reference = tagged(url, commit, locked_version, locked_version_raw);
                return self.frozen_replay(dep, row, reference, url, commit);
            }
        };

        // A lock row with a commit and no version is an untagged repository's HEAD; the same
        // rule keeps it. A selector that is no version (a ref pin since dropped) is not it.
        let mut locked_unreachable = false;
        for row in locked.into_iter().chain(self.stand_in(pending)) {
            let Some(commit) = row.commit.as_deref() else {
                continue;
            };
            let raw = row.version.as_deref();
            let version = raw.and_then(parse_tag);
            if (version.is_none() && raw.is_some())
                || !keeps_lock(&requests, version.as_ref(), policy, &excluded)
            {
                continue;
            }
            let reference = match version {
                Some(version) => tagged(url, commit, version, raw),
                None => git_ref(url, commit),
            };
            match self.replay(dep, row, reference)? {
                Some(resolved) => return Ok(resolved),
                None if self.req.for_everyone => {
                    return Err(self.unreachable::<()>(dep, url, commit).unwrap_err().into());
                }
                None => {
                    self.locked_unreachable(url, commit);
                    locked_unreachable = true;
                }
            }
        }

        let available = self.tags(url)?;
        let versions: Vec<Version> = available.iter().map(|tag| tag.version.clone()).collect();
        let selected = match select(
            &versions,
            &requests,
            locked_version.as_ref(),
            policy,
            &excluded,
        ) {
            Ok(index) => index.map(|index| &available[index]),
            Err(error @ SelectError::NoSatisfying { .. }) => {
                return Err(conflict(error.to_string()));
            }
        };
        let Some(selected) = selected else {
            return self.resolve_untagged(dep, url, locked, locked_unreachable, policy);
        };
        let resolved = Ref {
            version: Some(selected.version.clone()),
            tag: Some(selected.tag.clone()),
            ..git_ref(url, &selected.commit)
        };
        let commit = selected.commit.clone();
        self.at_commit(dep, url, &commit)?;
        Ok(resolved.into())
    }

    fn frozen_replay(
        &mut self,
        dep: &Dependency,
        row: &LockedDependency,
        reference: Ref,
        url: &str,
        commit: &str,
    ) -> Single<Selected> {
        match self.replay(dep, row, reference)? {
            Some(selected) => Ok(selected),
            None => Err(self.unreachable::<()>(dep, url, commit).unwrap_err().into()),
        }
    }
}

fn tagged(url: &str, commit: &str, version: Version, raw: Option<&str>) -> Ref {
    Ref {
        tag: Some(
            raw.map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("v{version}")),
        ),
        version: Some(version),
        ..git_ref(url, commit)
    }
}

fn git_ref(url: &str, commit: &str) -> Ref {
    Ref {
        version: None,
        tag: None,
        commit: Some(commit.to_string()),
        origin: Origin::Git {
            url: url.to_string(),
            commit: commit.to_string(),
        },
    }
}

/// Whether a sync would keep `row` for an entry that asks for `id` at `constraint`: the same
/// source, at a version the entry allows. Whether its commit still exists is not asked.
pub fn row_satisfies(row: &LockedDependency, id: &SourceId, constraint: &Constraint) -> bool {
    locked_matches(row, id)
        && match (id, constraint) {
            (SourceId::Path { .. }, _) => true,
            (_, Constraint::RefPin(reference)) => row.version.as_ref() == Some(reference),
            _ => {
                let version = row.version.as_deref().and_then(parse_tag);
                (version.is_some() || row.version.is_none())
                    && keeps_lock(
                        &[("", constraint)],
                        version.as_ref(),
                        SelectionPolicy::PreferLockThenLatest,
                        &HashSet::new(),
                    )
            }
        }
}

/// Whether the lock row describes this source: the same repository (or path), subpath and
/// plugin.
pub(super) fn locked_matches(locked: &LockedDependency, id: &SourceId) -> bool {
    match id {
        SourceId::Git {
            url,
            subpath,
            plugin,
        } => {
            locked.path.is_none()
                && locked.plugin.as_ref() == plugin.as_ref()
                && locked.url.as_ref().is_some_and(|locked_url| {
                    canonicalize_git_url(locked_url) == canonicalize_git_url(url)
                })
                && locked.subpath.as_ref() == subpath.as_ref()
        }
        SourceId::Path {
            canonical,
            subpath,
            plugin,
        } => {
            locked.url.is_none()
                && locked.plugin.as_ref() == plugin.as_ref()
                && locked.subpath.as_ref() == subpath.as_ref()
                && locked
                    .path
                    .as_deref()
                    .is_some_and(|locked_path| paths_equivalent(locked_path, canonical))
        }
    }
}

/// Paths compare as written, except that a Windows separator is a `/`.
fn paths_equivalent(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.replace('\\', "/") == b.replace('\\', "/")
    } else {
        a == b
    }
}

fn identity_string(locked: &LockedDependency) -> String {
    let none = |value: &Option<crate::names::SourceSubpath>| {
        value
            .as_ref()
            .map_or("none".to_string(), |subpath| subpath.to_string())
    };
    let source = match (&locked.url, &locked.path, &locked.subpath) {
        (Some(url), None, Some(subpath)) => format!("git:{url}@{subpath}"),
        (Some(url), None, None) => format!("git:{url}"),
        (None, Some(path), Some(subpath)) => format!("path:{path}@{subpath}"),
        (None, Some(path), None) => format!("path:{path}"),
        (Some(url), Some(path), subpath) => {
            format!(
                "invalid-lock-entry(url={url}, path={path}, subpath={})",
                none(subpath)
            )
        }
        (None, None, subpath) => format!(
            "invalid-lock-entry(url=none, path=none, subpath={})",
            none(subpath)
        ),
    };
    match &locked.plugin {
        Some(plugin) => format!("{source} (plugin {plugin})"),
        None => source,
    }
}
