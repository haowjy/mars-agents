# Target config-file state machines

Mars shares MCP, plugin and hook config files with the user, so what Mars may change is decided entry by
entry against what the lock recorded. These machines are those entries. The compiler's per-target
pass that drives them is in [config entries](../../compiler/.context/state-machines.md). The
index of all machines is [state-machines/index.md](../../../.context/state-machines/index.md).

## Keyed entry (MCP server, plugin entry, plugin manifest key, plugin hook)

One entry in a target's keyed config file (`.mcp.json`, `.codex/config.toml`;
an `agy` plugin's `.agents/plugins.json`, `.agy/plugin.json`, `.agy/hooks.json`
and `.agy/mcp_config.json`), and whether Mars may overwrite or remove it. The diagrams spell the
codes with `mcp`; each kind's own code replaces it (`plugin-pointer`, `plugin-manifest`,
`hook-entry`). Ownership is the comparison of the entry
on disk with the JSON Mars recorded when it wrote it (`ownership` in `keyed_entries.rs`).
`try_reconcile` in the shared keyed-entries engine runs the whole section: the removal pass removes only `Ownership::Owned` entries,
and the write pass has a four-way decision and keeps the previous record when it does not write,
so a preserved entry keeps its claim. A failed scan keeps every prior record.

```mermaid
stateDiagram-v2
 [*] --> Missing
 Missing --> Owned: write the rendered entry, record emitted_json
 [*] --> Unowned: an entry mars never wrote
 Unowned --> Owned: identical to desired, record without a file write
 Unowned --> Owned: desired and --force, file saved in .mars/conflicts/, warn mcp-unmanaged-adopted
 Unowned --> Unowned: different from desired without --force, warn mcp-unmanaged-collision
 Owned --> Owned: identical to desired, or still equals emitted_json and is rewritten
 Owned --> Edited: user changed the entry after mars wrote it
 Edited --> Owned: --force, file saved in .mars/conflicts/, warn mcp-divergent
 Edited --> Owned: identical to desired, record without a file write
 Edited --> Edited: preserved, warn mcp-divergent
 Owned --> Removed: no longer desired and still equals emitted_json
 Edited --> Edited: preserved, or no longer desired and kept, warn mcp-divergent
```

