use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use wait_timeout::ChildExt;

use crate::harness::registry;
use crate::harness::registry::{HarnessClass, SlugShape};
use crate::models::probes::ProbeRefreshMode;
use crate::models::probes::cache::CachedProbeOutcome;
use crate::models::probes::{Listing, ObservedOutcome, ProbeObservation};
use mars_schema::HarnessId;

#[derive(Debug, Clone)]
pub struct CapabilityCollectionOptions {
    /// `MARS_OFFLINE` — skip network/catalog assumptions; probes treat env as offline.
    pub offline: bool,
    pub probe_refresh: ProbeRefreshMode,
    /// Lets [`CapabilitySession::refresh_stale`] read a listing again. A launch bundle,
    /// `agents show`, `models alias` and `models resolve` set it, and it fires only on a route no
    /// listing confirms; a bulk pass (sync's native copies, `agents list`) must not pay a probe
    /// per route.
    pub reread_stale: bool,
}

impl Default for CapabilityCollectionOptions {
    fn default() -> Self {
        Self {
            offline: false,
            probe_refresh: ProbeRefreshMode::Background,
            reread_stale: false,
        }
    }
}

/// Listing success and refresh freshness are independent: a failed latest
/// attempt may retain last-good support without implying current auth.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListingEvidence {
    pub succeeded: bool,
    pub latest_attempt_ok: bool,
}

/// Command-scoped lazy capability session.
///
/// Executable checks are collected immediately. Each probe-backed harness's listing is
/// loaded lazily on first use and memoized for the command. A command that will read several
/// says so with [`CapabilitySession::load_together`], and the first use loads them all at once.
#[derive(Debug, Clone)]
pub struct CapabilitySession {
    installed: HashSet<String>,
    offline: bool,
    probe_refresh: ProbeRefreshMode,
    reread_stale: bool,
    /// Harnesses already read again: a listing is re-read at most once per session.
    reread: HashSet<HarnessId>,
    together: Vec<HarnessId>,
    outcomes: BTreeMap<HarnessId, ObservedOutcome<CachedProbeOutcome<Listing>>>,
}

impl CapabilitySession {
    pub fn collect(options: &CapabilityCollectionOptions) -> Self {
        Self::collect_with_resolver(options, &PathExecutableResolver)
    }

    pub fn collect_with_resolver(
        options: &CapabilityCollectionOptions,
        resolver: &dyn ExecutableResolver,
    ) -> Self {
        let installed = mars_schema::harness::ALL
            .iter()
            .filter(|id| matches!(resolver.resolve(id.as_str()), ExecutableState::Found { .. }))
            .map(|id| id.as_str().to_string())
            .collect();

        Self {
            installed,
            offline: options.offline,
            probe_refresh: options.probe_refresh,
            reread_stale: options.reread_stale,
            reread: HashSet::new(),
            together: Vec::new(),
            outcomes: BTreeMap::new(),
        }
    }

    pub fn installed_harnesses(&self) -> HashSet<String> {
        self.installed.clone()
    }

    pub(crate) fn extend_installed_harnesses<I>(&mut self, harnesses: I)
    where
        I: IntoIterator<Item = String>,
    {
        self.installed.extend(harnesses);
    }

    fn observed(&mut self, harness: HarnessId) -> &ObservedOutcome<CachedProbeOutcome<Listing>> {
        if registry::probe_spec(harness).is_some() && !self.outcomes.contains_key(&harness) {
            let mut wanted = std::mem::take(&mut self.together);
            wanted.retain(|id| *id != harness && !self.outcomes.contains_key(id));
            wanted.push(harness);
            self.load(&wanted, self.probe_refresh);
        }
        self.outcomes
            .entry(harness)
            .or_insert_with(|| ObservedOutcome {
                outcome: CachedProbeOutcome::Unavailable,
                observation: None,
            })
    }

    /// Makes the first listing this session reads load those of `harnesses` with it, at the same
    /// time: each harness takes seconds to answer. For a pass over many models, which reads most
    /// of them; one launch must not wait for a harness its route never tries. Name only
    /// harnesses the project permits.
    pub fn load_together(&mut self, harnesses: impl IntoIterator<Item = HarnessId>) {
        self.together = harnesses.into_iter().collect();
    }

