//! The CLI's answers to `mars_schema::resolve`: what is on disk (a path, a commit in the cache) is
//! answered as it is asked, and what needs the network is fetched in parallel batches whenever the
//! core returns [`Outcome::Needs`](mars_schema::resolve::Outcome::Needs).
//!
//! The core knows an answer failed and its reason's text; the error that failed it stays here, per
//! lookup, and [`CliAnswers::error_for`] hands it back when the core reports that lookup, so a
//! failure prints what it printed before the resolver moved. A wrong `subpath` is the exception:
//! the answer says so, and the core reports it as the failure it is.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use mars_schema::git_url::canonicalize_git_url;
use mars_schema::names::SourceSubpath;
use mars_schema::resolve::{
    Answer, Answers, FailedFetch, Failure, Identity, Need, Origin, PathRequest, PathSource,
    Request, Rooted, SubpathDetail, Tag,
};
use mars_schema::tree::TreeSource;

use super::SourceProvider;
use crate::error::{ConfigError, MarsError, ResolutionError};
use crate::package_prepare::DiskTreeSource;
use crate::progress::ProgressSink;
use crate::types::SourceUrl;

const MAX_CONCURRENT_FETCHES: usize = 8;

/// Which lookup an error belongs to.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Lookup {
    Tags(String),
    Ref(String, String),
    Content(String, String),
    Tree(String, String, Option<String>),
    Path(String),
}

type TreeKey = (String, String, Option<String>);
type PathKey = (String, String, Option<String>, Option<Rooted>);

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FetchTask {
    Tags(String),
    Ref(String, String),
    Content {
        url: String,
        commit: String,
        tag: Option<String>,
    },
}

impl FetchTask {
    fn url(&self) -> &str {
        match self {
            Self::Tags(url) | Self::Ref(url, _) | Self::Content { url, .. } => url,
        }
    }
}

enum FetchOutcome {
    Tags(String, Result<Vec<Tag>, MarsError>),
    Ref(String, String, Result<String, MarsError>),
    Content(String, String, Result<PathBuf, MarsError>),
}

pub(crate) struct CliAnswers<'a> {
    provider: &'a dyn SourceProvider,
    progress: Option<&'a dyn ProgressSink>,
    tags: BTreeMap<String, Answer<Vec<Tag>>>,
    refs: BTreeMap<(String, String), Answer<String>>,
    content: RefCell<BTreeMap<(String, String), Answer<PathBuf>>>,
    /// The tag a commit was listed under: git fetches it by name.
    tag_of: BTreeMap<(String, String), String>,
    trees: RefCell<BTreeMap<TreeKey, Answer<Rc<dyn TreeSource>>>>,
    paths: RefCell<BTreeMap<PathKey, Answer<PathSource>>>,
    /// Every tree handed out, for the error one of them latched reading a file.
    disk: RefCell<Vec<Rc<DiskTreeSource>>>,
    errors: RefCell<BTreeMap<Lookup, MarsError>>,
    read_error: RefCell<Option<MarsError>>,
}

impl<'a> CliAnswers<'a> {
    pub(crate) fn new(
        provider: &'a dyn SourceProvider,
        progress: Option<&'a dyn ProgressSink>,
    ) -> Self {
        Self {
            provider,
            progress,
            tags: BTreeMap::new(),
            refs: BTreeMap::new(),
            content: RefCell::default(),
            tag_of: BTreeMap::new(),
            trees: RefCell::default(),
            paths: RefCell::default(),
            disk: RefCell::default(),
            errors: RefCell::default(),
            read_error: RefCell::default(),
        }
    }

    /// Start the lookups `request` is likely to make after `asked`, in the places `asked` leaves
    /// free of [`MAX_CONCURRENT_FETCHES`]: a server that limits connections must not refuse one
    /// of `asked` over a guess. A later round does not count the guesses still running.
    pub(crate) fn start_early(&self, request: &Request, asked: &[Need]) {
        let free = MAX_CONCURRENT_FETCHES.saturating_sub(asked.len());
        if free == 0 {
            return;
        }
        // Read through answers of their own, so an error met on the way cannot reach the
        // resolution itself.
        let guesses =
            mars_schema::resolve::lookups_ahead(request, &CliAnswers::new(self.provider, None));
        let early: Vec<Need> = guesses
            .into_iter()
            .filter(|need| !asked.contains(need) && !self.has(need))
            .take(free)
            .collect();
        self.provider.start_early(&early);
    }

