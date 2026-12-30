# Lock ownership

Each output is identified by target root and destination. The same source can lower to different bytes on different targets, so canonical diff must compare the `.mars` checksum, and target mutations must use the matching target's claim. See [surface ownership](../../surface_ownership/.context/CONTEXT.md) for the distinction between installed and pending-deletion claims.

One native agent file has one owner. A Mars before 0.54 let two agents with one frontmatter `name` write the same file and record it twice; `settle_shared_agent_files` keeps only the record that matches the file when the lock is loaded, so sync, `unlink` and `doctor` need no rule of their own. A file that matches none is a user's edit, and so is anything there that is not a regular file, which is never opened.

Older v2 item checksums cannot distinguish installed content from deletion tombstones. Loading retains dependencies and aliases but drops item and config-entry claims with a warning; unclaimed files remain local until explicitly adopted. Config entries without recorded emitted content are also dropped because Mars cannot distinguish them from user entries.

Marketplace plugin locks record the marketplace and plugin content identities separately. The content commit is replayed only while the marketplace commit and plugin source still match; otherwise the source must be resolved again. This prevents a changed marketplace entry from pinning content from the previous source.

## Which file decides what

`mars.lock` travels through git. After a pull it describes what a teammate installed, while the files here are still what this machine installed. So the two facts live in different places in memory, whatever file they came from:

| In memory | Read from | Answers |
|---|---|---|
| `LockFile::versions` | `mars.lock` `[dependencies.*]` | which version to install |
| `LockFile::installed` | `machine.lock` | which files and config entries here are Mars's, and the rows of the machine-local layers |
| `InstalledRecords::stand_ins` | `machine.lock` `[stand_ins.*]` | what to install in place of a version this machine can't follow |
| `sync::shared::Shared` | which version `mars.lock` has, and in version 3 its records | what `--frozen` compares and what is written back |

`machine.lock` starts with `complete = true`, which says it holds every record of this machine. An older Mars writes a fixed set of fields, so when it rewrites the file the mark is gone. Without the mark (`read` in `mod.rs`), `installed` is the two files joined by `v3::join`, which is how an older Mars reads them. That case is right until the next pull and wrong after it, and one sync of this Mars ends it. Mars 0.37 and earlier do not know `machine.lock` and leave the mark alone; the record is then stale, not wrong about ownership: a file they changed no longer matches it and is kept as an edit.

`machine.lock` never holds a row for a shared package. An older Mars joins the files with the `machine.lock` value winning, so such a row would undo a pulled upgrade for it.

**Versions only.** Version 4 of `mars.lock` holds the dependency rows and nothing else, so it is the same on every machine. A project has it when its own `mars.toml` has a floor of 0.57.0 (`config::is_portable`), and the next writing command switches it; Mars never raises the floor, because that would lock teammates out on a plain sync. `sync::shared::check` refuses a version 4 file beside a lower floor rather than writing version 3 over it. The caller hands `write` a `SharedLock`: `Keep`, `Versions` or `Records`, and nothing else on the way there asks which version the project has. The user level stays at version 3: one machine reads it.

**Stand-ins.** A row this machine can't follow (an override, an engine requirement, a commit that is gone) is not changed, because the next machine may follow it. What is installed instead goes to `stand_ins`, so the machine keeps its choice across syncs. They are tried only after the shared row, so a pulled version that works here always wins. `LockFile::dependency` answers "what is installed here" and prefers a stand-in; `versions` answers what the project says.

**Committed target directories.** In a project that commits `.claude/` or `.mcp.json`, a pull also replaces the installed files, with bytes `machine.lock` has never seen. `pulled::claim` takes a record of `shared` into `installed` when what is on disk is exactly what that record says, for the same target and path or entry key. Every reader of the lock gets the result, so `sync`, `--diff`, `--frozen`, `doctor` and `unlink` agree. `.mars/` is left out.

A claim covers no more than was checked. A record holds one checksum and no file list. For a skill, `hash::files_covered` finds the files that reproduce it: those the directory's own `.gitignore` files leave, or all of them. A removal takes its list from the same function, so a file outside the checksum is never deleted on its strength. A hook or MCP server directory is claimed only when all its files, ignored ones included, reproduce the checksum: an older Mars replaces and removes a claimed one whole, with the user's files in it. Hook entries are array elements with no key, so they are matched group by group, one record to one copy (`hook_file::take_copy`, which the reconcile uses too), this machine's records first. When some of a teammate's groups are there, the record takes both machines' and the next sync writes one set, leaving an edited group in place with a warning.

