# Sync state machines

One `mars sync` is one durable transaction: resolve and stage a package tree, diff it against
the lock and the disk, write the canonical store, copy to the targets, publish ownership to
the lock files. Mars can be killed at any instant of it. These machines are the state of that
transaction and of what a kill leaves behind. The index of all machines is
[state-machines/index.md](../../../.context/state-machines/index.md); the phases are described in
[sync-pipeline.md](../../../docs/internals/sync-pipeline.md).

## Sync pipeline phases

One `mars sync`-family command, from config load to the written lock. The states are Rust types,
not a field: each phase consumes the previous struct by value, so "which phase am I in" is the
type of the value in hand. `LoadedConfig`, `ResolvedState`, `TargetedState`, `PlannedState`,
`AppliedState` and `SyncedState` are in `mod.rs`, moved by `load_config`, `resolve_graph`,
`build_target`, `create_plan`, `check_frozen_gate`, `apply_plan` and `sync_targets`. `compile` in
`src/compiler/mod.rs` wires the chain, and `finalize` finishes it. The diagnostic gates run
after `build_target` and after the hook and MCP preflight, before any write.

```mermaid
stateDiagram-v2
  [*] --> Loaded: load_config takes .mars/sync.lock
  Loaded --> Resolved: resolve_graph, ephemeral staging TempDir created
  Loaded --> Failed: the versions for mars.lock do not resolve
  Loaded --> Failed: config, lock or --frozen-with-recovery error
  Resolved --> Halted: unreadable hook surface and policy defers
  Resolved --> Failed: preparation error at the gate
  Resolved --> Targeted: build_target
  Targeted --> Failed: diagnostic gate
  Targeted --> Planned: create_plan
  Planned --> Failed: --frozen and the plan would change the lock
  Planned --> Applied: config mutation saved, then apply_plan (journal, apply)
  Applied --> Synced: sync_targets
  Synced --> Done: finalize writes machine.lock, then mars.lock, removes the journal
  Halted --> [*]
  Failed --> [*]
  Done --> [*]
```

- **Every phase before `apply_plan` is read-only.** The only writes before the gates are
  `.mars/.gitignore` (if missing), `.mars/sync.lock`, best-effort removal of legacy `.mars/staging*`
  directories, and removing skill temp directories (`.mars/skills/.tmpXXXXXX`), all in
  `load_config`. A write in `build_target` or `create_plan` breaks "resolve first, then act".
- **The dry-run branch is a mode on each phase, not a separate pipeline.** It skips lock creation
  and cleanup sweeps in `load_config`, applies the plan to a temporary directory (`AppliedStore`), skips
  `recovery::prepare`, and has `recovery::publish` compare its files without writing them or clearing a journal. A new write
  phase that forgets the flag writes in `mars sync --diff`.
- **The order around `apply_plan` is load-bearing**: `compile` validates every destination and
  persists the user's config mutation, then `apply_plan` saves edits, records what each target skill copy the plan changes was installed with
  (`target_sync::before_apply`, `.mars/pending-targets.json`), journals canonical writes and writes
  bytes. The config mutation is persisted first on purpose and is never rolled back, so a failure
  after it says what was saved (`MarsError::AfterConfigSaved`, `SyncReport::config_saved`).
- **The lock is held for the whole pipeline** by a keepalive field, so a second Mars blocks at
  `load_config` rather than interleaving.
- **A failed target does not stop the sync.** `finalize` writes the lock whatever the targets did, and the
  `Error` each failure left makes `SyncReport::exit_code` 3. An `Error` in a report is always a failed
  write or removal: input errors stop the run at `fail_on_errors`, before there is a report.
- **Partial apply is real.** `apply::execute` returns at the first failing action, so later
  actions never run and earlier ones stay on disk with the old lock. The write journal exists to
  describe that half-applied world.