    pub(crate) fn stop_early(&self) {
        self.provider.stop_early();
    }

    pub(crate) fn ask_for_passwords(&self, ask: bool) {
        self.provider.ask_for_passwords(ask);
    }

    /// Drop every lookup that failed, so the next resolution makes it again and has its error to
    /// report.
    pub(crate) fn forget_failures(&mut self) {
        fn keep<K, T>(_: &K, answer: &mut Answer<T>) -> bool {
            !matches!(answer, Answer::Failed(_))
        }
        self.tags.retain(keep);
        self.refs.retain(keep);
        self.content.get_mut().retain(keep);
        self.trees.get_mut().retain(keep);
        self.paths.get_mut().retain(keep);
        self.errors.get_mut().clear();
        self.provider.forget_failures();
    }

    fn has(&self, need: &Need) -> bool {
        match need {
            Need::Tags { url } => self.tags.contains_key(url),
            Need::Ref { url, name } => self.refs.contains_key(&(url.clone(), name.clone())),
            Need::Tree { url, commit, .. } => self
                .content
                .borrow()
                .contains_key(&(url.clone(), commit.clone())),
        }
    }

    fn failed<T>(&self, lookup: Lookup, error: MarsError) -> Answer<T> {
        let reason = error.to_string();
        self.errors.borrow_mut().insert(lookup, error);
        Answer::Failed(FailedFetch::Fetch(reason))
    }

    /// A folder that is not there, not a directory or outside the checkout is a wrong `subpath`,
    /// which the answer says; any other error stays here.
    fn subpath_failed<T>(&self, lookup: Lookup, error: MarsError) -> Answer<T> {
        let detail = match error {
            MarsError::SubpathMissing { .. } => SubpathDetail::Missing,
            MarsError::SubpathNotDirectory { .. } => SubpathDetail::NotADirectory,
            MarsError::SubpathTraversal { .. } => SubpathDetail::Traversal,
            other => return self.failed(lookup, other),
        };
        Answer::Failed(FailedFetch::Subpath(detail))
    }

    /// Fulfill a frontier of open [`Need`]s concurrently (up to [`MAX_CONCURRENT_FETCHES`] workers)
    /// and store the answers (and any errors) in memory. Returns `true` if at least one new answer
    /// was recorded.
    pub(crate) fn fulfill_needs(&mut self, needs: &[Need]) -> bool {
        let mut unique_tasks = BTreeSet::new();
        for need in needs.iter().filter(|need| !self.has(need)) {
            unique_tasks.insert(match need {
                Need::Tags { url } => FetchTask::Tags(url.clone()),
                Need::Ref { url, name } => FetchTask::Ref(url.clone(), name.clone()),
                Need::Tree { url, commit, .. } => FetchTask::Content {
                    tag: self.tag_of.get(&(url.clone(), commit.clone())).cloned(),
                    url: url.clone(),
                    commit: commit.clone(),
                },
            });
        }

        let tasks: Vec<FetchTask> = unique_tasks.into_iter().collect();
        let outcomes = self.run_fetch_tasks(&tasks);

        let mut progressed = false;
        for outcome in outcomes {
            match outcome {
                FetchOutcome::Tags(url, result) => {
                    let answer = match result {
                        Ok(tags) => {
                            for tag in &tags {
                                self.tag_of
                                    .insert((url.clone(), tag.commit.clone()), tag.tag.clone());
                            }
                            Answer::Found(tags)
                        }
                        Err(error) => self.failed(Lookup::Tags(url.clone()), error),
                    };
                    self.tags.insert(url, answer);
                    progressed = true;
                }
                FetchOutcome::Ref(url, name, result) => {
                    let answer = match result {
                        Ok(commit) => Answer::Found(commit),
                        Err(error) => self.failed(Lookup::Ref(url.clone(), name.clone()), error),
                    };
                    self.refs.insert((url, name), answer);
                    progressed = true;
                }
                FetchOutcome::Content(url, commit, result) => {
                    let answer = match result {
                        Ok(dir) => Answer::Found(dir),
                        Err(error @ MarsError::CommitUnreachable { .. }) => {
                            self.errors
                                .borrow_mut()
                                .insert(Lookup::Content(url.clone(), commit.clone()), error);
                            Answer::Missing
                        }
                        Err(error) => {
                            self.failed(Lookup::Content(url.clone(), commit.clone()), error)
                        }
                    };
                    self.content.get_mut().insert((url, commit), answer);
                    progressed = true;
                }
            }
        }

        progressed
    }

