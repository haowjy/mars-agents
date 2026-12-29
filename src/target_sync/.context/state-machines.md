# Target sync state machines

The index of all machines is [state-machines/index.md](../../../.context/state-machines/index.md).
The ownership rules this page leans on are in [CONTEXT.md](CONTEXT.md).

## Target destination

What is at one destination inside a managed target, against what Mars writes there now and the
claim the lock holds, and what a sync does with it. One rule (`classify.rs`) covers every copy a
sync installs: a skill (`skill::classify`, below), a plain-copied agent or a hook or MCP directory
(`classify::classify_copy`, which hashes the whole output) and a native agent file
(`TargetDest::of_whole` in `compiler::native_agents`). `TargetDest::action` maps the state, whether
the package changed the item this sync (`classify::package_changed`: `Installed` or `Updated`, not
a kept `.mars` edit) and `--force` to a `TargetAction`; `approve` gives the warnings. `sync_one_target` (a sync and `--diff`), native
emission and `doctor` all read the same states.

```mermaid
stateDiagram-v2
 [*] --> Absent
 Absent --> Current: Write, record the checksum
 [*] --> Unclaimed: no installed claim (none, or a pending deletion)
 Unclaimed --> Current: Adopt: matches what Mars writes, silently
 Unclaimed --> Current: Adopt with --force, warn target-unmanaged-adopted
 Unclaimed --> Unclaimed: Adopt refused, warn target-unmanaged-collision
 Current --> Current: Record, match executable bits, write nothing else
 Current --> Stale: the package changed it, or Mars renders it differently
 Stale --> Current: Write, silently
 Current --> Edited: differs from what the lock records
 Edited --> Edited: KeepEdit (package unchanged), warn target-divergent
 Edited --> Current: ReplaceEdit (package changed, or --force); saved, warn conflict-overwrite
 Edited --> Edited: ReplaceEdit whose save failed, error conflict-save-failed
 Current --> Removed: the record allows deletion
 Edited --> Kept: removal, warn output-kept
```

An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- **`ReplaceEdit` is the one place a user's edit is replaced**, and `approve` saves it first
  (`ConflictSaves::save_or_keep`); a failed save keeps the copy and its record. A forced
  `Adopt { matches: false }` replaces a file Mars has no claim on, unsaved.
- **A kept `.mars` edit is not a package change.** `ActionTaken::Kept` keeps an edited target copy
  (`target-divergent`), as `Skipped` does; only `Installed` and `Updated` replace it.
- **`Stale` and `Edited` differ only by the record**: a copy that still matches it is Mars's own
  older output, rewritten silently. A hook or MCP directory matches when the record's checksum
  covers some of its files (`hash::files_covered`): the rest are the user's, and go into the new
  copy (`user_files`). A symlink, or an entry of the wrong kind, is never Mars's.
- **Removal checks content.** `removal::judge` deletes an output only while it is Mars's (its hash
  equals the record's checksum, for a skill the rules below, or for a hook or MCP directory some of
  its files reproduce the checksum); an edited one stays, loses its
  record and is reported (`output-kept`). Empty directories the removal leaves are pruned
  best-effort (`remove_empty_ancestors`). A failed delete keeps the claim as a pending deletion.
- **Crash window for whole outputs.** Agents and hook or MCP directories are written atomically
  (`atomic_write`, `atomic_install_dir_projected`) and the lock is written afterwards. Killed between, the
  target holds the new copy with no record: `Unclaimed { matches: true }`, adopted silently.
  Killed between the swap's two renames, the target holds nothing and the old copy waits as
  `.<name>.old`; the next sync renames it back first.
  `cleanup_orphans` treats an already-absent recorded path as a confirmed deletion.
- **A hook or MCP directory is deleted only when the recorded checksum covers every file in it**
  (`removal::judge_dir`). With anything else in it, or no checksum (a pending deletion), it is moved
  whole into `.mars/conflicts/` (`ConflictSaves::take`, `conflict-removed`). One rename is both the
  save and the removal, so no state lies between them. Across file systems it is a full copy, then a
  delete. A failed move leaves the directory and a pending deletion.
- **Only an update uses `.<name>.old`** (`user_files::to_carry`), and the name can be the user's. The
  directory there is Mars's only when the recorded checksum covers files in it: then it is put back
  when its place is empty. When the place is taken, the rule above decides whether it is deleted or
  moved. An update killed after its swap leaves the version before the recorded one there, which the
  next update therefore moves.
- **A kill inside a delete leaves part of the directory**, which then reads as edited and is kept.
- Per-target errors are collected, not propagated (`sync_managed_targets`), so one target's
  failure leaves the others' writes in place with a single lock write at the end. Each is an `Error`,
  so the sync then exits 3.

## Target skill