- Nothing about the phase is persisted. The on-disk evidence is `.mars/sync.lock`,
  `.mars/pending-canonical.json`, `.mars/pending-targets.json`
  (target skill writes, [target sync](../../target_sync/.context/state-machines.md)), the
  written outputs and `mars.lock`; a crash leaves whichever of those had happened.

## Which versions a version 4 `mars.lock` gets

`shared::Run::project` decides it before anything is staged. `rows` is what `mars.lock` will say,
and the graph is what this machine installs.

```mermaid
stateDiagram-v2
  [*] --> Failed: --frozen, and mars.lock is not version 4 yet
  [*] --> Everyone: resolve without overrides
  [*] --> Needed: plain sync, override active
  Needed --> Everyone: what to install here is known
  Needed --> Failed: it could not be resolved
  Everyone --> Failed: --frozen, and a row would change
  Everyone --> Same: this machine follows every row
  Everyone --> Differs: an override, or a row kept that this engine refuses
  Everyone --> KeepRows: failed, plain sync, override active or locked commit gone
  Everyone --> Failed: failed otherwise, nothing written
  Differs --> InstallHere: resolve again with overrides and stand-ins
  Differs --> Replayed: --frozen, again with overrides, the rest from its rows
  Differs --> Failed: --frozen, and a package not overridden can't come from its row
  KeepRows --> InstallHere: rows untouched, lock-behind when they are seen not to fit
```

- **The first resolution never sees this machine.** Overrides are off, and a locked row is kept
  whatever engine it needs (`ResolveOptions::for_everyone`), so no machine writes what only it needs.
- **Every command makes that resolution**, `--frozen` too, so a removed row or a lost parent is
  found by comparing the rows it gives and by no other check.
- **A plain sync with an override can do without it** (`Resolver::try_versions`), because the original
  source may be unreachable: that is often why the override exists. Its lookups ask for no password and
  wait 10 seconds, so what this machine installs is resolved first (`Needed`), with the usual patience.
  Its answers are reused, and only the originals of overridden packages are left to look up. The other
  way round, a slow server or a login would keep a package that is needed out of `mars.lock`.
- **`behind` compares paths as written.** A folder missing here says nothing about the row.
- **`KeepRows` never fails for the rows' sake**, or a launch would stop on a machine that can't fix it.

## Canonical write journal

A canonical write that may have happened but is not in the lock yet:
`.mars/pending-canonical.json`. The state is the file's existence and contents. `WriteIntent`
holds `version`, `lock_checksum`, and `outputs` mapping each destination to one or two
`PendingWrite`s (decoded from `LockedItemV2`, accepting only a single canonical `Installed`
output). `prepare` writes or extends it, `recover` reads it and folds matches into `old_lock`
in memory (in `load_config`, or `load_lock` for the commands below). `publish` settles git's
`info/exclude` against the lock on disk, then replaces that lock, then deletes the journal. All are in `recovery.rs`.

Every writer of the lock opens with `recovery::load_lock` (or `load_config` for sync) and
closes with `recovery::publish`: `sync` (in `finalize`), `link`, `unlink` and `resolve`. A
writer that skips `load_lock` publishes a lock without the recovered claims and then deletes the
journal, leaving those outputs unowned; one that skips `publish` leaves the journal behind.
`publish` also prunes `.mars/pending-targets.json` against the lock it wrote, given the target
copies the writer finished (`sync` passes its `synced_outputs`; `unlink` and `resolve` none).

```mermaid
stateDiagram-v2
  [*] --> Absent
  Absent --> Journaled: prepare writes intent for every Install/Overwrite
  Journaled --> Journaled: a retried sync keeps the verified current version beside the planned one
  Journaled --> Journaled: apply writes some or all canonical bytes, then dies
  Journaled --> Published: the lock writer records ownership
  Published --> Absent: complete removes the journal
  Journaled --> Recovered: next lock writer, bytes match
  Recovered --> Journaled: prepare re-journals that output and applies again
  Journaled --> Refused: bytes differ, symlink or unsafe path
  Refused --> [*]: exit, journal left in place as evidence
  Absent --> Absent: nothing to recover
```