    fn run_fetch_tasks(&self, tasks: &[FetchTask]) -> Vec<FetchOutcome> {
        if tasks.is_empty() {
            return Vec::new();
        }

        let provider = self.provider;
        let progress = self.progress;
        let total = tasks.len();
        let has_sources = tasks
            .iter()
            .any(|task| matches!(task, FetchTask::Tags(_) | FetchTask::Ref(_, _)));
        let has_content = tasks
            .iter()
            .any(|task| matches!(task, FetchTask::Content { .. }));
        let finished: Vec<AtomicBool> = tasks.iter().map(|_| AtomicBool::new(false)).collect();

        let report = || {
            let Some(progress) = progress else {
                return;
            };
            let done = |index: &usize| finished[*index].load(Ordering::Relaxed);
            let completed = (0..total).filter(done).count();
            // Tasks start in order, so the first unfinished one is running.
            let waiting = (0..total)
                .find(|index| !done(index))
                .map_or_else(String::new, |index| {
                    let source = canonicalize_git_url(tasks[index].url());
                    // One line of an 80-column terminal, or the next status can't erase it.
                    let source: String = source.chars().take(36).collect();
                    format!(", waiting for {source}")
                });
            let msg = match (has_sources, has_content) {
                (true, false) => {
                    let noun = if total == 1 { "source" } else { "sources" };
                    format!("Resolving {total} {noun} ({completed}/{total}){waiting}...")
                }
                (false, true) => {
                    let noun = if total == 1 { "package" } else { "packages" };
                    format!("Fetching {total} {noun} ({completed}/{total}){waiting}...")
                }
                (true, true) => {
                    format!("Resolving and fetching ({completed}/{total}){waiting}...")
                }
                (false, false) => return,
            };
            progress.status(&msg);
        };

        report();

        let execute = |index: usize| {
            let outcome = match &tasks[index] {
                FetchTask::Tags(url) => {
                    let result = provider.list_tags(&SourceUrl::from(url.as_str()));
                    FetchOutcome::Tags(url.clone(), result)
                }
                FetchTask::Ref(url, name) => {
                    let result = provider.resolve_ref(&SourceUrl::from(url.as_str()), name);
                    FetchOutcome::Ref(url.clone(), name.clone(), result)
                }
                FetchTask::Content { url, commit, tag } => {
                    let result = provider.fetch_content(
                        &SourceUrl::from(url.as_str()),
                        commit,
                        tag.as_deref(),
                    );
                    FetchOutcome::Content(url.clone(), commit.clone(), result)
                }
            };
            finished[index].store(true, Ordering::Relaxed);
            report();
            outcome
        };

        if tasks.len() == 1 {
            return vec![execute(0)];
        }

        let worker_count = tasks.len().min(MAX_CONCURRENT_FETCHES);
        let next = AtomicUsize::new(0);
        let results = Mutex::new(Vec::with_capacity(tasks.len()));

        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                scope.spawn(|| {
                    loop {
                        let idx = next.fetch_add(1, Ordering::Relaxed);
                        if idx >= tasks.len() {
                            break;
                        }
                        let outcome = execute(idx);
                        results
                            .lock()
                            .expect("fetch results mutex poisoned")
                            .push((idx, outcome));
                    }
                });
            }
        });

        let mut indexed = results.into_inner().expect("fetch results mutex poisoned");
        indexed.sort_by_key(|(idx, _)| *idx);
        indexed.into_iter().map(|(_, outcome)| outcome).collect()
    }

    /// The directory of a commit's files, once fetched here or by an earlier run.
    fn content(&self, url: &str, commit: &str) -> Option<Answer<PathBuf>> {
        let key = (url.to_string(), commit.to_string());
        if let Some(answer) = self.content.borrow().get(&key) {
            return Some(answer.clone());
        }
        let answer = Answer::Found(
            self.provider
                .cached_content(&SourceUrl::from(url), commit)?,
        );
        self.content.borrow_mut().insert(key, answer.clone());
        Some(answer)
    }

    /// The directory a checkout is in.
    pub(crate) fn checkout_dir(&self, origin: &Origin) -> PathBuf {
        match origin {
            Origin::Git { url, commit } => match self.content(url, commit) {
                Some(Answer::Found(dir)) => dir,
                _ => PathBuf::new(),
            },
            Origin::Path { dir } => PathBuf::from(dir),
        }
    }

    pub(crate) fn rooted_dir(&self, rooted: &Rooted) -> PathBuf {
        let checkout = self.checkout_dir(&rooted.checkout);
        match &rooted.subpath {
            Some(subpath) => checkout.join(subpath),
            None => checkout,
        }
    }

    fn disk_tree(
        &self,
        package: &str,
        root: &Path,
        clean_export: bool,
        lookup: Lookup,
    ) -> Answer<Rc<dyn TreeSource>> {
        let result = if clean_export {
            DiskTreeSource::new_clean_export(root, package)
        } else {
            DiskTreeSource::new(root, package)
        };
        match result {
            Ok(tree) => {
                let tree = Rc::new(tree);
                self.disk.borrow_mut().push(Rc::clone(&tree));
                Answer::Found(tree)
            }
            Err(error) => self.failed(lookup, error),
        }
    }

    /// The links whose target does not exist that reading the package at `root` met.
    pub(crate) fn broken_links(&self, root: &Path) -> BTreeSet<String> {
        let disk = self.disk.borrow();
        let read = disk.iter().filter(|tree| tree.root() == root);
        read.flat_map(|tree| tree.broken_links()).collect()
    }

    /// Drop what an earlier run met reading a file: a run that needs the file reads it again.
    pub(crate) fn forget_read_errors(&self) {
        *self.read_error.borrow_mut() = None;
        for tree in self.disk.borrow().iter() {
            tree.take_error();
        }
    }

    /// The error that failed `failure`, for a failure that came from an answer; `None` for one the
    /// core decided itself.
    pub(crate) fn error_for(&self, failure: &Failure) -> Option<MarsError> {
        let mut errors = self.errors.borrow_mut();
        match failure {
            Failure::Path { name, .. } => errors.remove(&Lookup::Path(name.clone())),
            Failure::Unavailable { need, .. } => {
                let read = self.read_error.borrow_mut().take();
                let stored = match need {
                    Need::Tags { url } => errors.remove(&Lookup::Tags(url.clone())),
                    Need::Ref { url, name } => {
                        errors.remove(&Lookup::Ref(url.clone(), name.clone()))
                    }
                    Need::Tree { url, commit, path } => errors
                        .remove(&Lookup::Tree(url.clone(), commit.clone(), path.clone()))
                        .or_else(|| errors.remove(&Lookup::Content(url.clone(), commit.clone()))),
                };
                read.or(stored)
            }
            _ => None,
        }
    }
}