A skill in a target is the files its package ships (`skill.rs`); anything else in its directory is
the user's and is never written, removed or reported. The copy is a byte copy of `.mars`, or for a
target with skill variants (`.claude`, `.codex` and others) a projection: the tree without
`variants/`, with `SKILL.md` rendered for the harness (from the variant or the base body, chosen by
`compiler::variants::select_skill`) and any generated file (`agents/openai.yaml`
on Codex for `model-invocable: false`). Whether a hidden skill is written loadable depends on the
Agents and skills installed (`compiler::skills::kept_loadable`), so a copy can go `Stale` with its package
unchanged. The record covers the shipped files only
(`skill::shipped_hash`). `skill::shipped` starts with the files named by an active
`.mars/pending-targets.json` entry or the projection without generated files. It adds a generated
file only if that reproduces the record. When neither does, as after a pull that replaced the copy
but not `.mars`, the list is the files on disk that reproduce the record (`hash::files_covered`),
if there are such. With `.mars` deleted the projection is the incoming one: a write uses it, and
saves a copy that differs from the record first; a removal deletes only files whose hash is the
record's. An occupied incoming path the previous copy did not
ship blocks the write, unless it already holds what Mars would write or the user runs
`--force`, which saves the copy before replacing it. `before_apply`, removal and `doctor` never ask which Agents were installed: they start
from the copy without a generated file (`skill::installed_basis`) and the record says whether
there was one.

`skill::classify` gives the states above, read per shipped file (`found`: absent, a regular file
and its hash, or anything else, which is never Mars's): `Unclaimed { matches }` when every file
Mars would write is absent or already written; `Current` when every shipped file is what Mars
writes now and every dropped one is gone; under an active `InFlight` entry, `Stale` when every
shipped file is at its recorded before or after hash or what this sync writes (absent allowed where
one of those is absent), else `Edited`; otherwise `Stale` when the shipped files reproduce the
record, else `Edited`.

### The target-write record: `.mars/pending-targets.json`

`pending_targets.rs`. Per `(target, skill destination)`, one entry:

```mermaid
stateDiagram-v2
 [*] --> None
 None --> BeforeApply: apply_plan, before .mars changes (Overwrite or Remove of the skill)
 BeforeApply --> InFlight: sync_one_target, before the first file is written or removed
 None --> InFlight: a Stale rewrite, a ReplaceEdit, or a removal of a claimed copy
 InFlight --> InFlight: a retry rewrites before from disk (classify already accepted it)
 BeforeApply --> None: publish, the lock no longer holds lock_before, or the write completed
 InFlight --> None: publish, the same
 InFlight --> InFlight: a failed write (lock keeps lock_before) or failed removal (pending deletion)
```

An instance of [a marker a crash leaves](../../../.context/state-machines/crash-marker.md).

- **An entry counts only while the lock holds the claim it was made under** (`active`):
  `BeforeApply { lock_before }` while the record's checksum is `lock_before`; `InFlight` while it
  is `lock_before` or the record is a pending deletion. A lock an older Mars or `repair` rewrites
  retires the entry without knowing about it; `recovery::publish` deletes what is no longer active
  and every destination the run finished (`completed`), whose published checksum can equal
  `lock_before`.
- **`BeforeApply` authorizes nothing.** It is the file list `.mars` stops knowing once apply
  replaces it. An active entry is never overwritten by a later plan: the target still holds what
  that entry names.
- **`InFlight` is journaled once per target before any write** (`sync_one_target`), after every
  `ReplaceEdit` of that target is saved: its `before` is the user's edit, so a retry after a crash
  reads the mix as `Stale` and finishes it silently; the edit is already in the saved folder. It
  is also journaled once per removal pass before any delete (`removal::journal_removals`). Only a copy the lock claims gets
  one: a first install is recognized file by file as `Unclaimed { matches }`.
- **Removal of a skill** (`removal::judge`): an active `InFlight` entry decides first (every
  shipped file gone or at its before/after hash is `Own`, else `Changed`), so a removal killed half
  way finishes and an edit made since is kept; then a pending deletion is `Own`; then the shipped
  hash against the record. A retried pending deletion (`finalize::retry_tombstone_removals`) goes
  the same way, so it removes the shipped files only. A skill whose files are unknown (no `.mars`
  copy, no entry) loses the files that reproduce the record, and stays when none do.
- **Writes are per file and never go through a symlinked directory.** `skill::write` removes the
  dropped files first (a case-only rename on a case-insensitive filesystem would otherwise delete
  the file it just wrote), then writes each changed file atomically (temp names
  `.<file>.*.mars-tmp`), then sweeps those temp names from the directories holding shipped files
  only, never walking the user's. A directory on the way that is a symlink fails the write. A file
  or symlink where the skill's directory belongs is replaced.
- **The file is read fail-closed.** A symlink or other non-file, unreadable JSON, `version != 1` or
  a path that leaves the skill fails the command (`LockError::PendingWrite`); `--diff` and
  `doctor` only read it. Unknown fields are ignored, for a later version-1 writer.
- **Known gaps.** A first install whose package changes or drops the skill before the retry leaves its
  partial files as unclaimed. A `.mars` update killed and then updated again upstream before the
  retry reads as a `.mars` conflict (sync's per-path classification).
- **A projection that cannot be prepared only pushes to `errors`.** The item is not installed for
  that target and nothing else is marked.