An instance of [a marker a crash leaves](../../../.context/state-machines/crash-marker.md).

- **Journal before bytes, ownership before journal removal.** Swap either and a kill leaves an
  unowned installed file or a lost claim. `finalize` removes the journal after the lock write.
- **Recovery fails closed.** A mismatched checksum, a symlink anywhere on the path
  (`output_exists`) or a non-regular entry are errors, not "no output". The error text tells the
  user to relocate the conflicting file. It is `LockError::PendingWrite`, not `Corrupt`, so the
  CLI doesn't suggest `mars repair`, which hits the same refusal.
- **Recovery is not bound to the lock.** The journal still records `lock_checksum`, because older
  builds refuse without it, but no command compares it: a `mars.lock` changed since the
  interrupted run (a `git pull`, a merge, a corrupt file rebuilt by repair) recovers like an
  unchanged one. A recovered output holds exactly the bytes Mars recorded before writing them,
  and the binding's only way out was a forced sync, which adopts the same file and also resets
  the user's edits elsewhere under `.mars/`. Recovery adds ownership only; the run then treats a
  recovered output like any owned one, so it is removed as an orphan when the config no longer
  targets it. `prepare` keeps a previous entry where `old_lock`, which includes what `recover`
  folded in, claims its bytes; filtering on `lock_checksum` there would drop outputs recovered
  under a changed lock, and a run that dies after `prepare` would leave them unowned.
- **Published ownership wins over stale intent**: `index.contains_installed_output` skips the
  entry. Without that, the run that already wrote the lock is read as unfinished.
- **`--force` adoption is not journaled.** A path that already existed and is not in the journal
  is skipped, because its bytes were not written by this transaction. After a failed apply it needs
  `--force` again.
- **`--frozen` refuses to proceed when recovery found something**, because publishing would
  change the lock.
- Only canonical `.mars/` outputs are journaled. Native target outputs and config entries are
  not, so an interrupted target copy has no recovery.
- The journal is JSON with `deny_unknown_fields` and `version: 1`, re-encoded from
  `LockedItemV2` so the encoding stays compatible while multi-output records are rejected.
  `recover` takes the version whose bytes are on disk (`versions.iter().rev().find`).

## Per-path classification

One destination path inside a single sync. Three enums describe the same outcomes, each rebuilt
a phase later: `DiffEntry` (`diff.rs`, from `compute`), `PlannedAction` (`plan.rs`, from
`create`) and `ActionTaken` (`apply.rs`, from `execute_action`). The diagram
shows the outcome each entry leads to.

```mermaid
stateDiagram-v2
  [*] --> Add: no lock record
  [*] --> Unchanged: source and disk match the lock
  [*] --> Update: source changed, disk unchanged
  [*] --> LocalModified: disk changed, source unchanged
  [*] --> Conflict: both changed
  [*] --> Orphan: in the lock, not in the target
  Add --> Install
  Update --> Install: recorded as Updated
  Conflict --> Overwrite: source wins, edit saved first
  LocalModified --> Kept: preserved
  LocalModified --> Overwrite: --force, edit saved first
  Unchanged --> Skipped
  Orphan --> Removed: an edited copy saved first
  Install --> Written
  Overwrite --> Written
  Removed --> Written
  Kept --> Written: nothing written
  Skipped --> Written: only executable bits, where they differ from the source
```

- **"Local changed" is always against `installed_checksum`,** with or without `--force`
  (`diff::edited`): `--force` only turns `LocalModified` into an `Overwrite`. A baseline of
  `source_checksum` would read every item whose installed bytes differ from its source (a
  rewritten frontmatter) as an edit, and save it on each forced sync.
- **An edit is saved before the plan writes anything.** `Overwrite { edited: true }` (from
  `Conflict`, or `LocalModified` under `--force`) and `Remove { edited: true }` are saved by
  `apply_plan` into `<store>/conflicts/` (`conflict_saves`) before the journal and `execute`; a
  failed save stops the sync with nothing written.
