# Conflict and Collision Handling

Mars handles three types of conflicts: naming collisions between sources, unmanaged file collisions, and content conflicts during updates.

## Naming Collisions

Within one source, two items of one name are an error. Across sources, one is installed under
its plain name and the others are left out; Mars never makes up a name.

### Within one source: `DiscoveryCollision`

If one source exposes two items with the same `(kind, name)`, discovery fails with `DiscoveryCollision`. This applies to duplicates found by convention scanning, plugin-manifest declarations, or both. There is no precedence rule inside a source.

### Across sources: the first in order wins

`TargetState::select` (`src/sync/target.rs`) decides every name in one pass, for agents, skills,
bootstrap documents, hooks and MCP servers. Agents, skills and bootstrap documents contend for a
path in `.mars/`; a hook or MCP server contends once per target. The order is
`layer::ClaimOrder` (`src/layer.rs`), best first:

1. the layer (`Layer::rank`): the project's own items, the user level's `.mars-src`, a host's
   bundle, the project's packages, the user level's packages;
2. the package nearest the project (a direct dependency before a transitive one);
3. the earlier entry in `mars.toml`; a transitive package takes the place of the first entry that
   reaches it;
4. the source name, alphabetically.

A plugin build ranks its root package as the project's own.

A reference to a plain name needs no rewriting: an agent or skill that names `planning` gets whichever
`planning` was installed, the project's `.mars-src` copy included.

Each item left out is a `provided-shadowed` diagnostic and a `yielded` record in
`.mars/machine.lock`, which `mars list` and `mars why` read. It is a warning on the sync that first
records it, naming the winner and what the user can write to keep both or to silence it. It is info
when the installed copies would be the same (compared after `[package.tools]` and renames, because one file can install with
different restrictions from two packages), when the user level's `.mars-src` or a host stands in for a package,
or when a host's own item gives way.

One case under a host is a warning: a host's skill wins the name in `.mars/` for every target but is written
only to targets that take the host's skills (`.agy`). If the project also links one that doesn't
(`.claude`), the best other copy that is written there would have been there, so its record names the
targets left without a copy, identical content included. A second host's copy isn't written there
either, so between hosts nothing is lost.

When this machine's own content wins (the user level's `.mars-src`, a host's), a version 3 `mars.lock` still
records the package that would have won without it, so the same package is recorded on every
machine.

Two clashes have no order and stop the sync with a collision error: two items of one source with
one name, and two of the consumer's own `rename`s in one layer to the same name. A package's `rename`
never stops the sync: when one gives an item the name of another from the same source, the item no
package renamed comes first, then the one the nearest package renamed, and the other is left out with
the usual warning.

A project synced by an older Mars, which renamed both sides, can hold `reviewer__a` and `reviewer__b`. Its next sync
installs `reviewer` and removes both, as it does any item a package no longer ships: edited copies
in `.mars/` are saved in `.mars/conflicts/`, and an edited copy in a target stays.

### Keeping both: explicit renames

Explicit renames are applied before the order is, so a renamed item no longer clashes:

```toml
[dependencies.base]
url = "https://github.com/haowjy/meridian-base"
rename = { "agents/coder.md" = "agents/base-coder.md" }
```

An item takes one name. The consumer's own `rename` decides it, or else that of the nearest package
whose `[dependencies]` entry renames the item (steps 2 to 4 of the order above). The user level's
packages are settled the same way among themselves, and nothing at the user level renames a project's
package, so a project's items have the same names on every machine. `mars_schema::selection` decides each item's name (`SelectedItem::renamed`), and sync,
`mars rename`, `mars check`, plugin builds and `selectItems` all read it there.

Only the name in a value counts. An item keeps its kind and installs in that kind's folder, because
nothing looks for it anywhere else: `rev`, `rev.md`, `agents/rev.md` and `custom/rev.md` all make an
agent `agents/rev.md`. When a value writes another folder, each sync says that the folder isn't used
(`rename-folder-unused`), with the line to write instead. Mars 0.54.0 and earlier installed such an
item in that folder, where no harness found it; the next sync moves it. A skill it had at
`custom/y.md` was named `y.md` and is now `y`, and references to `y.md` don't follow.

A value with no usable name stops the sync when it is the consumer's own: a path outside `.mars/`, one
with no name in it (`agents/.md`, `skills/`, `custom/..md`), or a name too long to write (over 250 bytes, or 252 for
an agent). A package's is ignored, and the next package's applies. A package's has to be good on every
machine, so it is also ignored when it isn't a filename on Windows, has a control character, is over
250 bytes, or ends in `__<host>` for any host name: a sync with that host would take the item away.

Each sync lists a package's ignored entries and unused folders in one `package-rename-not-as-written`
warning per package. An entry leaves it when it is fixed or a nearer `rename` of the item, such as the
consumer's own, replaces it. Neither warning is held against the lock: an edit to a path package, or an
upgrade of Mars, can break an entry and change nothing there.

A name a package gives means one item. If its `rename`s give one name to two items of a kind, from one
dependency or two, the first in the file counts and the later is ignored with the same warning, so its
agents' references to that name have one meaning.

A `rename` brings an item into the install only for the agents of the package that wrote it, never for
another package's and never when the consumer excludes the item.

A renamed agent's or skill's `name:` becomes the new name. Each name in the `skills:` and
`subagents:` of an agent or a skill is then settled by the first of these that applies (`RenameIndex`,
`src/sync/rewrite.rs`):

1. The item is from the same package as the agent or skill, or that package wrote a `rename` to the name it
   uses: the reference follows the item to its installed name, even when another `rename` won.
2. Something is installed under the plain name: the reference stays as written.
3. Otherwise it follows the renamed copy, the first in the order above if there are several.