    /// Loads the listings of `harnesses` at the same time, replacing any already loaded.
    fn load(&mut self, harnesses: &[HarnessId], refresh: ProbeRefreshMode) {
        let (installed, offline) = (&self.installed, self.offline);
        let loaded: Vec<_> = std::thread::scope(|scope| {
            let running: Vec<_> = harnesses
                .iter()
                .filter_map(|&id| Some((id, registry::probe_spec(id)?.probe)))
                .map(|(id, probe)| {
                    (
                        id,
                        scope.spawn(move || probe.load(installed, offline, refresh)),
                    )
                })
                .collect();
            running
                .into_iter()
                .map(|(id, probe)| (id, probe.join().expect("harness probe panicked")))
                .collect()
        });
        self.outcomes.extend(loaded);
    }

    /// The harness's listing outcome, probing on first use. A native harness has none.
    pub fn outcome(&mut self, harness: HarnessId) -> &CachedProbeOutcome<Listing> {
        &self.observed(harness).outcome
    }

    /// Reads again, once per session, each of `harnesses` whose loaded listing was served past
    /// its freshness, so a route can be decided on the current listing; returns whether any was.
    /// A listing whose latest attempt failed is read again once that attempt is older than the
    /// listing's freshness: before that, the attempt was just made.
    /// Does nothing offline, under `--no-refresh-models`, or unless the session allows it.
    pub fn refresh_stale(&mut self, harnesses: &[HarnessId]) -> bool {
        if !self.reread_stale || self.offline || self.probe_refresh == ProbeRefreshMode::Skip {
            return false;
        }
        let mut stale_listings = Vec::new();
        for &harness in harnesses {
            let stale =
                self.outcomes
                    .get(&harness)
                    .is_some_and(|observed| match &observed.outcome {
                        CachedProbeOutcome::Stale(_) => true,
                        CachedProbeOutcome::StaleFailed(_) => !Self::failed_recently(observed),
                        _ => false,
                    });
            if stale && self.reread.insert(harness) {
                stale_listings.push(harness);
            }
        }
        self.load(&stale_listings, ProbeRefreshMode::Synchronous);
        !stale_listings.is_empty()
    }

    /// Whether the latest read of `observed` failed less than the listing's freshness ago.
    fn failed_recently(observed: &ObservedOutcome<CachedProbeOutcome<Listing>>) -> bool {
        let Some(observation) = observed.observation.as_ref() else {
            return false;
        };
        let Some(attempted) = observation
            .last_attempt_at
            .filter(|_| observation.last_error.is_some())
        else {
            return false;
        };
        crate::models::now_unix_secs_value().saturating_sub(attempted)
            < crate::models::probes::cache::ttl_secs()
    }

    /// The outcome already loaded for routing or listing; never probes.
    pub fn loaded_outcome(&self, harness: HarnessId) -> Option<&CachedProbeOutcome<Listing>> {
        self.outcomes
            .get(&harness)
            .map(|observed| &observed.outcome)
    }

    pub fn listing(&mut self, harness: HarnessId) -> Option<Listing> {
        self.outcome(harness).result().cloned()
    }

    pub fn probe_observation(&mut self, harness: HarnessId) -> Option<ProbeObservation> {
        self.observed(harness).observation.clone()
    }

    pub fn listing_evidence(&mut self, harness: HarnessId) -> ListingEvidence {
        let outcome = self.outcome(harness);
        ListingEvidence {
            succeeded: outcome.result().is_some_and(Listing::is_evidence),
            latest_attempt_ok: outcome.latest_attempt_ok(),
        }
    }