impl Answers for CliAnswers<'_> {
    fn tags(&self, url: &str) -> Option<Answer<Vec<Tag>>> {
        self.tags.get(url).cloned()
    }

    fn reference(&self, url: &str, name: &str) -> Option<Answer<String>> {
        self.refs.get(&(url.to_string(), name.to_string())).cloned()
    }

    fn tree(
        &self,
        url: &str,
        commit: &str,
        path: Option<&str>,
    ) -> Option<Answer<Rc<dyn TreeSource>>> {
        let key = (
            url.to_string(),
            commit.to_string(),
            path.map(str::to_string),
        );
        if let Some(answer) = self.trees.borrow().get(&key) {
            return Some(answer.clone());
        }
        let lookup = Lookup::Tree(key.0.clone(), key.1.clone(), key.2.clone());
        let answer = match self.content(url, commit)? {
            Answer::Found(dir) => match path {
                None => self.disk_tree(url, &dir, true, lookup),
                Some(subpath) => {
                    // The package's own folder is the tree, so a file outside it is refused.
                    let subpath = SourceSubpath::new(subpath).expect("a subpath the core read");
                    match apply_subpath("", &dir, Some(&subpath)) {
                        Ok(root) => self.disk_tree(url, &root, true, lookup),
                        Err(error) => self.subpath_failed(lookup, error),
                    }
                }
            },
            Answer::Missing => Answer::Missing,
            Answer::Failed(reason) => Answer::Failed(reason),
        };
        self.trees.borrow_mut().insert(key, answer.clone());
        Some(answer)
    }

    fn path(&self, request: &PathRequest<'_>) -> Answer<PathSource> {
        let key = (
            request.name.to_string(),
            request.path.to_string(),
            request.subpath.map(str::to_string),
            request.declared_in.cloned(),
        );
        if let Some(answer) = self.paths.borrow().get(&key) {
            return answer.clone();
        }
        let lookup = Lookup::Path(request.name.to_string());
        let path = Path::new(request.path);
        let path = match request.declared_in {
            Some(declared_in) if path.is_relative() => self.rooted_dir(declared_in).join(path),
            _ => path.to_path_buf(),
        };
        let answer = match self.provider.fetch_path(&path, request.name) {
            Err(error) => self.failed(lookup, error),
            Ok(canonical) => {
                let root = match request.subpath {
                    Some(subpath) => {
                        let subpath = SourceSubpath::new(subpath).expect("a subpath the core read");
                        apply_subpath(request.name, &canonical, Some(&subpath))
                    }
                    None => Ok(canonical.clone()),
                };
                match root {
                    Err(error) => self.subpath_failed(lookup, error),
                    Ok(root) => match self.disk_tree(request.name, &root, false, lookup) {
                        Answer::Found(tree) => Answer::Found(PathSource {
                            canonical: canonical.to_string_lossy().into_owned(),
                            tree,
                        }),
                        Answer::Missing => Answer::Missing,
                        Answer::Failed(reason) => Answer::Failed(reason),
                    },
                }
            }
        };
        self.paths.borrow_mut().insert(key, answer.clone());
        answer
    }

    fn take_read_error(&self) -> Option<String> {
        let error = self
            .disk
            .borrow()
            .iter()
            .find_map(|tree| tree.take_error())?;
        let reason = error.to_string();
        *self.read_error.borrow_mut() = Some(error);
        Some(reason)
    }
}

