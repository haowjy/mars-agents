# An ownership record

Mars overwrites or deletes only what it installed and recorded; people keep their own files in the
same directories. So before touching a file or a config entry Mars asks what proves it wrote
it, and the proof is a record: a lock output record with a checksum, the exact JSON it emitted
for a config entry, or a hash in the plugin marker. The lock's records are this machine's own, in
`.mars/machine.lock`; a version 3 `mars.lock` also holds a copy, which may be a teammate's.

```mermaid
stateDiagram-v2
  [*] --> Absent: no file, no record
  Absent --> Owned: write the bytes, record the checksum
  [*] --> Unowned: a file with no record
  Unowned --> Unowned: skip and warn
  Unowned --> Owned: --force adopts it
  Owned --> Owned: bytes still match the record, safe to overwrite
  Owned --> Diverged: bytes differ from the record
  Diverged --> Diverged: skip and warn
  Diverged --> Owned: --force, or the source changed
  Diverged --> Owned: a pull put there exactly what mars.lock records
  Unowned --> Owned: a pull put there exactly what mars.lock records
  Owned --> Tombstoned: removal not confirmed
  Tombstoned --> Absent: removal confirmed
  Tombstoned --> Owned: installed again, or --force
```

The rules that go wrong in practice:

- **Bytes are written before the record, so a kill leaves an unowned file.** The next run reads it
  as someone else's, skips it and warns; the user has to `--force` to adopt files they never
  wrote. The reverse half-write, a record with no file, heals: an absent recorded path counts as a
  confirmed deletion.
- **A tombstone grants deletion only.** It never authorizes an overwrite, or bytes that appeared
  after a failed removal would be replaced.
- **A pulled file counts as owned only on an exact match** with the record a version 3 `mars.lock` holds for
  the same target and path or entry key, and never in `.mars/` (`src/lock/v3/pulled.rs`). The claim
  covers what the checksum covers and the hook groups that are there, nothing beside them.
- **The record is scoped by `(target_root, dest_path)`.** A `.mars` record never authorizes a
  `.claude` change.
- **Two predicates count different proofs** (`LockIndex` for canonical `.mars` ownership,
  `surface_ownership` for target-directory copy/delete authority). Do not merge them; see
  [invariants](../invariants.md).
- **Divergence is judged against what Mars would write now or wrote before.** A file matching
  either is current. A file matching neither is the user's edit, kept until the source changes.
- **Config entries are matched by content, not by name**, so a user edit of one entry is a
  divergence and the rest of the file is untouched. A config entry equal to the desired rendering
  is adopted even without a record; merge hook files drop surplus matching groups.

## Instances

| Machine | The proof |
|---|---|
| [Lock output record](../../src/lock/.context/state-machines.md) | `OutputState` with an installed checksum |
| [Managed target output](../../src/target_sync/.context/state-machines.md) | the lock's installed checksum for `(target, dest)` |
| [Native agent files](../../src/compiler/.context/state-machines.md) | the lock's per-output checksum, outside target sync |
| [Hook and MCP config entries](../../src/compiler/.context/state-machines.md), [MCP server entry](../../src/target/.context/state-machines.md), [hook entry](../../src/target/.context/state-machines.md) | `emitted_json` per entry |
| [Generated root files](../../src/build/.context/state-machines.md) | hashes in the plugin marker |
| [Target claim](../../src/cli/.context/state-machines.md) | outputs recorded before `settings.targets` |