    /// Providers Mars has observed, for `provider_order` warnings; `None` while pending.
    /// Reads only outcomes already loaded for routing or listing: a diagnostic must never
    /// trigger a probe. A harness whose outcome isn't loaded counts as never probed.
    pub fn known_providers(
        &mut self,
        provider_order: &[String],
        catalog_slugs: &[String],
    ) -> Option<HashSet<String>> {
        use crate::harness::known_providers::{ProbeListing, known_providers};
        if provider_order.is_empty() {
            return None;
        }
        let mut probes = Vec::new();
        for &id in mars_schema::harness::ALL {
            let Some(spec) = registry::probe_spec(id) else {
                continue;
            };
            if spec.slugs != SlugShape::Qualified || !self.installed.contains(id.as_str()) {
                continue;
            }
            probes.push(match self.loaded_outcome(id) {
                None | Some(CachedProbeOutcome::Unavailable) => ProbeListing::NeverProbed,
                Some(CachedProbeOutcome::Failed(_)) => ProbeListing::Failed,
                Some(outcome) => ProbeListing::Listed(outcome.result()?.slugs.clone()),
            });
        }
        known_providers(catalog_slugs, &probes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutableState {
    Found { path: PathBuf },
    Missing,
}

/// Runtime authentication evidence for one harness route.
///
/// `Authenticated` and `ImpliedByListing` are equal-strength evidence: credentials are
/// configured, not proven valid or funded. They differ in freshness: native status runs
/// per command, while listing evidence is as old as the probe cache entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthState {
    /// No auth observation was made: a probe-backed harness without a successful listing,
    /// or a non-runtime check such as native agent compilation.
    Unchecked,
    /// A native status command succeeded.
    Authenticated,
    /// A view that starts no harness command takes an installed native harness as a launch
    /// would find it: it ranks like `Authenticated`, and nothing was checked.
    Assumed,
    /// A credential-gated listing succeeded on its latest attempt.
    ImpliedByListing,
    /// A credential-gated listing's latest attempt failed (possibly logged out); support
    /// still comes from the last good listing.
    ListingFailed,
    /// A native status command reported no usable login.
    Unauthenticated,
    /// A native status command was inconclusive (timeout, spawn failure).
    Unknown { reason: String },
}

impl AuthState {
    /// Whether this observation counts as runtime auth evidence for eligibility.
    pub fn is_runtime_evidence(&self) -> bool {
        matches!(
            self,
            Self::Authenticated | Self::Assumed | Self::ImpliedByListing
        )
    }
}

pub trait ExecutableResolver {
    fn resolve(&self, binary: &str) -> ExecutableState;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PathExecutableResolver;

impl ExecutableResolver for PathExecutableResolver {
    fn resolve(&self, binary: &str) -> ExecutableState {
        if let Ok(path) = which::which(binary) {
            return ExecutableState::Found { path };
        }

        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                if let Ok(path) = which::which(format!("{binary}.{ext}")) {
                    return ExecutableState::Found { path };
                }
            }
        }

        ExecutableState::Missing
    }
}

/// Native auth is observed lazily once per command, independently of model candidates.
/// Unknown results are cached too; neither a backup nor another alias retries them.
#[derive(Debug, Default)]
pub struct NativeAuthCache {
    states: std::cell::RefCell<BTreeMap<HarnessId, AuthState>>,
    /// A view that runs no harness command: every state is `Assumed`.
    assumed: bool,
}

impl NativeAuthCache {
    pub fn assumed() -> Self {
        Self {
            assumed: true,
            ..Self::default()
        }
    }

