# Conflict and Collision Handling

Mars handles three types of conflicts: naming collisions between sources, unmanaged file collisions, and content conflicts during updates.

MCP server and hook name collisions are resolved separately — see [mcp-and-hooks.md](../config/mcp-and-hooks.md#collision-resolution).

## Naming Collisions

Mars treats within-source duplicates as errors. Across dependency sources, Mars
keeps both colliding items by making their installed names explicit.

### Within one source: `DiscoveryCollision`

If one source exposes two items with the same `(kind, name)`, discovery fails with `DiscoveryCollision`. This applies to duplicates found by convention scanning, plugin-manifest declarations, or both. There is no precedence rule inside a source.

### Across sources: auto-rename both

If two dependency sources would install an agent or skill to the same destination
path, sync auto-renames both colliders by appending `__{source_name}` to the
installed name:

- `agents/coder.md` from `base` → `agents/coder__base.md`
- `skills/planning` from `team` → `skills/planning__team`

A `/` in the source name (a `--plugin` dependency is `<repo>/<plugin>`) becomes `-` in the
suffix, so the installed name stays one path segment: `skills/brand-guidelines__skills-example-skills`.
Two dependencies whose names differ only in where a `/` or `-` falls (`a/b-c`, `a-b/c`) get the
same suffix; the sync stops with a collision error, and naming one dependency differently in
`mars.toml` resolves it.

Mars emits an `auto-rename-collision` warning for each automatic rename, on the sync that
installs or changes the renamed item; an unchanged sync is silent. Agent
frontmatter `name:` follows the installed filename. References are rewritten in
scope: `skills:` references follow renamed skills, and `subagents:` references
follow renamed agents from the same source or that source's dependency graph.

To choose custom names or prevent auto-renaming, add an explicit dependency
rename in `mars.toml`; explicit renames are applied before collision detection:

```toml
[dependencies.base]
url = "https://github.com/meridian-flow/meridian-base"
rename = { "agents/coder.md" = "agents/base-coder.md" }
```

Explicit agent and skill renames receive the same treatment: dependent agent
frontmatter uses the installed name, and a renamed agent's own `name:` matches
its installed filename. A renamed agent no longer answers to its old name.

### Config references dangled by rename

A rename (explicit or collision auto-rename) can leave config-side name
references pointing at an agent or skill name that no longer exists. Mars
warns with a `config-rename-dangle` diagnostic for each affected reference:

- `[settings.meridian.fanout].agents` entries
- `[agents.<name>]` overlay keys
- `[skills.<name>]` overlay keys

```
warning: `web-researcher` in [settings.meridian.fanout].agents no longer
matches an installed agent after rename (now: web-researcher__base,
web-researcher__team); update the config
```

The warning lists the new installed names so the user can update the reference. It is not held
against the lock (the config it names is not in the lock), so every sync and `mars validate`
repeats it until the config is fixed. It fires only when the original name is no longer installed — if
another source still provides the unrenamed name, the reference is left
alone.

## Unmanaged File Collisions

A canonical destination is *unmanaged* when Mars does not own it: `mars.lock` does not claim it and
`.mars/provided.lock` does not list it (see [canonical ownership](lock-file.md#canonical-ownership)).
A destination either record owns is replaced by the item that wants it, so a package skill wins a
provided skill's directory on every machine.

For dependency items, an unmanaged canonical destination with different bytes is skipped with a warning (unless `--force` is used):

```
warning: source `base` collides with 1 unmanaged path in `.mars/`: `agents/custom.md`. Existing content is left untouched. If it is your own copy, move it out of `.mars/` (what you want to keep belongs in `.mars-src/`). If Mars wrote it and lost track of it, `mars sync --force` adopts it, replacing every colliding path and local edits to managed items (saving the edits in `.mars/conflicts/`); preview with `mars sync --force --diff`
```

One line per source lists its colliding paths (three names, then a count; `--verbose` lists all). A path can be the user's own copy, or a file Mars wrote and lost track of (a lock that was reset or an older Mars). A skill held back this way is not also reported as missing from the agents that name it.

The item is removed from the target state, so the unmanaged file is preserved. This protects user-created local agents and skills from being overwritten.

Selected self items (`.mars-src` or declared-package agents/skills) instead fail
before canonical/native application and lock finalization. The error retains the
selected source and destination and asks the user to inspect and relocate the
destination. Matching bytes do not authorize adoption; `--force` does not bypass
this self guard. Staging caches may have changed, but outputs and the existing
lock have not. Native target collisions retain their separate warning/force policy.

`mars repair` runs one forced pipeline pass; it has no special
collision-removal retry loop. A corrupt lock is treated as empty in memory
while its on-disk bytes are preserved until successful finalization. Recovery
halts before compilation and materialization if removed-schema hook content is
unreadable.

## Content Conflicts

When both the source and local disk have changed for a managed item, source always wins — Mars overwrites the local file with the new source content and emits a warning.

### Diff Matrix

| Source changed? | Local changed? | Action |
|---|---|---|
| No | No | Skip (unchanged) |
| Yes | No | Update (clean overwrite) |
| No | Yes | Keep local modification |
| Yes | Yes | **Source wins** — overwrite + warning |

"Local changed" is determined by comparing the current disk hash against `installed_checksum` in the lock file. "Source changed" compares the new source hash against `source_checksum` in the lock.

### Saved copies

Before Mars replaces or removes a copy you edited, it saves your version under the store, in one
folder per sync:

```
.mars/conflicts/<YYYYMMDDTHHMMSSZ>/<target>/<path>
```

`<target>` is `.mars` for the store's own copy, or the linked target (`.claude`, `.codex`, ...).
A target named by a path is kept as one folder name, with `/` and any character other than
letters, digits, `.`, `_` and `-` written as `%XX`: `custom/sub` is saved under `custom%2Fsub/`
and `/home/me/agents` under `%2Fhome%2Fme%2Fagents/`. The time is UTC; a second sync in the
same second gets `-1`, `-2` after it. At the user level the folder is `~/.mars/conflicts/`. Mars
keeps the newest 10 folders and deletes older ones after a save succeeds. To bring an edit back,
diff the saved file against the installed one; to make it last, move the change into `.mars-src/`.

The save copies what is there without following links: a symlink is saved as a symlink (on
Windows it is skipped), so a link to a folder outside the item saves the link, not that folder.
A FIFO, socket or device file inside a skill is skipped. An edited item that is itself none of a
file, a directory or a symlink (a FIFO where `agents/coder.md` belongs, say) can't be saved, so
Mars keeps it with `conflict-save-failed`.

Mars saves your copy when:

- a package update replaces an edited copy, in `.mars/` or in a target (skills, native agent
  files such as `.claude/agents/coder.md`, plain copies);
- `mars sync --force` or `mars repair` replaces an edited copy;
- a package drops an item whose `.mars/` copy you edited, and Mars removes it.

If the save fails (a read-only `.mars/conflicts/` or an unreadable file, say), Mars leaves your
copy where it is, and the older saved folders stay: a failed save of a `.mars/` copy stops the
sync before it writes anything, and a target copy is kept with a warning while the rest of the
sync goes on. `mars sync --diff` saves nothing and says it would.

### Warning

Mars emits a `conflict-overwrite` warning when it replaces an edited copy, one line per target,
naming the folder that holds your version:

```
warning: target `.claude` has 1 item with local modifications — overwriting with upstream: `skills/planning`. Your edited copy is saved in .mars/conflicts/20261208T101500Z/.claude/; lasting changes belong in `.mars-src/`
```

and `conflict-removed` when it removes one the package dropped:

```
warning: target `.mars` had 1 item with local modifications that their package no longer ships, removed: `skills/other`. Your edited copy is saved in .mars/conflicts/20261208T101500Z/.mars/; lasting changes belong in `.mars-src/`
```

`mars sync --diff` prints both before anything is written, saying sync would save your copy.
Both agents and skills use the same strategy: source wins, no merge attempted.

A linked target such as `.claude` follows the same matrix for the copy Mars installed there:
"local changed" compares that copy with the `installed_checksum` its own record holds.

A file you added inside an installed skill directory, such as `.claude/skills/planning/notes.md`,
is not a local change: Mars never installed it, so every sync leaves it where it is and says
nothing about it. An update writes the files the package ships and removes the ones a newer
version no longer ships; when the package drops the skill or you unlink the target, Mars removes
its own files and leaves yours (the directory stays while it holds them). The exception is a file
the package starts shipping under the same name as yours: the package's file replaces it, after
the save above. An edited target copy whose package dropped it is not removed: Mars keeps it with
an `output-kept` warning, so nothing is saved.

An edited target copy whose package did not change it is kept, with a warning on each sync that
it no longer follows Mars:

```
warning: target `.claude` has 1 item edited after Mars installed it: `skills/planning`. Mars keeps your copy, so it gets none of Mars's rendering fixes until you drop the edit, and a package update to an agent or skill replaces the edit (an edited hook stays). Run `mars sync --force` or `mars repair` to drop it; to keep the change, move it into `.mars-src/`
```

This holds for every copy Mars installs in a target: skills, native agent files
(`.claude/agents/coder.md`, `.codex/agents/coder.toml`), copied agents (`.agents/agents/coder.md`)
and hook or MCP server directories, and `mars sync --diff` prints the same warnings. Only an install
or update from the package replaces the edit: when you edited the `.mars/` copy too and sync keeps
it (`kept … locally modified`), the target copy is kept as well. A copy Mars rendered with an older
version, still byte-for-byte what it recorded, is not an edit: the next sync rewrites it without a
word.

### Force Flag

`--force` replaces every edited copy, in `.mars/` and in targets, including ones whose package
did not change them (`LocalModified`, `target-divergent`). It saves each first and warns the same
way.

### Resolving Conflict Markers

If a file contains conflict markers from a manual edit or a legacy sync, `mars resolve` (deprecated, removed in the next minor release: [what changed](../config/retired-keys.md#mars-resolve)) clears them once you've resolved the markers by hand. Run `mars sync` instead to reinstall the source:

```bash
# Edit the file to fix markers
vim .agents/agents/coder.md

# Mark as resolved
mars resolve agents/coder.md

# Or resolve all at once
mars resolve
```

If conflict markers are still present, `mars resolve` reports the file as still conflicted and exits with code 1.

## Exit Codes

`mars resolve` exits with code 1 when unresolved conflicts remain. Use `mars list --status` to see which items are conflicted, or `mars doctor` to check for conflict markers.

### Interrupted target writes

Mars writes a skill into a target one file at a time, around the files you added there. Before it
starts, it records in `.mars/pending-targets.json` which files it shipped there and what each held
before and after, and it deletes that record once `mars.lock` covers the change. A sync killed or
failed half way (a crash, a permission error, a file open on Windows) is finished by the next sync
without a warning: a file at either version is Mars's own half-done work, not your edit. A file you
changed after the interruption still is an edit and is handled as above. If you remove the record
by hand, a half-written skill reads as edited.

An edit the interrupted sync was replacing was saved before Mars started writing, so it is
already in `.mars/conflicts/`. The next sync finishes the write without saving or warning again,
and the interrupted sync may have died before it printed the warning: look in `.mars/conflicts/`
after a sync that did not finish.

### Interrupted canonical writes

Valid `.mars/pending-canonical.json` intent lets sync recover matching regular
canonical outputs before checking self collisions. This is not byte-equality
adoption: the path must have been recorded before Mars wrote it. Without that
evidence, identical unowned self bytes remain protected. See
[lock write recovery](lock-file.md#interrupted-canonical-installs).
