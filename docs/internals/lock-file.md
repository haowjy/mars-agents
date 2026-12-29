# Lock File

`mars.lock` is the ownership registry for the items packages install. It records what Mars installed, where it came from, and what the content looked like. This file is committed to version control.

## Canonical Ownership

A destination under `.mars/` is **Mars-owned** when the loaded lock (`mars.lock` merged with
`.mars/machine.lock`) has an `installed` output row with `target_root = ".mars"` and that
`dest_path` (`LockIndex::contains_installed_output`).

This is the one rule every canonical "may Mars overwrite or delete this?" decision applies —
dependency collisions and project-local (`_self`) items. Sync's side is described in
`src/sync/AGENTS.md`. Ownership is about who may act, not about what the bytes are: a directory a
package replaced and a crash left before the lock write is still Mars-owned.

Linked targets have their own per-target records (below).

## Two files

`mars.lock` is committed and shared. `.mars/machine.lock` (the same schema, never committed) holds
what only this machine has: every record of a source from another layer (the user level's
`_user-*`, a host's `_provided-*`; see [The user level](../cli/user-level.md#in-a-project)),
and every record that serves a target `mars.toml` does not name, which only this machine's `mars.local.toml` asked for. A teammate
never sees those records, so their sync neither warns about nor removes them.

- **Which file.** A record goes to `mars.lock` when it is shared (a shared item's `.mars` output,
  dependencies, records of a target `mars.toml` names) and to `machine.lock` otherwise: an item
  installed once per target, such as `hook/x@agy`, goes whole to its target's file, `.mars` copy
  included. Every writer (`sync`,
  `link`, `unlink`, `resolve`) writes through `lock::write`, given the targets `mars.toml` names.
- **Joining.** Loading joins the files per output and per config entry, not per item: a skill's
  `.mars` output stays in `mars.lock` and its output on a local-only target is in `machine.lock`.
  A record both files hold takes the `machine.lock` value, and the next write collapses the pair.
- **Moving.** Naming a target in `mars.toml` moves its records to `mars.lock` on the next write,
  and naming it only in `mars.local.toml` moves them back. The write is ordered so a kill leaves a
  record in both files, never in neither.
- **`provided_entries`.** `machine.lock` lists the config entries the user level's or a host's
  content wrote (the name predates the user level), because
  a local-only target's entries sit in the same file and must follow their target when it moves.
  Mars 0.38.0 wrote `machine.lock` without the list; there every config entry is provided.
- **A host's `exclude`.** A `[dependencies._provided-<host>]` row lists the bundle items the host
  left out (`mars sync --exclude-provided`), sorted, so a plain sync replays them; the key is absent
  when the list is empty, and never appears in `mars.lock`. Mars before 0.47 ignores it and drops
  it when it rewrites the file.
- **`yielded`.** `machine.lock` lists each item the sync did not install because another source
  provides its name, or did not write because its entry would go in a file that can be committed
  (the user level's own list is in its `mars.lock`): `kind`, `target`, `name`, `source` and `why`. `mars list` and
  `mars why` read it, and a sync warns about a record only when it is new or its reason changed.
  An older Mars ignores the list.
- **`primary`.** `machine.lock` records the project's default agent (`agent`, its installed name, and
  `source`), which the sync works out from each package's `[package.primary]`; `mars list --json`
  reads it. It is not in `mars.lock`, because the user level's packages take part in it: two machines
  can differ, and `mars sync --frozen` has nothing to compare. The user level's own is in its
  `mars.lock`. An older Mars ignores the table and drops it when it rewrites the file, and the next
  sync of this version writes it again.
- **Older Mars.** Mars 0.38.0 reads `machine.lock` too, but replaces a whole item with the
  machine file's copy. A skill that has a local-only output then loses its `.mars` output in memory,
  and 0.38.0's sync stops with `blocked by unmanaged destination` until `mars sync --force`.
  Nothing on disk is lost, and the next sync of this version restores the two files. Mars 0.40.0
  does not know the user level: its sync of a project removes the `_user-*` items as orphans
  (only what Mars installed, unedited), and the next sync of this version installs them again.

## `.mars/ignore-rules.json`

A machine-local sidecar under `.mars/` (never committed; covered by `.mars/.gitignore`) keyed by
canonical destination path (`skills/<name>`, `hooks/<target>/<name>`, `mcp/<target>/<name>`,
`bootstrap/<name>`). For each installed directory item, it stores:

- `item_rel` and `ancestor_ignores`: the `.gitignore` files from the source repository (or package)
  root down to the item's parent directory, because an installed copy under `.mars/` no longer sits
  under those ancestor folders.
- `shipped`: the sorted list of item-relative POSIX paths the package shipped for that item.

Sync reads the sidecar once at startup, carries updates in memory through target sync, and writes it
atomically once during finalization alongside `mars.lock`, pruning entries for removed items.
`list`, `doctor`, `resolve`, and target removal read it to evaluate the same ignore rules. Installs
without `.mars/ignore-rules.json` first hash the whole installed directory against `mars.lock`; if
that differs, Mars falls back to `.gitignore` files inside the installed directory and writes the
sidecar on the next sync.

## Format

The rest of this page describes `mars.lock`. TOML format with deterministically sorted keys for clean git diffs.

```toml
version = 3

[dependencies.base]
url = "https://github.com/haowjy/meridian-base"
version = "v1.2.0"
commit = "abc123def456"

[dependencies.local]
path = "/home/dev/my-agents"

[dependencies."skills/pdf-tools"]
url = "github.com/anthropics/skills"
commit = "abc123def456"
plugin = "pdf-tools"

[dependencies."skills/pdf-tools".content]
url = "github.com/acme/pdf-tools"
subpath = "plugin"
commit = "789fed012345"

[dependency_model_aliases.fast]
harness = "codex"
model = "gpt-5"

[items."agent/coder"]
source = "base"
kind = "agent"
version = "v1.2.0"
source_checksum = "sha256:aaa111..."

[[items."agent/coder".outputs]]
target_root = ".mars"
dest_path = "agents/coder.md"
state = "installed"
installed_checksum = "sha256:bbb222..."

[[items."agent/coder".outputs]]
target_root = ".codex"
dest_path = "agents/coder.md"
state = "pending-deletion"

[items."skill/review"]
source = "base"
kind = "skill"
version = "v1.2.0"
source_checksum = "sha256:ddd444..."

[[items."skill/review".outputs]]
target_root = ".mars"
dest_path = "skills/review"
state = "installed"
installed_checksum = "sha256:eee555..."
```

## Schema

### Top Level

| Field | Type | Description |
|---|---|---|
| `version` | integer | Schema version (`3` is current; a `2` is read for its dependencies only) |
| `dependencies` | table | Resolved source entries |
| `dependency_model_aliases` | table | Dependency-only model alias winners (declaration-order merge) |
| `items` | table | Logical items with source checksums and per-target output records |

### `[dependencies.<name>]`

Resolved provenance for each source. Built from the resolved dependency graph, not copied from config.

| Field | Type | Present when | Description |
|---|---|---|---|
| `url` | string | Git source | Git URL |
| `path` | string | Path source | Canonical local path |
| `version` | string | Tagged git source | Resolved version tag (e.g., `v1.2.0`) |
| `commit` | string | Git source | Resolved commit hash |
| `plugin` | string | Marketplace plugin | The plugin installed from the marketplace at this source; `url`, `version` and `commit` are then the marketplace's own |
| `content` | table | Marketplace plugin | Where the plugin's files came from (below) |

`[dependencies.<name>.content]` has `url`, `subpath` and `commit`, each present when it applies. A plugin in the marketplace's own repository repeats the marketplace's `url` and `commit` and has its path as `subpath` (none for a plugin at the root); with a marketplace at a local `path`, such a plugin has only its `subpath`. A plugin in another repository records that repository, the `git-subdir` path, and the commit fetched. `plugin` and `content` are absent from every other dependency, so locks without marketplace plugins are unchanged and still `version = 3`.

### `[items."<kind/name>"]`

Each item key is the logical item identity (e.g., `agent/coder`, `skill/review`).

| Field | Type | Description |
|---|---|---|
| `source` | string | Dependency name that provided this item |
| `kind` | string | `"agent"` or `"skill"` |
| `version` | string? | Version from the source's resolved graph node |
| `source_checksum` | string | SHA-256 of the item as the package provides it after preparation (see below) |
| `append_instructions` | string or string[]? | Agents only: the text packages append to it with [`[package.agents.<name>]`](../config/mars-toml.md#extend-a-dependencys-agent-packageagentsname), composed over all of them. Launches and native files read it here, as the lowest layer under the config files |
| `outputs` | array | Per-target materialized outputs |

### `[[items."<kind/name>".outputs]]`

Each output is one path Mars materialized under one target root.

| Field | Type | Description |
|---|---|---|
| `target_root` | string | Target directory, such as `.mars`, `.codex`, `.pi`, or `.agents` |
| `dest_path` | string | Destination path relative to `target_root` |
| `state` | string | Lifecycle claim: `"installed"` or `"pending-deletion"` |
| `installed_checksum` | string | SHA-256 of what Mars wrote; present only when `state = "installed"` |

An installed record asserts both path ownership and the installed bytes. A
pending-deletion record asserts only the authority to retry removal; it does
not claim that the current bytes were installed by Mars.

## Dual Checksums

Each item tracks two checksums:

- **`source_checksum`**: Hash of the content as the package provides it once Mars has prepared it as [schema v1](../config/schema-v1.md): a foreign layout is hashed after translation, so the bytes are not always the authored file's. It is taken before renames rewrite references. Used to detect when the source has changed (new version, upstream edit).

- **`installed_checksum`**: Hash of what Mars actually wrote to one output. May differ from `source_checksum` when frontmatter rewriting or native-target lowering occurred. Used to detect whether that exact output changed locally.

This dual-checksum design enables the [conflict diff](conflicts.md#diff-matrix):
- Source changed? → compare new source hash against `source_checksum`
- Local changed? → compare current disk hash against the `installed_checksum` for the same `(target_root, dest_path)`

## Checksums

Checksums use the format `sha256:<hex>`. For agents (single files), this is the SHA-256 of the file content. For directory items (skills, hooks, MCP servers, bootstrap docs), `source_checksum` is a deterministic hash of the prepared directory tree; canonical `.mars` and linked-target hook/MCP `installed_checksum` hashes include every shipped file plus any unignored local file while skipping unshipped runtime files matched by a covering `.gitignore`. A linked target skill's `installed_checksum` covers only the files Mars shipped, so files the user adds beside them do not make the copy look diverged.

## The `_self` Source

Project-local items in `.mars-src/` and a declared package's own agents and skills appear in the lock under `source = "_self"`. `_self` is the reserved synthetic source name for all items provided by the current project. The `_self` dependency entry uses `path = "."` to indicate the local project.

`[package]` is not required for `_self` items to appear in the lock — any project with content in `.mars-src/` will have them after sync.

```toml
[dependencies._self]
path = "."

[items."skill/local-skill"]
source = "_self"
kind = "skill"
source_checksum = "sha256:..."

[[items."skill/local-skill".outputs]]
target_root = ".mars"
dest_path = "skills/local-skill"
state = "installed"
installed_checksum = "sha256:..."
```

## Lock v3 lifecycle and per-target outputs

Current locks use `version = 3`. Items are keyed by stable id (e.g. `agent/coder`) and may have multiple `[[items."…".outputs]]` rows:

| Field | Description |
|---|---|
| `target_root` | Target directory Mars wrote to (e.g. `.mars`, `.claude`, `.agents`) |
| `dest_path` | Path relative to that target root |
| `state` | `"installed"` when Mars confirms its bytes are present; `"pending-deletion"` when removal remains to be retried |
| `installed_checksum` | SHA-256 of content at that target path; present only for installed records |

Mars may delete a path in a linked target only when the previous lock contains
a matching `(target_root, dest_path)`. Overwriting existing content additionally
requires an installed checksum claim; pending deletion authorizes only another
removal attempt. The same `dest_path` under `.mars` does not imply ownership
under `.claude`.

The same rule applies to divergence checks for installed records. Canonical sync diff compares `.mars/` disk content only with installed `.mars` output records. Linked/native targets may have different compiled bytes and different `installed_checksum` values for the same relative `dest_path`. Pending-deletion records retain deletion authority without participating in checksum comparison. See `src/lock/.context/CONTEXT.md` and `src/target_sync/.context/CONTEXT.md`.

A version 2 lock (Mars 0.11 and earlier) cannot say whether an output's checksum is
installed content or a retry tombstone, so Mars reads only its dependencies and model
aliases, drops the items and config entries with a `lock-v2-dropped` warning, and
removes nothing. Installed files then count as local content until `mars sync --force`
adopts them. A config-entry record without `emitted_json` is dropped the same way
(`lock-config-entries-dropped`).

## Building the Lock

The lock is rebuilt on every sync from two inputs:

1. **Resolved graph** provides source provenance (URL, version, commit) for dependency entries
2. **Apply outcomes** provide checksums for item entries

Items are categorized by their apply action:

| Action | Lock behavior |
|---|---|
| Installed / Updated | New item entry with computed checksums |
| Kept (local modification preserved) | Carried forward from old lock |
| Skipped | Carried forward from old lock |
| Removed | Excluded from new lock |
| Installed (`_self`) | New item entry with computed checksums |

## Absent Lock File

When `mars.lock` doesn't exist, Mars treats it as empty. The first `mars sync` or `mars add` creates it. A missing lock is not an error.

## Corrupt Lock File

If `mars.lock` fails to parse, Mars reports a `LockError::Corrupt` and suggests running `mars repair`. Repair treats the lock as empty in memory and rebuilds from `mars.toml` plus dependencies. The corrupt on-disk bytes remain untouched unless the complete pipeline succeeds and atomically finalizes the rebuilt lock; a recovery halt or other failure preserves them for diagnosis.

## Atomic Writes

The lock file is written atomically via tmp+rename to prevent corruption from interrupted writes. Keys are sorted (by `IndexMap` insertion order, which the build function ensures is sorted) for deterministic output.

## Interrupted Canonical Installs

Before writing new canonical outputs, sync records their expected checksums and
source provenance in `.mars/pending-canonical.json` (journal version 1). It also
records a checksum of the prior `mars.lock`, or its absence. Entries are keyed
by canonical output path, with at most current/planned versions per path. The
same identity validation runs before writing and after reading intent. A custom
output cannot equal, contain, or fall beneath the journal path, including its
case and trailing-dot/space aliases on case-insensitive or Win32 filesystems.
These spellings are reserved on every platform for checkout portability. The journal is
write intent, not an installed ownership claim; `mars.lock` remains version 3.
`.mars/pending-targets.json` is reserved the same way: it records target skill writes in progress
([interrupted target writes](conflicts.md#interrupted-target-writes)). A Mars that predates it
ignores it, and an entry stops counting once `mars.lock` no longer holds the claim it was made
under, so an older Mars or `mars repair` rewriting the lock retires it.

An apply error or process interruption can leave completed outputs without a
final lock. On retry, Mars recovers only journaled regular outputs matching the
recorded bytes. It rejects changed outputs and symlinks, including ancestor links.
Recovery doesn't require `mars.lock` to be the one the journal was written under:
a lock that changed since (a `git pull`, a merge, or a corrupt lock that `mars repair`
rebuilds) recovers the same way. The journal still records that lock's checksum
for older builds, which refuse when it differs. A recovered output is owned like
any other, so the same run removes it if the config no longer targets it. Existing
published lock claims take precedence when interruption happened after lock
publication but before journal cleanup.

Recovery stays in memory until finalization. On retry, the journal retains the
verified current version alongside any planned replacement, so another failure
on either side of the write remains recoverable. Repeated destination moves
retain every unfinished output path, not just the most recent item name. Old
canonical claims survive until removal is confirmed; finalized lock records
exclude those removed paths even when the new path needs no rewrite. An installed
recovery replaces same-path pending deletion without duplicating authority. The lock is not checkpointed
early: failed repair still preserves corrupt lock bytes. Successful finalization
removes the journal after writing the lock. Dry-run does not publish recovery; `--frozen` refuses pending ownership recovery
until an ordinary sync publishes it. No-op sync creates no journal.

Keep the journal when retrying. If bytes have changed, inspect and relocate the
conflicting output rather than forcing adoption. A corrupt journal requires
preserving and inspecting the recovery evidence; do not delete the ownership
registry. This does not retroactively recover pre-journal crashes or journal
native/config writes; those remain separate recovery boundaries.