**Where the records of `mars.lock` go.** Mars before `complete` finds its ownership in `mars.lock`, so in a project below the floor a sync still writes the records there, byte for byte as before. The code that needs them is `lock::v3` and `sync::v3`, and goes with version 3. Don't let a decision about a file here read them.

**Newer versions.** A file with a version above the one Mars writes for it (`VERSIONS_VERSION` for a project's `mars.lock`, `RECORDS_VERSION` for the others) is `LockError::Newer`: every command refuses it, `repair` included, and leaves it alone. Reading a newer `mars.lock` without being able to write it would let a plain sync turn it back into the old format for everyone who shares the project.

## Splitting by target

A sync plans, writes and removes only the records of the targets it manages (`.mars` always). `InstalledRecords::split_targets` (`lock/targets.rs`) cuts `installed` and `shared` alike into the records that serve those targets and the rest, so no step of the sync can plan, prune or compare against a record outside its targets. The sync cuts the rest again by whether a config file names the target: a named one (retired `.cursor`: every other named target is managed, because `mars.local.toml`'s `targets` adds to the project's) is `carried`, and `InstalledRecords::join` joins it back into the lock the sync writes, after the last comparison; an unnamed one is `dropped`, and `target_sync::removal::remove_served` removes it, as `mars unlink` does. `provided_entries` and `created_files` split and join with the records; `remove_served` restores the pair of a record it puts back. A record serves one target: an item that installs one copy per target (`hook/x@claude`) serves it whole, its `.mars` copy and its no-output record included; any other item's output serves its `target_root`. `write` sorts each item's outputs by `(target_root, dest_path)`, so a split and join changes no byte. A target Mars stopped supporting (`mars_schema::retired::RETIRED_TARGETS`: `.cursor`) is not special: it has no adapter, so `target::keyed_sections` reads the MCP file the retired entry names and `compiler::config_entries::hook_file` its hook file, which is all the removal needs to find what the lock records there.

An item with no outputs is gone, except a hook on a managed target that takes none of it (`hook/<name>@<target>`): it has nothing to write there, and its record is what tells the next sync the loss is not new. `link` and `unlink` do not call `finish`: every item keeps its `.mars` output through them, and only a sync knows which hook records stay. Only `InstalledRecords::finish` prunes, once, after every output change; a reducer that removes an output must not prune items, or it drops that record on any sync that removes a file.

## What a version 3 `mars.lock` leaves out

`InstalledRecords::split_machine_local` picks what a sync writes to `mars.lock`: every record except those of a layer other than the project's (`layer::is_machine_local`: the user level's `_user-*`, a host's `_provided-*`) and those that serve a target `mars.toml` does not name (`config::targets::project_targets`), which only this machine's `mars.local.toml` asked for. `sync::v3::Shared::records_to_write` then adds the project-package items that a machine-local layer displaced here (their `.mars` output only, since nothing else was written), so that a machine with a host's built-ins and one without agree on the item. `machine.lock` holds the item installed in its place.

These are only in `machine.lock` (the user level, which has one file, keeps them in its `mars.lock`):

- `provided_entries`: the config entries a machine-local layer wrote; `sync::finalize` marks them from the selection. Always written, even empty: a machine file without it is Mars 0.38.0's, where every config entry is provided.
- `yielded`: what a sync left out, and why (`machine_local::leave_out`). A `RecordRef::Yielded` is news when it is new or its reason changed.
- `primary`: the project's default agent, from the packages' `[package.primary]`.
- `created_files`: `(target, file)` of each config file Mars created and still has an entry in;
  only those are deleted when Mars's change empties them
  ([config file](../../target/.context/state-machines.md#config-file)). Absent in a file an
  older Mars wrote, which makes every file the user's.

`_self` is a row of `mars.lock` whose items use it. It is worked out as the file is written and stripped as it is read, so a local-only item does not put it there.

## Write order

`write` saves `machine.lock`, whole, and then `mars.lock`. A kill between the two leaves every installed file owned, and the next sync returns to the versions `mars.lock` still names. It also makes the switch to version 4 safe: the records are complete in `machine.lock` before `mars.lock` drops them. The other order would leave new versions beside a record of the old files.

Mars 0.38.0 replaces a whole item with the machine file's copy. A full `machine.lock` has whole items, so it reads one of this Mars's correctly.
