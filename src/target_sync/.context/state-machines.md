# Target sync state machines

The index of all machines is [state-machines/index.md](../../../.context/state-machines/index.md).
The ownership rules this page leans on are in [CONTEXT.md](CONTEXT.md).

## Managed target output

What is at one destination inside a managed target (`.agents/agents/y.md`, a hook or MCP directory),
and whether Mars may write it. A skill has its own machine below. `sync_one_target` walks every outcome and decides per destination. The
five states are read off three inputs and not stored: whether the destination exists
(`surface_ownership::target_dest_exists`), whether the lock holds an installed checksum for
`(target, dest)` (`resolve_copy`, where `PendingDeletion` does not count), and whether the
destination's hash equals the recorded or the desired checksum
(`dest_matches_recorded_or_desired`).

```mermaid
stateDiagram-v2
 [*] --> Absent
 Absent --> Current: copy, record installed checksum
 [*] --> UnownedPresent: a file mars has no record for
 UnownedPresent --> UnownedPresent: skip, warn target-unmanaged-collision
 UnownedPresent --> Current: --force adopts it, records checksum
 [*] --> PendingDeletion: a recorded removal that failed
 PendingDeletion --> PendingDeletion: skip, counts as a collision
 PendingDeletion --> Current: --force reinstalls
 Current --> Current: source unchanged and checksum still matches
 Current --> Diverged: source unchanged, destination edited
 Diverged --> Diverged: skip, warn target-divergent
 Diverged --> Current: mars sync --force or mars repair
 Current --> Current: source changed, overwritten
 Diverged --> Current: source changed, overwritten, warn conflict-overwrite
 Current --> Removed: outcome is Removed and the record allows deletion
 Diverged --> Removed: the record allows deletion, edit is lost
```

An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- `wants_copy` and `managed_dest_is_current_or_stale` (locals of `sync_one_target`) and
  `should_copy_to_target` are three parts of the same decision, evaluated in sequence.
- **A diverged destination is not protected from a source change.** If the canonical `.mars` copy
  changed, the default arm copies over the edit once `should_copy_to_target` allows it, and warns
  `conflict-overwrite` first (`update_replaces_local_changes`; `--force` silences it, as it does
  the `.mars` copy's). The edit is
  preserved only in the `ActionTaken::Skipped` arm, when the source did not change. So "sync keeps
  your edit" means "until upstream changes". `doctor`
  describes this by item kind (agents and skills overwritten, hooks kept); the code's rule is by
  whether the source changed, and hooks go through the merge path, not this one.
- **Removal checks content.** `remove_recorded` deletes an output only while its hash equals the
  record's checksum; an edited one stays, loses its record and is reported (`output-kept`). Empty
  directories the removal leaves are pruned best-effort (`remove_empty_ancestors`): no record
  depends on one, so a directory Mars cannot remove never fails the command.
- **Crash window.** `sync_one_target` writes files (`atomic_copy_file`, `atomic_copy_dir`,
  `skill::write`) and only reports `synced_outputs`; the caller writes the lock afterwards. Killed
  between, the target holds files with no record. A file whose content is what the run would write
  is adopted without a word (`resolve_copy`'s `identical`, computed by `unclaimed_dest_is_desired`);
  one that differs is `UnownedPresent`: a collision warning and a skipped copy. `cleanup_orphans` treats an
  already-absent recorded path as a confirmed deletion, so the reverse half-write (record present,
  file gone) heals on the next run.
- Per-target errors are collected, not propagated (`sync_managed_targets`), so one target's
  failure leaves the others' writes in place with a single lock write at the end.

## Target skill

A skill in a target is the files its package ships (`skill.rs`); anything else in its directory is
the user's and is never written, removed or reported. The copy is a byte copy of `.mars`, or for a
target with skill variants (`.claude`, `.codex` and others) a projection: the tree without
`variants/`, with `SKILL.md` rendered for the harness and any generated sibling (`openai.yaml`).
`skill::classify` reads the state off the shipped files (the copy's, plus what the previous version
shipped, `shipped_before`) and the record, which covers those files only; `SkillDest::action` picks
what `sync_skill` does, and `preview_target_overwrites` runs the same two for `--diff`.

```mermaid
stateDiagram-v2
 [*] --> Absent
 Absent --> Current: write shipped files, record their checksum
 [*] --> Unclaimed: no installed claim
 Unclaimed --> Current: matches, or --force (warn target-unmanaged-adopted)
 Unclaimed --> Unclaimed: differs, skip, warn target-unmanaged-collision
 Current --> Current: shipped files match, dropped ones gone; record only
 Current --> Stale: source changed, or Mars renders it differently
 Stale --> Current: write changed files, remove dropped ones, silently
 Current --> Edited: a shipped file differs from the record
 Edited --> Current: source changed, warn conflict-overwrite
 Edited --> Edited: source unchanged, keep, warn target-divergent
 Edited --> Current: --force, silently
 Current --> Removed: skill dropped or target unlinked; shipped files go, the user's stay
 Edited --> Kept: removal, warn output-kept
```

- **A file the user added is no state.** Every comparison hashes the shipped files only, so an
  added file never makes a copy `Edited`, and a write or removal goes around it. A file the package
  starts shipping under the name of one the user added counts as an edit of a shipped file.
- **`ReplaceEdit` is the one place an edit is lost** (`Edited --> Current` on a source change,
  without `--force`); a step that saves the edit first belongs there. `Stale` and `Edited` differ
  only by the record: a copy that still matches it is Mars's older rendering (a Mars upgrade that
  renders the projection differently), rewritten silently; one that does not was edited.
- **Writes are per file.** `skill::write` writes each changed file atomically (temp names
  `.<file>.*.mars-tmp`, which the next write into the skill sweeps) and then removes the dropped
  ones. A killed first install leaves shipped files with no claim: `Unclaimed { matches }` holds
  while no shipped file there differs from the copy, so it is adopted silently. A killed update
  leaves a mix of old and new files the next run reads as `Edited` against the old record; the
  `.mars` copy is replaced too, so that run sees a source change and replaces the mix with
  `conflict-overwrite`. A file or symlink where the directory belongs is replaced.
- **The previous file list lives in the journal** (`recovery::shipped_before`) until the lock is
  written, so a crash after `.mars` changed still removes the dropped files. A command that
  publishes the lock without a target sync (`unlink`, `resolve`) after such a crash, or a target
  write that fails without one, drops the list: a dropped file then stays as the user's, and a
  plain target reads the old copy as `Edited`.
- **A projection that cannot be prepared only pushes to `errors`.** The item is not installed for
  that target and nothing else is marked.