/// The package folder below a checkout, which has to exist, be a directory and stay inside it.
pub(crate) fn apply_subpath(
    source_name: &str,
    checkout_root: &Path,
    subpath: Option<&SourceSubpath>,
) -> Result<PathBuf, MarsError> {
    let package_root = match subpath {
        Some(subpath) => {
            subpath
                .join_under(checkout_root)
                .map_err(|_| MarsError::SubpathTraversal {
                    source_name: source_name.to_string(),
                    subpath: subpath.to_string(),
                    checkout_root: checkout_root.to_path_buf(),
                })?
        }
        None => checkout_root.to_path_buf(),
    };

    if !package_root.exists() {
        return match subpath {
            Some(subpath) => Err(MarsError::SubpathMissing {
                source_name: source_name.to_string(),
                subpath: subpath.to_string(),
                checkout_root: checkout_root.to_path_buf(),
            }),
            None => Err(MarsError::Source {
                source_name: source_name.to_string(),
                message: format!(
                    "package root does not exist under checkout root `{}`",
                    checkout_root.display()
                ),
            }),
        };
    }

    if !package_root.is_dir() {
        return match subpath {
            Some(subpath) => Err(MarsError::SubpathNotDirectory {
                source_name: source_name.to_string(),
                subpath: subpath.to_string(),
                checkout_root: checkout_root.to_path_buf(),
            }),
            None => Err(MarsError::Source {
                source_name: source_name.to_string(),
                message: format!(
                    "package root is not a directory under checkout root `{}`",
                    checkout_root.display()
                ),
            }),
        };
    }

    let canonical_checkout = dunce::canonicalize(checkout_root).map_err(|e| MarsError::Source {
        source_name: source_name.to_string(),
        message: format!(
            "failed to canonicalize checkout root `{}`: {e}",
            checkout_root.display()
        ),
    })?;
    let canonical_package = dunce::canonicalize(&package_root).map_err(|e| MarsError::Source {
        source_name: source_name.to_string(),
        message: format!(
            "failed to canonicalize package root `{}`: {e}",
            package_root.display()
        ),
    })?;

    if !canonical_package.starts_with(&canonical_checkout) {
        return match subpath {
            Some(subpath) => Err(MarsError::SubpathTraversal {
                source_name: source_name.to_string(),
                subpath: subpath.to_string(),
                checkout_root: checkout_root.to_path_buf(),
            }),
            None => Err(MarsError::Source {
                source_name: source_name.to_string(),
                message: format!(
                    "package root escapes checkout root `{}`",
                    checkout_root.display()
                ),
            }),
        };
    }

    Ok(package_root)
}