    pub fn state(&self, harness: &str) -> AuthState {
        if self.assumed {
            return AuthState::Assumed;
        }
        let Some(id) = mars_schema::harness::parse(harness) else {
            return AuthState::Unknown {
                reason: "unknown harness".to_string(),
            };
        };
        self.states
            .borrow_mut()
            .entry(id)
            .or_insert_with(|| native_auth_state_for_name(id.as_str()))
            .clone()
    }
}

pub fn native_auth_state_for_name(harness: &str) -> AuthState {
    let Some(id) = mars_schema::harness::parse(harness) else {
        return AuthState::Unknown {
            reason: "unknown harness".to_string(),
        };
    };

    let resolver = PathExecutableResolver;
    let state = resolver.resolve(id.as_str());
    if id == HarnessId::Claude {
        let mut installed = HashSet::new();
        if matches!(state, ExecutableState::Found { .. }) {
            installed.insert(id.as_str().to_string());
        }
        // Auth status is a local check: run it regardless of MARS_OFFLINE or --no-refresh-models,
        // and use Background so a fresh positive entry hits and a stale one refreshes detached.
        let observed = crate::models::probes::cache::probe_cached_observed::<
            crate::models::probes::ClaudeAuthProbeResult,
        >(&installed, false, ProbeRefreshMode::Background);
        return match observed.outcome {
            CachedProbeOutcome::Hit(r)
            | CachedProbeOutcome::Stale(r)
            | CachedProbeOutcome::Miss(r)
                if r.authenticated =>
            {
                AuthState::Authenticated
            }
            CachedProbeOutcome::Failed(r) => match r.error {
                Some(reason) => AuthState::Unknown { reason },
                None => AuthState::Unauthenticated,
            },
            _ => AuthState::Unauthenticated,
        };
    }
    native_auth_state(id, &state, &resolver, auth_probe_timeout())
}

fn native_auth_state(
    id: HarnessId,
    executable: &ExecutableState,
    resolver: &dyn ExecutableResolver,
    timeout: Duration,
) -> AuthState {
    run_native_auth_probe(id, executable, resolver, timeout).0
}

pub(crate) fn run_native_auth_probe(
    id: HarnessId,
    executable: &ExecutableState,
    resolver: &dyn ExecutableResolver,
    timeout: Duration,
) -> (AuthState, bool) {
    let HarnessClass::Native { auth_status, .. } = registry::descriptor(id).class else {
        return (AuthState::Unchecked, false);
    };

    if !matches!(executable, ExecutableState::Found { .. }) {
        return (AuthState::Unauthenticated, true);
    }

    run_status_command(id.as_str(), auth_status, timeout, resolver)
}

pub fn auth_probe_timeout() -> Duration {
    std::env::var("MARS_NATIVE_HARNESS_AUTH_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(2))
}

fn run_status_command(
    command: &str,
    args: &[&str],
    timeout: Duration,
    resolver: &dyn ExecutableResolver,
) -> (AuthState, bool) {
    let program = resolve_binary_path(command, resolver).unwrap_or_else(|| PathBuf::from(command));

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut tree = match crate::platform::process::ProcessTree::spawn(&mut cmd) {
        Ok(tree) => tree,
        Err(error) => {
            return (
                AuthState::Unknown {
                    reason: format!("spawn failed: {error}"),
                },
                true,
            );
        }
    };

    match tree.child_mut().wait_timeout(timeout) {
        Ok(Some(status)) if status.success() => (AuthState::Authenticated, false),
        Ok(Some(status)) => (
            AuthState::Unauthenticated,
            matches!(status.code(), Some(126 | 127)),
        ),
        Ok(None) => {
            tree.kill_and_reap();
            (
                AuthState::Unknown {
                    reason: "auth probe timeout".to_string(),
                },
                false,
            )
        }
        Err(error) => {
            tree.kill_and_reap();
            (
                AuthState::Unknown {
                    reason: format!("auth probe wait failed: {error}"),
                },
                false,
            )
        }
    }
}

pub fn resolve_binary_path(binary: &str, resolver: &dyn ExecutableResolver) -> Option<PathBuf> {
    match resolver.resolve(binary) {
        ExecutableState::Found { path } => Some(path),
        ExecutableState::Missing => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct FakeResolver {
        map: HashMap<String, ExecutableState>,
    }

    impl ExecutableResolver for FakeResolver {
        fn resolve(&self, binary: &str) -> ExecutableState {
            self.map
                .get(binary)
                .cloned()
                .unwrap_or(ExecutableState::Missing)
        }
    }

    #[test]
    fn session_marks_installed_harnesses_from_resolver() {
        let mut resolver = FakeResolver::default();
        resolver.map.insert(
            "pi".to_string(),
            ExecutableState::Found {
                path: PathBuf::from("/tmp/pi"),
            },
        );

        let session = CapabilitySession::collect_with_resolver(
            &CapabilityCollectionOptions {
                offline: true,
                probe_refresh: ProbeRefreshMode::Skip,
                ..Default::default()
            },
            &resolver,
        );

        let installed = session.installed_harnesses();
        assert!(installed.contains("pi"));
        assert!(!installed.contains("codex"));
    }

    #[test]
    fn native_auth_for_non_native_harness_is_unchecked() {
        let resolver = FakeResolver::default();
        let state = native_auth_state(
            HarnessId::Pi,
            &ExecutableState::Found {
                path: PathBuf::from("/tmp/pi"),
            },
            &resolver,
            Duration::from_secs(1),
        );

        assert_eq!(state, AuthState::Unchecked);
    }

    #[test]
    fn resolve_binary_path_returns_none_when_missing() {
        let resolver = FakeResolver::default();
        assert_eq!(resolve_binary_path("codex", &resolver), None);
    }
}