- **An identical-bytes `Update` still happens when the source changed.** Bytes can match while
  ownership moves to another source; skipping it drops the claim.
- **Executable bits are matched in place, not planned as an `Update`**
  (`platform::fs::match_executable_bits`). No hash records them, so a copy can be `Unchanged` with
  the wrong ones. An `Update` would count as a package change, and replace an edited target copy.
- **`Conflict` is not a merge.** Source wins, after `apply_plan` saves the local copy, with a
  `conflict-overwrite` warning naming the folder that holds it; nothing merges it.
- **Disk already at the planned bytes is not a local change** (`diff::edited`'s `planned`, the
  item's `effective_installed`). A sync killed after it replaced a `.mars` copy, before its lock write,
  leaves exactly that; the retry plans an `Update` (no `.mars` `conflict-overwrite`) and the targets
  still see a package change. Folding the new bytes into the lock instead would make it
  `Unchanged`, and a target that missed the update would keep an edit it should have replaced. A
  second package change before the retry still reads as a `Conflict`, and saves Mars's own
  earlier copy as if it were an edit.
- **A removal never takes a file of an item that stays.** The path an older lock records can be inside
  an item (`skills/team/a` in `skills/team`) or hold items (`skills`), so `apply::remove_around`
  deletes only what is outside them. A target copy is written around what is there, so
  `sync_one_target` removes old outputs before it plans any copy.
- **A `Kept` hook directory must not be an `Orphan`.** The kept set excludes those paths from the
  orphan sweep, so an invalid dependency hook keeps its install.

## Invalid dependency hook

One dependency hook across syncs, when its `hook.toml` stops validating. It is spread over the
lock (`source_path`), `TargetState.kept_hooks` and the diff. `KeptHook` (`kept_hooks.rs`) is
decided in `settle` from the `InvalidDependencyHook` the target builder raises, and
`record_hook_source_paths` in `finalize` stamps `source_path` every sync.

```mermaid
stateDiagram-v2
  [*] --> NeverInstalled
  NeverInstalled --> Installed: hook.toml valid
  Installed --> Installed: hook.toml valid
  Installed --> Kept: hook.toml stops validating, old lock names a copy
  Installed --> Dropped: hook.toml stops validating, no lock copy found
  Kept --> Kept: still invalid
  Kept --> Installed: hook.toml validates again
  Dropped --> Installed: hook.toml validates again
  Dropped --> [*]
```

- **A kept hook's directories are never copied from the invalid source.** Only the lock's record
  is retained. Copying source bytes would install a hook whose config Mars refused.
- **`source_path` in the lock is the identity, not the name.** A `hook.toml` that stops reading no
  longer says its name. A lock written before the field existed falls back to the names the file
  declares.
- Kept directories become `DiffEntry::Unchanged` and their entries survive the config-entry phase.
- The project's own hooks are strict (an error); dependencies keep. That asymmetry lives in the
  [config-entry phase](../../compiler/.context/state-machines.md).

## MCP scan failed

Whether the MCP servers of a dependency are known this run: one bool,
`TargetState::mcp_scan_failed`, set to true when a package's MCP discovery errors, read by
`compiler/config_entries`. It goes false to true once and never back, and nothing persists it.

```mermaid
stateDiagram-v2
  [*] --> Known: MCP discovery succeeded for every package
  [*] --> Unknown: one package's MCP scan errored
  Known --> Known
  Unknown --> Unknown: warnings, run continues
  Unknown --> Published: every recorded MCP entry this run did not select is kept
  Known --> Published: unselected recorded entries are removed
```

- **`Unknown` must be read as "keep", not "nothing selected".** The config-entry phase re-inserts
  every recorded `mcp:` entry from the old lock that the run did not render, under its old key or
  the one the target gives that name now (`McpFile::server_name`). Without it, one
  unreadable package deletes servers other packages installed.
- The bool is run state, so it can never justify a durable claim; it only suppresses removal for
  this run.
