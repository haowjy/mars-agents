# CLI state machines

Most of the CLI is argument parsing and a call into the sync, resolve or build pipeline. The
machines here are the commands that carry a multi-step change of their own: which project a
command runs against, claiming and releasing a target, adopting a file, resolving conflicts,
releasing and scaffolding. Two authorities sit outside this page and are named once: the lock
(`OutputState`, `ConfigEntryRecord.emitted_json`; see [lock](../../lock/.context/state-machines.md))
and surface ownership (`resolve_copy`; see
[surface ownership](../../surface_ownership/.context/CONTEXT.md)). The index of all machines is
[state-machines/index.md](../../../.context/state-machines/index.md).

## Project resolution

How `mars` decides the root for a command. Each command is placed once, in `Shape::of`: whether
it opens a root (`opens: None` for `init`, `check`, `cache`, `hook` and `models refresh-catalog`,
dispatched before any lookup by `dispatch_without_root`), what it does to the root it opens
(`Effect`: reads, writes), where it runs with no project (`WithoutProject`), and why
the user level refuses it. `--user` forces the user level (`MarsContext::user`, `Layout::user`)
unless the shape refuses it; a walk-up that lands in the user folder is refused the same way.
Otherwise `find_agents_root` and `find_agents_root_from` walk up from the working directory or
`--root` looking for `mars.toml`, with no git boundary, and skip the home directory.
`open_root` is the one place a root is opened: it applies the shape's `WithoutProject`, hands
the root to `layout::set_run_root`, and runs the shared-folder guard, so no command
writes a root without passing it. Every JSON object names the run's root. A message
about a root names its command and store with `Layout::cmd` and `Layout::store_label` when the
call site has that layout (a project sync reading the user level's lock says `mars --user
sync`); `layout::root_cmd` and `layout::store_label` are the run root's, for formatters with no
layout to ask.

```mermaid
stateDiagram-v2
  [*] --> UserLevel: --user, command allowed there
  [*] --> Refused: --user with init, check, link, unlink, version, build plugin
  [*] --> Searching: walk up from cwd or --root looking for mars.toml
  Searching --> Searching: dir is home: warn if legacy home project, skip
  Searching --> Found: mars.toml exists, a MarsContext is built
  Searching --> NoProject: reached the filesystem root
  NoProject --> UserLevel: lookup (build launch-bundle, agents but set, skills, models but alias, list, why)
  NoProject --> Rootless: lookup when the user level cannot be located
  NoProject --> AutoInitialized: add or link, init then continue (refused at home)
  NoProject --> Rootless: build plugin with --path
  NoProject --> Error: anything else, ProjectRootNotFound naming --user
  Found --> [*]
  UserLevel --> [*]: nothing created until a command writes
  AutoInitialized --> [*]
  Rootless --> [*]: a context whose .mars may not exist
```

- **A wrong edit changes where files are written**, which is the one thing the CLI can get
  catastrophically wrong. `MarsContext::new` rejects a `.mars/` that resolves
  outside the project root, because Mars deletes and rewrites inside it. Targets are not checked:
  one may be a symlink out of the project, and Mars writes there only what it recorded. The
  user level's store is its root folder (`~/.mars`) and it has no targets.
- **The home directory is never a project**, compared canonically, whether reached by walk-up or
  passed as `--root ~`. `init` refuses home and the user folder in `init::initialize_project`,
  which the auto-init shares; `init::no_project_in` is the one rule, and `ProjectRootNotFound`
  carries its refusal so the error names `mars init` only where a project can start. A legacy home
  project's store is `~/.mars`, the user level's folder unless `MARS_HOME` moves it, so while home
  holds `mars.toml` or `mars.lock` (either one: `home_project::holds_project`, used by the walk-up
  and every guard) the folder is that project's (`crate::home_project`). `refuse_shared_folder_write`
  refuses every `Writes` command at the user level while that project exists, and a project sync
  skips the user layer (`sync::layers`). Each of them raises the one deferred `home-project`
  notice, built when the run ends, from what exists: removing old target files, deleting
  `~/mars.lock` and the old store files (`store_leftovers`, which `mars --user doctor` also
  lists), moving the manifest in, moving `~/.mars-src/`, `mars --user sync`. A user who wrote the
  user `mars.toml` first must still be told to move `~/.mars-src/`, or their own items never
  reach the user level.
- A lookup in a project-less directory must create nothing: the user level's folder appears
  only when a command writes to it. When `Layout::user_level` cannot locate it (no absolute
  home and no `MARS_HOME`), the lookup runs in place instead of failing: an ad-hoc
  launch bundle there worked before the user level existed, and hosts still issue one.
- Commands that open no root bypass the search: `init`, `check`, `cache`, `hook` and `models
  refresh-catalog`.
- `--root` is a walk-up start in most commands and a direct target in `init` and `check`;
  `resolve_cli_path` decides whether a relative argument resolves against the working directory
  or the found root; `manifest_cli_path` adds the rewrite relative to the manifest's folder for a
  path `add` or `override` stores.
- `Shape::of` matches every command exhaustively, so a new command must be placed there;
  `dispatch_with_root` and `dispatch_without_root` panic on a command the shape put on the other
  side.

## Target claim

One target directory going from "not managed" to "managed by Mars": a settings entry, files in the
target and lock records. `mars link` (`link.rs`) is `ConfigMutation::LinkTargets { targets, local }` plus the sync
pipeline, as `mars add` is (its `--link` targets ride on `ConfigMutation::UpsertDependencies { link }`): the named targets join `targets` together under the sync lock (`mutation.rs`), and the one sync installs
everything a sync installs there: files, native agents, hooks and MCP servers. `link` has no install code of its own.
`--local` writes `mars.local.toml` where this says `targets`, and the lock publish files the records in `.mars/machine.lock` for a target `mars.toml` does not name; plain `link` also removes the target from `mars.local.toml`.

```mermaid
stateDiagram-v2
  [*] --> Unlinked: target absent from settings.targets
  Unlinked --> Refused: any name on the command line is invalid, retired, or unknown and undotted
  Unlinked --> Linked: named in targets, then the sync installs and records each output
  Linked --> Linked: a destination Mars has no claim for is kept and warned (--force adopts it)
```

An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- **A refusal writes nothing**, not even the project `link` and `init --link` would create:
  `target::linkable_directories` runs before either creates one. An undotted name the project
  already links (a custom directory) is accepted, so it depends on the config when there is one.
- **A kill after the config save and before the lock write** leaves a target `targets` names with
  no records: the next sync installs it. The files left by a kill after the copies are adopted
  when their content is what Mars would write, silently; the rest warn
  `target-unmanaged-collision`, which `--force` adopts.
- `--force` is the sync's `--force`: it also overwrites a divergent installed file in every
  managed target, not only the new one.
- `warn_no_installed_claim_adopted` fires only when a claim is missing, so re-linking an already
  linked target is silent.

## Target teardown

One target directory going from managed to not managed, plus removal of every file Mars recorded
there. `mars unlink` (`unlink.rs`) and a sync that finds a target no config file names (`finalize`) both call `target_sync::removal::remove_served`, and `cleanup_orphans` and the removal of an item the source dropped use the same `removal::judge`. It removes an output only while it is what Mars wrote: the hash of the output (a file, or the files a skill, hook or MCP server directory shipped) equals the record's `installed_checksum`, or a skill removal Mars began left each shipped file at a hash it recorded (`.mars/pending-targets.json`); a skill loses only its shipped files, and files the user added stay silently; a hook or MCP server directory with anything else in it is moved whole into `.mars/conflicts/` (`conflict-removed`). An output that differs (an edit, a directory that cannot be hashed) stays, loses its record and is reported once per target (`output-kept`). A failed delete keeps its record as a pending deletion, is reported with its path, and does not stop the rest; a pending deletion is removed without the comparison, a hook or MCP server directory by moving it. Removal goes deepest first, treats an absent path as removed, removes empty ancestors, and reconciles hooks
through the `RemovalPlan` and keyed entries through `reconcile_keyed` (one pass per keyed kind
the target declares), the paths sync uses.

```mermaid
stateDiagram-v2
  [*] --> NotManaged: target in no settings layer and no lock record
  NotManaged --> NotManaged: print not a managed target, no writes
  [*] --> Refused: target is .mars, the canonical store
  [*] --> Managed
  Managed --> Managed: remove each recorded output, deepest path first
  Managed --> Managed: remove hooks and MCP entries recorded for the target
  Managed --> Managed: drop lock records and config_entries for the target
  Managed --> Unlinked: clear settings, save config, write lock, and remove the target dir if it emptied
  Unlinked --> [*]
```

- **Order is files, then config, then lock.** (A sync's removal has no settings step: the config no longer names the target, and a kill before the lock write leaves records the next sync removes the same way.) A kill between files and lock leaves records for
  paths that no longer exist; `cleanup_orphans` counts an absent recorded path as a confirmed
  deletion, so the next sync drops them. A kill between `config.save` and `lock::write` leaves a
  target out of settings that still has lock records, the mirror of what `link`'s crash leaves;
  the next `unlink` finishes it through `lock_claims`.
- **A target is managed if mars.toml, mars.local.toml or the lock names it** (`was_managed`).
  `unlink` edits both settings files; the user config can't list targets (its loader drops
  `targets`). An unmanaged target is not touched at all, even if files exist
  there: it prints and exits 0.
- **Several targets are removed one after another, then the config and the lock are written once.** A
  kill between two targets is a kill before the config save: `mars.toml` still names them, so the next
  `unlink` finishes (a `sync` would reinstall what was removed).
- `was_managed` and the two `*_updated` flags (`Unlinked`) can disagree: `--local` on a target
  `mars.toml` also names edits `mars.local.toml` and removes nothing.

## Item adoption

One unmanaged file or skill directory under a target becoming a Mars-owned item: moved into the
local source root, then synced. `mars adopt` (`adopt.rs`). `build_plan` decides the kind by shape
(a directory with `SKILL.md`, or a `.md` under `agents/`) and refuses if the destination exists.

```mermaid
stateDiagram-v2
  [*] --> Unmanaged: path exists, not in the lock, inside a managed target
  [*] --> Refused: outside every target, already managed, or destination occupied
  Unmanaged --> Refused: .mars-src already holds it, or it is not a skill dir or agent file
  Unmanaged --> Unmanaged: --dry-run prints the plan and stops
  Unmanaged --> moved: preflight sync passes, then rename into .mars-src
  moved --> Managed: sync installs it and records outputs
  moved --> Unmanaged: sync failed and restore renamed it back
  moved --> Stranded: sync failed and restore also failed, content is at .mars-src
  Managed --> [*]
```

- **The move is not staged.** `move_item` is a bare `rename` into the local source (`Layout::local_source`).
  Killed between that rename and the sync, the user's file exists only under `.mars-src/` with no
  lock record and nothing at its original path. The rollback covers a sync error, not a kill.
- **A cross-device rename is refused with a message, not copied**, because a copy would leave two
  copies.
- Adopt keeps no intent file of its own; the only persisted state is the sync's lock records.

## Item conflict

Whether one canonical item under `.mars` matches its installed checksum, has been edited, or has
conflict markers in it, and the `mars resolve` loop that walks items back to installed.
`has_conflict_markers` (`conflict_markers.rs`) parses `<<<<<<<`, `=======` and `>>>>>>>` pairs.
Consumers are `list --status` (`missing`, `conflicted`, `ok`, `modified`), `doctor` (an error)
and `resolve`.

```mermaid
stateDiagram-v2
  [*] --> Ok: hash equals installed_checksum
  Ok --> Modified: user edits the file
  Modified --> Ok: mars resolve re-stamps installed_checksum
  Ok --> Conflicted: a git merge wrote markers into the file
  Modified --> Conflicted: same
  Conflicted --> Conflicted: mars resolve refuses, exits 1
  Conflicted --> Modified: user removes the markers by hand
  Ok --> Missing: file deleted
  Missing --> Ok: mars sync reinstalls
```

- **Mars never creates a conflicted item.** No writer emits conflict markers; the state comes from
  a git merge in the user's repository. Mars observes and resolves it, and does not drive it.
- `mars resolve` (deprecated in 0.39.0, removed in the next minor) re-stamps `OutputRecord::mark_installed` for each item whose markers are gone and
  whose hash differs from the record, then writes the lock once if anything changed. Killed
  before that, nothing changed.
- `list --status`, `doctor` (`TargetDivergence`) and `target_sync` (`resolve_copy`) each
  classify an item's disk state themselves.

## Release

One `mars version` run: bump, plugin build, changelog, commit, tag, optional push (`version.rs`,
`run`). Each step leaves a visible mark when it stops.

```mermaid
stateDiagram-v2
  [*] --> Recovering: plugin staging dir left by an interrupted run
  Recovering --> Refused: staging path is tracked by git
  Recovering --> Clean: recover removes the staging tree
  [*] --> Clean: no plugin configured
  Clean --> Clean: dirty working tree is refused before anything is written
  Clean --> Checked: mars check passed, or bypassed with --force
  Checked --> Checked: dry-run sync has no errors, or bypassed with --force
  Checked --> Refused: version unchanged, bad semver, or tag already exists
  Checked --> Staged: plugin trees staged beside their output
  Staged --> Written: changelog promoted, editor review when interactive, manifest spliced
  Written --> Committed: plugin published, git add, git commit, git tag
  Committed --> RolledBack: any error, snapshot rollback, reset --soft, restore or delete
  Written --> RolledBack: same
  RolledBack --> [*]
  Committed --> Pushed: --push, branch then tag
  Committed --> [*]: no --push
  Pushed --> [*]
  Committed --> OrphanedTag: killed after tag, before push
```

- **Gates run in order**: `require_clean_working_tree` (the plugin staging path is exempt as
  "interrupted Mars state"), `recover(output)`, `require_package_check`, `require_validate_pass`,
  `parse_release_version`, `resolve_next_version`, `ensure_tag_not_exists`, `stage_plugin`.
  `--force` bypasses only the two checks.
- **`ReleaseSnapshot::capture` records HEAD, the touched paths and created directories before
  the writes.** `rollback` resets to HEAD, unstages, deletes or restores each path from `HEAD`
  and removes created directories. `MarsError::ReleaseRollback` is returned when both the release
  and its rollback fail.
- **Ordering is the invariant.** `update_changelog_if_present` (which may open `git var
  GIT_EDITOR`), then `update_package_manifest` (splices two value spans without re-rendering, so
  CRLF and formatting survive), then `staged_plugin.publish`, and only then commit and tag. A
  failure in any step rolls all of them back; a kill does not.
- **After a kill each intermediate is a real state.** Files bumped and changelog promoted with no
  commit is a dirty tree, which the next run refuses. A commit with no tag, or a tag with no push
  (`OrphanedTag`), is not detected; the next run's `ensure_tag_not_exists` refuses the same
  version.
- **The plugin staging tree is the only crash state with recovery**: `recover(output)` at the
  start of the next run, and the "is it tracked by git?" refusal that protects a tree the user
  committed by hand. The path comes from `recovery_staging_path` in
  [the plugin output tree](../../build/.context/state-machines.md).

## Project scaffold

One directory becoming a Mars project, `mars init` (`init.rs`). `initialize_project` creates
`.mars`, writes `mars.toml` if absent (`ensure_consumer_config`), then creates and persists
the target in `settings.targets` when one is given. Auto-init in `dispatch` uses the same function.

```mermaid
stateDiagram-v2
  [*] --> Bare
  Bare --> HalfInit: .mars created, mars.toml not yet written
  HalfInit --> Initialized: mars.toml written, target directory created and added to `targets`
  Bare --> Initialized: mars.toml already there - already_initialized = true; no target leaves settings as they are
  Initialized --> Initialized: re-running is a no-op, then --link targets are linked
```

- **`HalfInit` is a real state.** A kill between `create_dir_all(".mars")` and the `atomic_write` of
  `mars.toml` leaves an empty `.mars` that `doctor` reports as "no compiled store yet"; the next
  `init` finishes the job. A failed `mars add` that auto-initialized can leave it too.
- **`already_initialized` means only "mars.toml existed".** It says nothing about `.mars`.
- `init` is idempotent and `--link` runs after initialization, so `mars init --link .claude` runs
  the target claim above as a nested step. Its names are checked before initialization.
