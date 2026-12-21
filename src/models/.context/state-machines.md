# Models state machines

The index of all machines is [state-machines/index.md](../../../.context/state-machines/index.md).
The per-harness probe caches are in [probes](../probes/.context/state-machines.md); the module's rules
are in [CONTEXT.md](CONTEXT.md).

## Model catalog snapshot and refresh lock

The on-disk catalog, its freshness and who may refresh it. It is the most stateful thing in the
resolve and models area. **One snapshot per user**, in the Mars cache root (`MARS_CACHE_DIR`), next
to the git cache: every project and every Mars build on the machine shares it, so the lock, the
cooldown and the revision are per machine. Each project still decides *when it asks* for a refresh
(`models_cache_ttl_hours`) and *what it reads* (`catalog_providers`, applied when the snapshot is
read; the snapshot itself holds every provider and the raw models.dev provider key).

| File (in the Mars cache root) | Holds | Written by |
|---|---|---|
| `models-catalog-v{SNAPSHOT_SCHEMA}.json` | the catalog, `fetched_at`, and a monotonic `revision` | `write_snapshot`, atomic |
| `.models-cache.lock` | nothing; the OS flock serializing refreshes and background dedup | `schedule_background_refresh` (`try_acquire`), `refresh_with_fetcher` (`acquire` / `try_acquire`) |
| `.models-cache.last-fail` | `{at, reason}`: the last failure, for the cooldown | `write_fetch_fail_marker`, atomic |

- **The schema version is in the file name.** A build that reads another version finds no file, as
  the probe cache does, so builds sharing a machine never rewrite each other's format. Bump
  `SNAPSHOT_SCHEMA` only when an older build could not read the new file.
- **A machine with no snapshot is seeded** from the project's old `.mars/models-cache.json`,
  marked stale (no `fetched_at`, revision 0) and never written back: it serves an offline first run
  and is replaced by the first successful refresh. Nothing writes the per-project file.
- **The worker is rootless** (`models __refresh-catalog` takes the TTL and expected revision only;
  legacy `--claim-token` is accepted and ignored during upgrades) and fetches every provider.

```mermaid
stateDiagram-v2
  [*] --> Unlocked
  Unlocked --> Locked: try_acquire (background) or acquire (foreground)
  Locked --> Contended: another reader calls try_acquire, returns AlreadyInProgress
  Locked --> Unlocked: holder finishes or dies, kernel releases flock
  Unlocked --> Suppressed: failure marker younger than 300s
  Suppressed --> Unlocked: marker ages out, or a successful fetch clears it
  Locked --> PeerRefreshed: the snapshot revision moved under us
  Locked --> AlreadyFresh: the cache is fresh after all
```

An instance of [a lease or lock](../../../.context/state-machines/lease-or-lock.md).

- **The OS flock is what makes a killed process survivable.** The kernel releases `.models-cache.lock`
  immediately when a worker exits or is killed, with no lease TTL, claim file, or recovery code.
- **Background and foreground callers share one lock.** `schedule_background_refresh` probes
  `.models-cache.lock` with `FileLock::try_acquire`, rechecks cooldown/revision/freshness, drops the
  lock, and spawns `mars models __refresh-catalog`. The detached worker takes `FileLock::try_acquire`
  for the entire HTTP fetch and atomic write, so a racing duplicate worker exits cleanly. Foreground
  refreshes (`Synchronous`, `Force`, or cold-cache `Background`) take `FileLock::acquire` (blocking),
  recheck freshness on disk after acquiring, and reuse a peer's fresh snapshot without refetching.
- **`revision` is the anti-clobber guard.** A worker is spawned with the revision it saw; if the
  snapshot moved, `refresh_with_fetcher` returns `AlreadyFresh` without writing. Removing that
  check lets a slow worker overwrite a newer catalog, and the `checked_add(1)` keeps the counter
  monotonic.
- **The failure marker is best effort.** `write_fetch_fail_marker` logs and continues; a failed
  write means no cooldown and the next run fetches again.
- A cold cache in `Background` mode does not go background: `ensure` falls through to a foreground
  fetch, which is why the first `mars models` call blocks on the network.
- `RefreshOutcome` (6 variants) and `BackgroundRefresh` (4) describe one decision, "serve what we
  have, and say why the fetch did or did not happen". `Stale { refresh: SpawnFailed }` and
  `StaleFallback` are one outcome reached two ways, with two different warning sentences.