So with `planning` from `other` installed beside `base-planning`, `base`'s items use
`base-planning` and every other item keeps `planning`. Without `other`, they all use
`base-planning`. Which package depends on which makes no other difference.

For an item of the project or its packages, "installed" and "renamed" mean by the project itself:
its own items and its packages, including a copy that this machine's user level or host displaces.
The rewritten item can be committed, and a version 3 `mars.lock` records it, so it must be the same on every machine. One from the
user level or a host counts everything installed here.

A plugin build applies the same
rule to skill names in Markdown bodies too.

### Config references dangled by rename

A rename can leave config-side name
references pointing at an agent or skill name that no longer exists, and so can the name an older Mars gave one side of a
clash (`reviewer__a`). Mars
warns with a `config-rename-dangle` diagnostic for each affected reference:

- `[settings.meridian.fanout].agents` entries
- `[agents.<name>]` overlay keys
- `[skills.<name>]` overlay keys

```
warning: `web-researcher` in [settings.meridian.fanout] of mars.toml no longer matches an installed agent after rename (now: base-researcher); update the config
```

The warning lists the new installed names so the user can update the reference. It is not held
against the lock (the config it names is not in the lock), so every sync and `mars validate`
repeats it until the config is fixed. It fires only when the original name is no longer installed: if
another source still provides the unrenamed name, the reference is left
alone. A name like `reviewer__a` is reported only while two of the project's packages, `a` among them,
offer `reviewer`, counting copies left out; otherwise nothing says it ever meant one. A user-level entry for an agent this project doesn't have says nothing.

## Unmanaged File Collisions

A canonical destination is *unmanaged* when this machine's record (`.mars/machine.lock`) does not
claim it (see [canonical ownership](lock-file.md#canonical-ownership)).

For dependency items, an unmanaged canonical destination with different bytes is skipped with a warning (unless `--force` is used):

```
warning: source `base` collides with 1 unmanaged path in `.mars/`: `agents/custom.md`. Existing content is left untouched. If it is your own copy, move it out of `.mars/` (what you want to keep belongs in `.mars-src/`). If Mars wrote it and lost track of it, `mars sync --force` adopts it, replacing every colliding path and local edits to managed items (saving the edits in `.mars/conflicts/`); preview with `mars sync --force --diff`
```

One line per source lists its colliding paths (three names, then a count; `--verbose` lists all). A path can be the user's own copy, or a file Mars wrote and lost track of (a lock that was reset or an older Mars). A skill held back this way is not also reported as missing from the agents that name it.

A folder can be in the way because an item of Mars's own is still in it: Mars 0.54.0 could put a skill at
`skills/team/a`, where a skill `team` now goes. The sync that moves the old item leaves the new one out
and says to run `mars sync` again (`install-next-sync`); the second sync installs it.

The item is removed from the target state, so the unmanaged file is preserved. This protects user-created local agents and skills from being overwritten.

Selected self items (`.mars-src` or declared-package agents/skills) instead fail
before canonical/native application and lock finalization. The error retains the
selected source and destination and asks the user to inspect and relocate the
destination. Matching bytes do not authorize adoption. `--force` adopts an agent
destination that is a regular file and a skill destination that is a real directory, replacing
it with a `self-adopt` warning; it never adopts a symlink, a path under one, or the wrong shape.
Staging caches may have changed, but outputs and the existing
lock have not. A project hook's destination is the exception: the sync warns, installs the
rest, and leaves the path alone even with `--force`. Native target collisions retain their
separate warning/force policy.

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
Mars keeps it with a `conflict-save-failed` error, and the sync exits 3.

Mars saves your copy when:

- a package update replaces an edited copy, in `.mars/` or in a target (skills, native agent
  files such as `.claude/agents/coder.md`, plain copies);
- `mars sync --force` or `mars repair` replaces an edited copy;
- `mars sync --force` replaces an entry in a shared config file such as `.mcp.json` that you edited
  or that Mars has no record of. It saves the whole file. If the config is a symlink, Mars
  edits the file it points to, so the save holds that file's contents rather than the link;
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
its own files and leaves yours (the directory stays while it holds them). When the package starts
shipping a file under the same name as yours, the skill is not updated there and each sync warns
until you move your file or run `mars sync --force`, which saves it first. If `.mars/`
was deleted since, Mars cannot tell your file from its own: it saves the whole copy and installs
the new version. An edited target copy whose package dropped it is not removed: Mars keeps it with
an `output-kept` warning, so nothing is saved.

In an installed hook or MCP server directory, such as `.claude/hooks/audit/`, a file of yours that its
`.gitignore` rules cover, such as `settings.local` or `__pycache__/`, is not a local change either. An
update moves it into the new version. When the new version ships something at that path, or no longer
ignores it, the package's version goes in and yours is saved in `.mars/conflicts/` with the warning
above. Any other file you add makes the directory an edited copy.

When the package drops the hook or server, or you unlink the target, Mars deletes the directory only
if every file in it is Mars's. If yours are there too, it moves the whole directory:

```
warning: target `.claude`: moved `hooks/audit` to .mars/conflicts/20261208T101500Z/.claude/ instead of deleting, because it may hold files of yours
```

To use your files again after you install the hook again, copy them back from that folder. If the move
fails, the directory stays and the command reports an error. The next sync tries again, and then
always moves the directory, because Mars no longer knows which of its files are its own.

During an update Mars renames the old directory to `.<name>.old` beside it (`.audit.old`). If something
of yours has that name, it is moved to `.mars/conflicts/` first, with the same warning.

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
before and after, and it deletes that record once `machine.lock` covers the change. A sync killed or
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
