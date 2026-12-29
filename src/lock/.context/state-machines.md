# Lock state machines

`.mars/machine.lock` decides what Mars may overwrite or delete, and `mars.lock` which versions it
installs ([which file decides what](CONTEXT.md#which-file-decides-what)). These machines are the
state of one recorded output and of the files themselves. The index of all machines is
[state-machines/index.md](../../../.context/state-machines/index.md).

## Lock output record

One installed path in one target, as a lock file records it (`OutputState` in `mod.rs`, serialized
as `state = "installed" | "pending-deletion"`). A `PendingDeletion` is a tombstone: Mars tried to
remove the path and could not confirm it.

- Created `Installed` by `OutputRecord::installed`, through `upsert_target_output` and
  `upsert_native_output_on_owner`, from `apply_target_sync_outputs`, `apply_compiled_native_outputs`
  and `mars resolve`.
- Becomes `PendingDeletion` in `retain_unremoved_noncanonical_outputs` when a target sync could
  not confirm a removal.
- Leaves the lock when the removal is confirmed (`apply_target_sync_outputs`, or `finalize`'s
  `retry_tombstone_removals`), or goes back to `Installed` when the item is installed again.

```mermaid
stateDiagram-v2
  [*] --> Installed: a write outcome records checksum + ownership
  Installed --> PendingDeletion: target sync could not confirm the removal
  PendingDeletion --> PendingDeletion: retry deletion fails again
  PendingDeletion --> Gone: removal confirmed (record dropped from the rebuilt lock)
  PendingDeletion --> Installed: installed again, or --force adopts the path
  Installed --> Gone: canonical removal confirmed and no target claims the path
  Gone --> [*]
```

An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- **A tombstone grants deletion only.** `target_sync::removal::remove_recorded` removes a pending-deletion record without the checksum comparison;
  `resolve_copy` accepts only `Installed`. Admitting a tombstone to
  `installed_checksum_for_output` lets a retry overwrite bytes that appeared after the failed
  removal.
- **`--force` restores the state to `Installed`.** It is the only way a tombstoned path becomes
  writable again without a fresh install.
- **Lookups are scoped by `(target_root, dest_path)`.** A `.mars` record never authorizes a
  `.claude` mutation.
- **Two ownership predicates exist on purpose**: `LockIndex` (canonical `.mars` ownership) and
  `surface_ownership` (target-directory copy/delete authority). See [invariants](../../../.context/invariants.md).

## Lock file schema lifecycle

Which shapes of a lock file Mars accepts, and what it keeps from each. `parse_lock_file` decides,
for every reader and for each file on its own (`LockKind`): a project's `mars.lock`, its
`machine.lock`, or the user level's one `mars.lock`. An absent file is empty; `version: 4` is accepted only as a project's `mars.lock` and has dependencies only; `version: 3` is
parsed, with config entries that have no recorded `emitted_json` dropped and warned about
(`split_unrecorded`, `orphaned_entries_warning`); `version: 2` keeps dependencies and aliases
only and warns (`v2_lock_dropped_warning`); a version above the file's newest is `Newer`; an older version
or an unparsable file is `Corrupt`. `OnCorrupt::Rebuild` (`mars repair`) reads a `Corrupt` file as
absent and leaves it on disk. `lock::write` stamps `RECORDS_VERSION` (3), or `VERSIONS_VERSION` (4) on a `mars.lock` of versions only, sorts keys, then
`atomic_write_if_changed`.

```mermaid
stateDiagram-v2
  [*] --> Absent
  Absent --> Current: written as version 3
  Current --> Current: read as version 3
  Absent --> VersionsOnly: a project's mars.lock, mars.toml has the 0.57.0 floor
  Current --> VersionsOnly: the same, after machine.lock is written
  VersionsOnly --> VersionsOnly: a dependency's row changes
  VersionsOnly --> Refused: the floor is gone or lower, exit 2, the file is left
  VersionsOnly --> Refused: machine.lock is not the whole record, exit 2
  Refused --> VersionsOnly: the floor put back, the old file synced once, or --force
  LegacyV2 --> Rebuilt: read, dependencies kept, files and config entries dropped with a warning
  LegacyOlder --> Corrupt: refused, names the version
  Newer --> [*]: refused by every command, repair included, "Update Mars"
  Corrupt --> Rebuilt: only under repair, in memory, file untouched
  Corrupt --> [*]: otherwise exit 2
  Rebuilt --> Current: a full sync reaches finalization and replaces the file
```

- **No edge leads from `VersionsOnly` to `Current`.** Writing version 3 over it would undo the switch
  for everyone and bring the teammates' records back (`sync::shared::check`).
- **`machine.lock` is written before the switch.** A kill between the two leaves `Current` with a
  complete record, and the next sync switches.
- **Repair must not touch the file before finalization.** A kill mid-repair leaves the corrupt
  lock where it was, which is the evidence.
- **Repair rebuilds only the file that is corrupt.** With `machine.lock` corrupt, versions still
  come from `mars.lock`, and ownership from the records there (version 4 has none). A file neither those records nor
  the repair's own sync names is left and no longer Mars's.
- **A dropped claim is never inferred back.** Files whose ownership a v2 lock cannot prove stay
  counted as local content and are adopted only with `--force`.
- **Config-entry records without `emitted_json` are dropped, not guessed**, because Mars cannot
  tell its own entry from the user's.
- Reading an older shape is an invariant ("Compatible upgrades"), so a new reader of an old shape
  must not drop history the old reader kept.

### Whether `machine.lock` is the whole record

`complete = true` in the file says so (`LockFileRead::complete`).

```mermaid
stateDiagram-v2
  [*] --> Absent
  Absent --> Complete: sync, link, unlink or resolve writes it
  Partial --> Complete: the same
  Complete --> Complete: the same
  Complete --> Partial: Mars 0.38 to 0.56 rewrites the file without the mark
  Complete --> Absent: .mars/ deleted, or that Mars has nothing machine-local to record
```

- **Complete**: ownership comes from `machine.lock`, plus, in version 3, what a pull delivered to disk
  exactly as `mars.lock` records it (`pulled::claim`).
- **Absent or partial beside a version 4 `mars.lock`**: a project with nothing installed syncs as a
  fresh clone. One with installed files stops, because the records of who wrote them are gone
  (`LockError::RecordGone`); `--force` goes on without them.
- **Absent or partial beside version 3**: ownership comes from both files joined, so a pull right then is read as an
  edit of the installed files, and they are kept until the package changes again or
  `mars sync --force`.