/// The error `mars sync` raises for a failure the core found. A failure that came from an answer
/// returns that answer's own error.
pub(crate) fn mars_error(failure: Failure, answers: &CliAnswers<'_>) -> MarsError {
    if let Some(error) = answers.error_for(&failure) {
        return error;
    }
    let message = failure.message();
    match failure {
        Failure::Conflict { name, detail, .. } => ResolutionError::VersionConflict {
            name,
            message: detail,
        }
        .into(),
        Failure::Oscillation { name, steps } => {
            let detail = Failure::Oscillation {
                name: name.clone(),
                steps,
            }
            .conflict_detail()
            .expect("an oscillation has a detail");
            ResolutionError::VersionConflict {
                name,
                message: detail,
            }
            .into()
        }
        Failure::Identity(Identity::OneSourceTwoNames {
            existing,
            duplicate,
            source,
        }) => ResolutionError::DuplicateSourceIdentity {
            existing_name: existing,
            duplicate_name: duplicate,
            source_id: source,
        }
        .into(),
        Failure::Identity(Identity::OneNameTwoSources {
            name,
            existing,
            incoming,
        }) => ResolutionError::SourceIdentityMismatch {
            name,
            existing,
            incoming,
        }
        .into(),
        Failure::EngineIncompatible { name, message, .. } => {
            ResolutionError::RequiresEngineIncompatible { name, message }.into()
        }
        Failure::EngineUnsatisfiable { name, excluded } => {
            let detail = Failure::EngineUnsatisfiable {
                name: name.clone(),
                excluded,
            }
            .unsatisfiable_detail()
            .expect("an unsatisfiable failure has a detail");
            ResolutionError::RequiresMarsUnsatisfiable {
                name,
                message: detail,
            }
            .into()
        }
        Failure::EngineRequirementInvalid {
            name,
            engine,
            requirement,
            message,
        } => ResolutionError::InvalidEngineRequirement {
            package: name,
            engine,
            requirement,
            message,
        }
        .into(),
        Failure::EngineVersionInvalid {
            engine,
            version,
            message,
        } => ResolutionError::InvalidRunningEngineVersion {
            engine,
            version,
            message,
        }
        .into(),
        Failure::Plugin { text, .. } => MarsError::InvalidRequest { message: text },
        Failure::Frozen { message } => MarsError::FrozenViolation { message },
        Failure::Unreadable {
            rooted,
            diagnostics,
            ..
        } => ConfigError::Invalid {
            message: format!(
                "failed to parse {}: {}",
                answers.rooted_dir(&rooted).join("mars.toml").display(),
                diagnostics
                    .first()
                    .map_or("", |diagnostic| diagnostic.message.as_str())
            ),
        }
        .into(),
        Failure::Subpath {
            name,
            subpath,
            detail,
        } => MarsError::Source {
            source_name: name,
            message: format!("subpath `{subpath}` {}", detail.reason()),
        },
        // A path the core refused (a fetched package's), not one the answerer failed.
        Failure::Path { name, .. } => MarsError::Source {
            source_name: name,
            message,
        },
        // Answers that failed carry their own error above; a bound is the caller's to set.
        Failure::Unavailable { .. } | Failure::Bounds { .. } => MarsError::Internal(message),
    }
}