An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- **The file is deleted only if this reconcile emptied it and Mars created it** (see
  [config file](#config-file)). An untouched empty file, or one the user had first, may be theirs.
- **The file write is atomic through symlinks with permissions preserved** (`Doc::save`,
  `write_through` in `config_doc.rs`). The lock records are written afterwards, by the caller. If
  the file write fails, `reconcile` returns the previous records and `changed: false`, so the next
  sync retries instead of orphaning entries.
- **A takeover needs the save.** The compiler asks `takes_over` first and saves the file that
  `config_destination` resolves for the write, not a link to it. When the save fails it reconciles
  without force, so the entry stays.
- A file that will not parse keeps every prior record and reports one warning; the machine has
  no "unreadable" state of its own and borrows `kept`.
- Persisted: `ConfigEntryRecord.emitted_json` per `<kind prefix><name>` key (`mcp:`, `pointer:`,
  `manifest:`, `hook-entry:`). In memory: `prior`, `kept`,
  `changed`.

## Config file

Whether Mars created one config file it edits in place (a keyed section's file or a hook file), as
`machine.lock`'s `created_files` records it per `(target, file)`. Only a `Created` file is deleted when
a reconcile empties it. `target::still_created` is the one rule, for both engines.

```mermaid
stateDiagram-v2
 [*] --> Absent
 [*] --> Users: there before Mars wrote to it, or no record (older lock, lost machine.lock)
 Absent --> Created: a reconcile writes the first entry
 Created --> Created: still holds one of Mars's recorded entries when loaded
 Created --> Absent: emptied by a reconcile, file deleted
 Created --> Users: holds none of Mars's entries when loaded (deleted and made again)
 Created --> Users: Mars's last entry removed, the user's content stays
 Created --> Absent: deleted by the user, then no entry left to write
 Users --> Users: entries written and removed, the file stays, empty or not
 Users --> Absent: deleted by the user
```

- **No record is the user's.** A file without one is never deleted; nothing infers one from the
  file's contents. A symlink is always the user's too, dangling or not, so Mars writes through it
  and never deletes it. An older Mars that rewrites `machine.lock` drops the field, and its files
  become the user's.
- **The record lives only while Mars has an entry in the file**, so it cannot outlive what made it
  true: a reconcile that leaves no entry of Mars's drops it.
- **A failed write keeps the record as it was**, with the prior entry records.

## Hook entry

One matcher group in a project's hook config file (the `hooks` object of
`.claude/settings.local.json` or `.codex/hooks.json`). Hooks are unkeyed array elements.
The lock's arrays identify recorded groups, and the next rendering identifies groups to adopt.
Defined by `reconcile` in `hook_file.rs`; the single-use removal that reports what it could not confirm is in
[hook-entry removal](../../surface_ownership/.context/state-machines.md).

```mermaid
stateDiagram-v2
 [*] --> Absent
 [*] --> Unowned: a group with no matching record
 Absent --> Recorded: append entries, record emitted_json
 Unowned --> Recorded: matches a desired group, record emitted_json
 Unowned --> Removed: extra matching copy of a desired group
 Recorded --> Recorded: still desired, keep in place when in order
 Recorded --> Diverged: a user edits or deletes a recorded entry
 Diverged --> Diverged: keep the edit, warn config-divergence, reconcile desired groups separately
 Recorded --> Removed: no longer desired and equal to emitted_json
 Removed --> [*]: the event key is dropped when its array empties
```

An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- **Match whole groups.** Object key order does not matter; matcher, handler order and every
  field do. A group containing an additional user handler is not a match.
- **Preserve positions where possible.** Per event, keep the longest prefix of the desired
  sequence already in order, leave nonmatching user groups in their relative order, remove
  surplus matches and obsolete recorded groups, and append the rest of the desired sequence.
  Two desired occurrences of an identical group still get two.
- **Match previous records separately.** Each recorded occurrence consumes one equal group
  on disk, from the end. Missing occurrences produce one `config-divergence` warning per hook.
- **A single load and at most one save.** The file is not rewritten if only the lock changes.
  A retry after a kill between the save and lock publication adopts the desired groups without
  appending duplicates. Removal alone uses the same reconciliation without any desired groups.
- **A malformed file is never overwritten.** `load` validates the shape and refuses anything but
  `hooks: {event: [...]}`.
- Persisted: `ConfigEntryRecord.emitted_json` per `hook:<event>:<name>`.

## Codex hook trust

Whether Codex will run a hook handler. Codex gates every handler on its own trust review, keyed by
position `(event, matcher group, handler index)` and content. Mars owns no trust state and only
infers "this one needs review" from a before and after snapshot. `trust_positions` reads the file
into `(event, group, handler) -> [matcher, handler]`; `untrusted_positions` is the diff; the
consumer is `warn_untrusted` in the compiler's config entries, which emits
`codex-hooks-need-trust`.

```mermaid
stateDiagram-v2
 [*] --> Trusted: handler unchanged at the same position
 [*] --> NeedsReview: a new handler, or one that moved or changed
 NeedsReview --> Trusted: user runs /hooks in Codex, reviews and trusts it
 Trusted --> NeedsReview: an earlier entry was removed, so indices shift
 NeedsReview --> [*]: Codex skips the handler until then
```

- **The transition to `Trusted` happens outside Mars.** `trust_positions` and
  `untrusted_positions` are observations. Only events the target's `reads` predicate accepts are
  counted, because Codex ignores other keys.
- **"Untrusted" is a positional diff.** Restructuring an unrelated earlier hook re-flags every
  later handler even though nothing changed for the user.
- Nothing is on disk. A killed sync leaves whatever the file has, and the next sync's before and
  after diff reports the same handlers again.
