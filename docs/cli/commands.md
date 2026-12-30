# CLI Reference

One section per command, in the order of `mars -h`. To learn a task rather than look up a flag, start with [Getting started](../README.md); each task page links back here for its flags.

All commands support three global flags:

| Flag | Description |
|---|---|
| `--root <PATH>` | Where to start looking for the project root (default: the working directory) |
| `--user` | Use your [user level](user-level.md) (`~/.mars`, or `MARS_HOME`) instead of a project; conflicts with `--root` |
| `--json` | Machine-readable JSON output; an object output carries `root` (which root the command used) |

The project root is the nearest directory, walking up from the start, that holds `mars.toml`.
Your home directory is never one. With no project, commands that only read (`build
launch-bundle`, `agents` other than `agents set`, `skills`, `models` other than `models alias`, `list`, `why`) use the user level, and commands
that write fail and name `--user`. See [The user level](user-level.md).

## Help and the docs on disk

`mars -h` and `mars <command> -h` print the whole help text, then end with a `Docs:` line. The user docs ship as files with the install: `docs/` beside the `mars` binary in an npm package, `<prefix>/share/mars-agents/docs/` for a `uv tool install` or `pip install` (the prefix is the environment holding `bin/mars`). `mars -h` ends with that folder and a topic → page map; a command's `-h` ends with the absolute path of the page that teaches it and the section to read (`mars add` → `packages.md`, section "Add a package"; `mars doctor` → `troubleshooting.md`, section "`mars doctor`"; a command with no task page → its own section here). Warnings that point at a page, such as `field.retired`, name the same installed file. Mars writes nothing for this. A `cargo install` or a development build has no docs folder: `-h` prints without the `Docs:` lines, and a warning names the page inside the docs and the section (`config/retired-keys.md (section "Agent autocompact")`). On Windows `pip install --user` the docs sit two directories above `Scripts`; Mars looks there too.

## Exit Codes

| Code | Meaning |
|---|---|
| `0` | Success |
| `1` | `check` and `validate`: validation errors found; `models prompting`: unknown reference; `models resolve`: no harness can run the name, or there is no model catalog; `resolve` (deprecated): unresolved conflict markers remain |
| `2` | Config, resolution, validation, lock, request, collision, or frozen-violation errors, including a definition that breaks [schema v1](../config/schema-v1.md) |
| `3` | I/O, source fetch, HTTP, or git CLI errors, including a sync that could not write or remove something |

A write or removal that fails in a target (`.claude/`, `.codex/` and so on) does not stop the command. This holds for `sync`, `add`, `remove`, `rename`, `upgrade`, `repair`, `link`, `unlink`, `override` and `adopt`:

- The other files and targets are finished and `mars.lock` is written.
- Each failure prints on an `error:` line that names its path. When several files in one target fail the same way, they share one line, which names the first three and counts the rest; `mars sync --verbose` names them all.
- The command exits 3, with `"ok": false` in `--json`.
- What the command changed in `mars.toml` or `mars.local.toml` stays, and the last line says what that was. After a failed `mars add`, fix the cause and run `mars sync`; you don't need to add the dependency again.

Every sync reports the failure until it is fixed, and retries only what is missing. A failure in `.mars/` or `mars.lock` stops the command where it is and also exits 3. A file Mars leaves alone on purpose, such as one you edited or one it did not install, is a warning and leaves the exit code at 0.

```bash
mars sync || echo "sync failed with $?"   # 2: nothing was installed; 3: a disk, source or network failure, and part of it may be installed
```

---

## `mars init`

Initialize a mars project. Creates `mars.toml` and `.mars/`.

```bash
mars init [TARGET] [--link DIR...]
```

| Argument/Flag | Description |
|---|---|
| `TARGET` | Optional managed output directory to create (default: none) |
| `--link DIR` | Directories to link after init, named as [`mars link`](#mars-link) names them. Takes several separated by commas, and can be repeated |

You rarely need `init`: `mars add <source> --link <app>` creates the project, installs the package
and links the app in one command.

**Behavior:**
- Creates `<project-root>/mars.toml` with a `[dependencies]` section and `min_mars_version = "0.57.0"`, so its `mars.lock` [is the same on every machine](../config/mars-toml.md#share-marslock-between-machines). An existing `mars.toml` keeps the floor it has
- Creates `.mars/` internal state directory with `.mars/.gitignore` (`*`) so git ignores it
- Creates `TARGET`, when given, and adds it to `settings.targets`. `claude` and `.claude` both mean `.claude/`
- Leaves the repository's `.gitignore` alone: add `mars.local.toml` and generated targets yourself
- Idempotent: re-running is a no-op for init, but still processes `--link`
- Links every `--link` directory in one sync, after the project exists. A `--link` name `mars link` would refuse stops the command before it creates the project, and a link that could not write a file makes `init` exit 3
- Refuses the home directory, which is never a project (install for yourself with
  `mars --user add`); `mars add` and `mars link` with no project around them init one the
  same way, and refuse home the same way
- When the project's `mars.toml` declares `[package]`, runs a **field-loss preview**
  against configured managed targets, reporting what each target cannot express
  (lossiness diagnostics). A consumer
  project has no package to publish, so it gets no preview

```bash
mars init                    # No target directory; link one with `mars link` or `mars add --link`
mars init .claude            # Create .claude/ as the single managed target
mars init --link .claude     # No extra directory; add `.claude` to settings.targets
mars init --link claude,codex   # Link both in one sync
```

---

## `mars add`

Add one or more dependencies, then sync. In a folder with no project, it creates one first.

```bash
mars add <source...> [--link APP,...] [filter flags]
```

| Flag | Description |
|---|---|
| `--link APP` | Apps to install the package into, named as [`mars link`](#mars-link) names them (`claude`, `codex,pi`). Takes several separated by commas, and can be repeated |
| `--subpath PATH` | Install from a package rooted under a subdirectory (requires exactly one source) |
| `--plugin NAME` | Install one plugin from the Claude marketplace at the source (requires exactly one source; cannot be combined with `--subpath`) |
| `--agents NAME,...` | Install only named agents (include mode) |
| `--skills NAME,...` | Install only named skills (include mode) |
| `--exclude NAME,...` | Exclude named items |
| `--only-skills` | Install only skills from this source |
| `--only-agents` | Install only agents, and the skills they and those skills name in frontmatter |
| `--ignore-requires-mars`, `--ignore-requires-meridian` | Skip packages' version requirements |
| `--provided-root`, `--exclude-provided` | The host bundle, as for [`mars sync`](#mars-sync) |

**Which apps get the package:**

```bash
mars add haowjy/meridian-base --link claude         # install it and link Claude Code
mars add haowjy/meridian-base --link codex          # later: Codex too; Claude stays linked
mars add haowjy/meridian-base                       # in a folder with .claude/: links .claude
```

- `--link` adds the apps to `targets` in `mars.toml` and drops none, in the same sync that installs
  the package. A name `mars link` would refuse stops the command before anything is written or a
  project is created. When the package can't be resolved, neither the dependency nor the link is
  saved. A target only `mars.local.toml` named moves to `mars.toml`, as `mars link` moves it.
- Without `--link`, the first package in a project (no `[dependencies]` yet, and `targets` unset in
  both `mars.toml` and `mars.local.toml`) links the app folders already in the project root (`.claude/`,
  `.codex/`, `.opencode/`, `.pi/`, `.agy/`) and prints ``linked `.claude` (found in this folder; `mars unlink .claude` undoes it)``.
  `.agents/`, retired `.cursor/` and folders of your own don't count. Any `targets`, even
  `targets = []`, is a choice `add` keeps: a project linking only Claude ignores a `.codex/` folder.
- A project that already has packages links nothing by itself. With `targets` unset, launches may
  use any installed app, and [naming one there](../config/mars-toml.md#settings) would rule out the
  others. Use `--link`.
- A project whose `mars.toml` has `[package]` links nothing by itself: its app folders may be
  there only for developing the package. Use `--link`.
- When no app ends up linked, the package is only in `.mars/`, and `add` warns (`no-app-linked`)
  with the `mars link` command to run, naming the apps installed on this computer. Like other
  warnings about what was not installed, it comes with the sync that adds or moves the package,
  not again on a re-add that changes nothing.
- `mars --user add` links nothing and doesn't warn: the user level has no targets, and its
  packages reach the apps of each project at that project's sync. `--user --link` is an error.

**Rules:**
- `--subpath` and `--plugin` require exactly one source.
- A marketplace source with exactly one plugin installs it without `--plugin`. With several, `--plugin` is required: the error lists them and the dependency is not written.
- Filter flags require exactly one source. Multi-source add is only for whole-source installs.
- Re-adding an existing dependency updates it to the newest release its version spec allows, even when `mars.lock` holds an older one that still satisfies it; no other dependency moves. Filter fields are replaced atomically when any filter flag is present; version-only changes preserve existing filters.
- Source specifiers:
  - GitHub: `owner/repo`, `owner/repo/plugins/foo`, `github:owner/repo`, `https://github.com/owner/repo/tree/main/plugins/foo`
  - GitLab: `gitlab:group/subgroup/repo`, `https://gitlab.example.com/group/subgroup/repo`, `https://gitlab.example.com/group/subgroup/repo/-/tree/main/plugins/foo`
  - Generic git: `git@example.com:org/repo.git`, `git://host/org/repo.git`
  - Local paths. A relative path resolves against the working directory when it exists there; otherwise, with an explicit `--root`, against the project root it selects. `mars.toml` stores it relative to its own folder (the project root, or `~/.mars` under `--user`), as you would write it there; an absolute path is stored as typed.
- A dependency whose definitions break schema v1 is rejected before any content is written: the command exits 2 and `mars.toml` does not gain the dependency (see [sync](#mars-sync)).
- Archive-download and direct file-download URLs are rejected in v1.

With `--json`, the sync's report also has `links`, the targets this add put in `mars.toml`, and
`links_found`, true when `--link` was not given and those came from the app folders found in the
project ([JSON output](json-output.md#mars-add)). It also has `declared_primary_agent` when an added package names the
agent to start with. It is deprecated: read `primary` from `mars list --json`
([JSON output](json-output.md#the-agent-a-project-starts-with)).

Dependency naming model:
- `mars add` uses the source specifier to derive a dependency name (for example, `haowjy/meridian-base` -> `meridian-base`).
- That dependency name is the key stored in `mars.toml` under `[dependencies.<NAME>]`.
- A marketplace plugin is named `<repo>/<plugin>` (`anthropics/skills` with `--plugin document-skills` -> `skills/document-skills`), as a subpath package is named `<repo>/<subpath>`.
- Subsequent commands use that dependency name, not the source URL.

```bash
mars add haowjy/meridian-base
mars add haowjy/meridian-base@^0.35
mars add haowjy/meridian-base/plugins/foo
mars add gitlab:group/subgroup/repo --subpath plugins/foo
mars add ../my-local-agents
mars add ../monorepo --subpath packages/agents
mars add acme/ops --agents deployer,monitor
mars add acme/toolkit --only-skills
mars add anthropics/skills --plugin document-skills
mars add source1 source2          # Multi-source (no filters)
```

---

## `mars adopt`

Move an unmanaged item from a target directory into `.mars-src/`, then sync.

```bash
mars adopt <path> [--dry-run]
```

| Argument/Flag | Description |
|---|---|
| `path` | Path to an unmanaged agent file or skill directory inside a managed target |
| `--dry-run` | Show what would happen without moving anything or syncing |

**Behavior:**
- Validates that `path` is inside a managed target directory and is not already tracked by Mars
- Agent files (`.md` inside `agents/`) are moved to `.mars-src/agents/<name>.md`
- Skill directories (containing `SKILL.md`) are moved to `.mars-src/skills/<name>/`
- Runs `mars sync` so the item is immediately installed back through the normal pipeline
- Same-filesystem only in MVP; the target directory must be on the same filesystem as the project root

A relative `path` resolves against the working directory when it exists there; otherwise, with an explicit `--root`, against the project root it selects.

`mars adopt` works in any project — `[package]` in `mars.toml` is not required.

```bash
mars adopt .claude/agents/my-agent.md        # adopt an agent
mars adopt .claude/skills/my-skill           # adopt a skill
mars adopt .claude/agents/my-agent.md --dry-run  # preview only
```

After adoption, the item lives in `.mars-src/` (your editable source) and Mars tracks what it installs from it. Edit it there and run `mars sync` to propagate changes.

---

## `mars remove`

Remove a dependency and prune its installed items.

```bash
mars remove <name>
```

Removes the named dependency from `mars.toml` and runs sync to clean up installed items. Whole-source removal only; to narrow a source's installed items, use `mars add` with updated filters.

A dependency added with `--subpath`, `--plugin` or a path in the specifier is named `<repository>/<path or plugin>` (`mars add anthropics/skills --plugin claude-api` is `skills/claude-api`). `mars remove skills` finds nothing and names the dependencies that start with `skills/`; remove one by its full name.

---

## `mars sync`

Resolve dependencies, install into `.mars/`, and copy managed content into each target.

```bash
mars sync [--force] [--diff] [--frozen]
```

| Flag | Description |
|---|---|
| `--force` | Overwrite local modifications for managed files, saving each in `.mars/conflicts/` first |
| `--diff` | Dry run: show what the sync would write, replace and remove, in `.mars/` and in every target, without writing anything |
| `--frozen` | Error if an item in `mars.lock` would be added, changed or removed, or, where `mars.lock` holds only versions, a dependency's row, or that file isn't written yet (CI mode). Installing what it already records, as on a fresh clone or after pulling a teammate's upgrade, is allowed. [What it compares](../packages.md#pin-update-and-bump-versions) |
| `--refresh-models` | Refresh the models.dev catalog and harness probes now and wait, before the sync |
| `--no-refresh-models` | Read the catalog and probes from disk only; start no background refresh |
| `--no-upgrade-hint` | Deprecated no-op (kept for compatibility; `mars sync` no longer checks remote upgrades) |
| `--ignore-requires-mars` | Ignore packages' `requires-mars` version constraints |
| `--ignore-requires-meridian` | Ignore packages' `requires-meridian` version constraints |
| `--verbose` | Also print `info` notes, such as a key in a dependency that Mars does not read, and every lossy field per item and target |
| `--provided-root HOST@VERSION=DIR` | A host's bundle, installed as the host layer (agents to every managed target; skills, hooks and MCP servers to plugin-hosted targets such as `.agy`); see below |
| `--exclude-provided NAME` | Repeatable, with `--provided-root`: leave a bundle item out, by name or by path in the bundle; see below |

A project's sync also installs the [user level](user-level.md#in-a-project): its pinned dependencies as `_user-<name>`, its `.mars-src` as `_user-self`, recorded in `.mars/machine.lock`. New files it writes are listed in git's `info/exclude`; a target file git already tracks is updated in place and shows in `git status` ([Committing target folders](user-level.md#committing-target-folders)). `mars --user sync` resolves the user level and says that projects install the change on their next sync.

`--provided-root HOST@VERSION=DIR` installs a host's bundle (the directory it gives lookups as `--provided-root DIR`; skills, agents, hooks and MCP servers) as the dependency `_provided-<HOST>`. The bundle contributes items only: any `[dependencies]` in a `mars.toml` inside it does nothing. Its agents go to every managed target; its skills, hooks and MCP servers go only to plugin-hosted targets (`.agy` today). Its name, version and directory are recorded in `.mars/machine.lock`, and a later sync without the flag keeps it while that directory exists. Every command that syncs takes the flag: `sync`, `add`, `remove`, `upgrade`, `repair`, `rename`, `override`, `adopt` and `link`, and `validate`, which runs the sync without writing. One rank order governs every kind (agents, skills, hooks and MCP servers): the project's own items (`.mars-src` and unmanaged target agent files adopted in place) win first, then the user level's own items (`~/.mars/.mars-src`), then the host's bundle, then project packages, then the user level's packages. Among packages of one level, the [nearest, then the first listed](../packages.md#when-two-packages-ship-the-same-name) wins. A package's or a user-level package's item of the same name yields to the host under its own name. When that is a skill and a managed target takes no host skills (`.claude`), that target gets no copy, and sync [warns and says how to get one](../packages.md#when-two-packages-ship-the-same-name). For any project-package item the host's built-ins displace (agents, skills, hooks or MCP servers), `mars.lock` keeps only the displaced item's canonical `.mars` record (no target outputs or config entries), so a machine with Meridian's built-ins writes a different `mars.lock` than one without for those displaced items; pass `--exclude-provided NAME` to keep the package or user copy instead. Item names ending in `__<HOST>` are reserved for that host while it is present, so the project's own item using that suffix fails sync, and a package's or the user level's is left out with one warning (`reserved-host-suffix`); rename the item. To see why an item was skipped, run `mars validate` (look for `info[provided-shadowed]`) or `mars sync --verbose`. An agent `.md` file in a target `mars.toml` names (not one only `mars.local.toml` adds) that Mars did not write (no `# managed by mars` line, which Mars puts in every target agent file it writes, no record in the lock, and not listed in Mars's `info/exclude` block) is adopted in place as the project's own agent without moving or rewriting it; any other unmanaged file blocks only its own path, leaving it untouched with a warning naming `mars adopt <path>`. Sync writes the winning content to every target path whether or not git tracks it ([Committing target folders](user-level.md#committing-target-folders)). The bundle's skills count as provided here for every agent's `skills` refs whatever the targets, since the host supplies them where it delivers the agent: a `.claude`-only project given the flag gains the host's agents without staging host skills in `.mars/skills/`, and is not warned about `work__meridian`. A `DIR` that is not a directory fails the command. Given `--provided-root`, launch lookups read a host-won item from the bundle in place, not the store's copy ([Provided content](json-output.md#provided-content)).

A host that does not want some of its bundle here leaves those items out with `--exclude-provided NAME`, once per item, instead of copying the bundle without them. Meridian does this when its built-in agents are turned off:

```bash
mars sync --provided-root meridian@0.70.0=/path/to/meridian/mars \
  --exclude-provided explorer --exclude-provided session-miner --exclude-provided web-researcher
```

`NAME` is an item's name (`explorer`) or its path in the bundle (`agents/explorer.md`, `skills/<name>`), the rule a dependency's `exclude` follows. An MCP server is named only by its path, `mcp/<directory>`. The sync removes what it had installed of those items from `.mars/` and `.agy/`, and records the list, sorted, as `exclude` on the bundle's `[dependencies._provided-<HOST>]` row in `.mars/machine.lock`, so a later sync without the flags keeps them out; the order and repeats of the flags change nothing. A sync with `--provided-root` and no `--exclude-provided` clears the list and installs them again. A package's, the user level's or the project's own item of the same name is not affected: it installs and resolves as before. An excluded skill no longer counts as provided here for agents' `skills` refs: the sync that excludes one an agent references warns `missing-skill`. On Windows a path may be written with `\`; the lock records it with `/`. `--exclude-provided` without `--provided-root` fails the command. Give the same flags to lookups so they hide the same items ([Provided content](json-output.md#provided-content)). Mars before 0.47 ignores the recorded list: its sync installs the excluded items again, until the host's next sync with the flags.

This is the core operation. It runs the full sync pipeline: resolve → prepare → target → diff → apply. A project whose `min_mars_version` the running Mars does not meet fails with `[compat-version]` and exit 2 before anything is resolved or written. Mars reads every dependency's and the project's own definitions as [schema v1](../config/schema-v1.md) before it writes any installed content. An error (`field.value`, `field.type`, `field.required`, `tools.list-form`, `yaml.*` and `frontmatter.*`) fails the sync with exit 2 and changes no installed content, target file or `mars.lock` (a fresh project still gains `.mars/sync.lock`, created before the gate). A dependency's `hook.toml` that fails validation (a removed `fragment` key, say) does not fail the sync: Mars warns, naming the package, and keeps the hook as the last sync installed it. Warnings (a restriction a translation could not keep, the lossiness a target cannot express) are printed and the sync goes on. A key or table Mars does not read in the project's own `mars.toml` or `mars.local.toml` (`field.unknown`) is a warning that names the closest key it does read (`target` → `targets`, `[setting]` → `[settings]`), because a misspelt `targets` leaves no targets and the sync removes what Mars installed in them. In a dependency or the user config it is an `info` note: `--verbose` prints it, a default sync does not. A dependency whose `[package]` has no `schema` is refused (`manifest.schema-missing`). A key Mars no longer reads is a `field.retired` warning that links to [Retired keys](../config/retired-keys.md). Which harnesses get native agent files, and whether every agent or only the ones routed there, follows `[settings.native_agents]` ([Emission Control](../config/agent-compilation.md#emission-control)).

A target that no `mars.toml` or `mars.local.toml` names any longer has what Mars installed in it removed by the next sync, as `mars unlink` does. Files you added inside an installed skill's directory stay there without a word; Mars removes only the skill's own files. An output that no longer matches what Mars wrote (an edited skill) stays, loses its record, and the sync warns once per target (`output-kept`), so a second sync is quiet. A path that cannot be deleted (`output-remove-failed`) keeps its record and fails the sync with exit 3 once the rest is done; the next one retries it, and until it succeeds the summary says `pending` for that target instead of `removed` (`pending_targets` in `--json`). An empty directory Mars cannot remove is left without a warning. `--diff` lists what it would delete and, with the same warning, what it would keep.

Before a sync replaces a copy you edited (the package changed it, or `--force`), or removes a `.mars/` copy you edited because its package dropped it, it saves your version in `.mars/conflicts/<YYYYMMDDTHHMMSSZ>/<target>/<path>` (`~/.mars/conflicts/` at the user level) and warns `conflict-overwrite` or `conflict-removed`, one line per target, naming the folder. A hook or MCP server directory that it removes while files of yours are in it is moved there whole. The newest 10 folders are kept. If the save fails, your copy stays: a `.mars/` save failure stops the sync before it writes anything, and a target copy is kept with a `conflict-save-failed` error (exit 3). A plain sync does not try that update again: later ones report your copy as edited (`target-divergent`) and exit 0, so run `mars sync --force` once the save can succeed. `--diff` saves nothing and says it would. See [Saved copies](../internals/conflicts.md#saved-copies).

To find out whether a sync has anything to do, read `has_changes` from its `--json` report instead of adding up the counts. Every command that syncs reports it, and with `--diff` it says what the real run would do:

```bash
if mars sync --diff --json | jq -e '.has_changes' >/dev/null; then
  mars sync
fi
```

It is true when the run installs, updates or removes an item, writes a target, hook or config file, moves a dependency, edits a dependency's `version` in `mars.toml`, or changes only what `mars.lock` records of the dependencies: a raised constraint can move a package to a release that installs the same files. It is also true when the run only rewrites one of the files Mars keeps about what is installed: `.mars/native-agents.json` (which harnesses have each agent), `.mars/ignore-rules.json`, `.mars/.gitignore`, or its lines in git's `info/exclude`, which keep [machine-local files](user-level.md#in-a-project) out of `git status`. A copy you edited that Mars leaves alone (`kept`) is not a change. With `--diff` Mars runs the same steps as the sync and compares every file it installs with the one in the target folder, so a skill you deleted from `.claude/`, a target you just added and a changed `[settings.native_agents]` all count before you sync. What a dry run cannot know is whether a write will fail, or what a newer model catalog would choose: it reads the catalog on disk and does not refresh it.

The summary lists each generated hook file Mars wrote (`mars-<name>.hooks.ts`, a native hook written to a file target) as `~ <target>/<path> (generated hook file)` and counts them as `wrote N generated hook files`; a run that writes only those is not "already up to date". `--diff` previews them as `would write N generated hook files`. `--json` carries the count as `hook_files_rewritten`.

The summary also lists each MCP config file a run wrote or deleted (`.mcp.json`, `.codex/config.toml`, `.opencode/opencode.json`, `.pi/mcp.json`) as `~ <file> (MCP servers, <target>)`; the other files Mars edits by key in the same way (an `agy` plugin's `.agents/plugins.json`, `.agy/plugin.json` and `.agy/hooks.json`) are listed with them, named by what they hold (`plugin entries`, `plugin manifest keys`, `hooks`). All of them count as `updated N config files`, so adding an MCP-only package or a project-root `mcp/` entry is not reported as "already up to date". `--json` carries the MCP files' count as `mcp_files_changed`; the other keyed files are not in it. `--diff` previews them as `would update N config files`. A sync that changes only what `mars.lock` records of the dependencies says `updated mars.lock` (`would update mars.lock` with `--diff`). The line names `.mars/machine.lock`, `.mars/native-agents.json`, `.mars/ignore-rules.json`, `.mars/.gitignore` or `.git/info/exclude` instead when only those change. `already up to date` prints when the sync changed nothing and raised no warning, with `--diff` too. The exceptions are advisory warnings, which say nothing about whether the sync reached its state: lossiness notes, unset env vars, unknown hook events, skipped or renamed names, and package format or version notices. Any other warning, such as a failed write or an entry Mars left in place because it was edited by hand, withholds the line. A sync that rewrites a hand-edited hook file, native agent or skill copy also warns, so it does not print the line either. `--diff` also shows the MCP warnings a real sync would, such as a hand-edited server it would leave alone; `mars validate` does not.

---

## `mars upgrade`

Upgrade dependencies to newest versions within their constraints.

```bash
mars upgrade [names...] [--bump] [--diff] [--verbose]
```

| Argument | Description |
|---|---|
| `names` | Specific dependency names to upgrade (default: all). Any dependency in the resolved graph, one a package requires as well as one `mars.toml` names |
| `--bump` | Also rewrite each direct dependency's `version` constraint in `mars.toml` to the latest tag it resolved to |
| `--diff` | Dry run: show what would change without applying |
| `--verbose` | List every lossy field per item and target, as [`mars sync --verbose`](#mars-sync) does |
| `--ignore-requires-mars`, `--ignore-requires-meridian` | Skip packages' version requirements |
| `--provided-root`, `--exclude-provided` | The host bundle, as for [`mars sync`](#mars-sync) |

Takes the newest compatible version instead of keeping the locked one. `mars sync` never does this, for a dependency with no `version` either: `mars.lock` is kept until you run `mars upgrade`. Git sources are upgradeable, with or without a `version`; path sources have no version to maximize. An untagged repository's dependency locked at a commit moves to the first tag it gains, or to the new HEAD. The summary names each dependency it moved (`moved       up v1.0.0 → v1.1.0`, or `up 1a2b3c4d5e6f → v1.0.0` from a commit) even when no installed file changed; `--json` carries them as `dependencies_moved` (`name`, `from`, `to`, `transitive`, and with `--diff` also `optional`). It moves dependency versions and never edits definitions. In a project whose `mars.lock` still holds more than versions, it ends with a line on [how to switch](../config/mars-toml.md#share-marslock-between-machines).

A script that offers an upgrade before making it reads `optional` from `mars upgrade --diff --json`. `true` means `mars sync` would keep the locked version, so the user can say no to the move. `false` means a sync moves the package too: `mars.toml` was edited and the locked version no longer satisfies it, or the package is the user level's (`_user-<name>`), which every sync follows. Ask about the optional moves, then run `mars upgrade` for a yes and `mars sync` for a no:

```bash
mars upgrade --diff --json | jq -r '.dependencies_moved[] | select(.optional) | "\(.name) \(.from) -> \(.to)"'
```

When `mars sync` itself would fail, no move is optional, because a no has nothing to fall back on.

A marketplace plugin is refreshed as a whole: Mars re-reads the marketplace at its ref, takes the plugin's current source from it and resolves the plugin's content commit anew, even when the marketplace itself did not change. A plugin whose source moved to another repository or path is reported (`plugin <name> of <dependency> moved: <old> -> <new>`).

```bash
mars upgrade                 # Upgrade all
mars upgrade base dev        # Upgrade specific deps
```

---

## `mars outdated`

Show available updates without applying them.

```bash
mars outdated
```

Displays a table with columns: SOURCE, LOCKED, CONSTRAINT, UPDATEABLE, LATEST. It resolves the graph in upgrade mode so `UPDATEABLE` matches what `mars upgrade` would pick (including transitive dependencies and marketplace plugins), listing every dependency in the resolved graph, the ones `mars.toml` names first, then the ones a package requires, marked `(transitive)` (`"transitive": true` in `--json`); their CONSTRAINT is what the requiring packages ask. `mars upgrade <name>` takes any name listed here, and `mars upgrade --diff` previews the full file and lock changes.

- For tagged repos: compares locked version against available tags
- For untagged repos: compares locked commit against current HEAD
- Path sources are skipped (no version to check)

---

## `mars version`

Version and release a package repository.

```bash
mars version <patch|minor|major|X.Y.Z> [--push] [--no-tag] [--force] [--no-plugins]
```

The command requires a clean Git worktree, runs the package publish checks, updates
`[package].version` and `CHANGELOG.md`, commits the release, and creates the annotated version
tag. `--push` pushes the current branch and tag after the local release succeeds.

`--no-tag` leaves tagging to CI: the command does everything else (checks, plugin rebuild,
commit, the refusal when the tag already exists) but creates no tag, and `--push` pushes only
the branch. `--json` then reports `"tag": null`; the text output prints `vX.Y.Z (not tagged)`.

When `[package].requires-mars` is missing or lower than the package's floor (what
[`mars check`](#mars-check) derives from the keys the package uses), `mars version` writes
`requires-mars = ">=<floor>"` in the same commit and says so; `--json` adds `requires_mars`. It
changes that value, or adds the line after `version`, and keeps every other byte of `mars.toml`.
It stops with the line to write when `[package]` is written as dotted keys. A `requires-mars` it
cannot parse is left for `mars check` to report.

When `[plugin]` is configured, `mars version` first stages all selected plugin trees at the new
version. It then publishes the plugin directory and generated root catalogs/`package.json` in the
same release commit. Build or commit failure restores every release-touched path and the starting
commit. `--no-plugins` skips this configured plugin build; use it only when intentionally
releasing with unchanged plugin output. Plugin configuration is still validated.

---

## `mars list`

List installed agents and skills.

```bash
mars list [--source NAME] [--kind KIND] [--status]
```

| Flag | Description |
|---|---|
| `--source NAME` | Filter by dependency name |
| `--kind KIND` | Filter by item kind (`agents` or `skills`) |
| `--status` | Show detailed status (source, version, hash check) |

Default view shows name + description from frontmatter (the YAML metadata block at the top of each Markdown profile). With `--status`, output includes the dependency source name, version, and integrity status (`ok`, `modified`, `missing`, `conflicted`). Items left out because another source provides the same name (another package, the project's own copy, the [user level](user-level.md#in-a-project) or a host) are listed under NOT INSTALLED HERE, with the reason.

`--json` prints an object: `root`, `agents`, `skills`, `bootstrap`, `yielded` (each with `name`, `kind`, `target`, `source` and `why`) and `primary`, the agent a package makes the project's default ([JSON output](json-output.md#the-agent-a-project-starts-with)). `--status --json` prints a top-level array of the status rows.

---

## `mars why`

Explain why an item is installed.

```bash
mars why <name>
```

Shows the item's source dependency name, version, install path, and which agents depend on it (for skills). Matches by name stem (agents) or directory name (skills). An item from the user level or a host names the layer (`provided by: upkg (user level), v0.1.1`); one the project kept out is shown with the reason it was not installed.

```bash
mars why frontend-design
# frontend-design (skill)
#   provided by: base@v1.2.0
#   installed at: skills/frontend-design
#   required by:
#     agents/frontend-coder.md
```

---

## `mars rename`

Rename a managed item by adding a rename mapping to its source config.

```bash
mars rename <from> <to>
```

| Argument | Description |
|---|---|
| `from` | Current managed item path (e.g., `agents/old-coder.md`) |
| `to` | Desired item path (e.g., `agents/coder.md`) |

Adds a `rename` entry to the dependency's config in `mars.toml` and re-syncs. Agents that name the
item follow it, unless your project then installs another copy under the old name: only the
agents of the item's own package follow then. What the user level or a host installs doesn't count.
`from` is the path `mars list --status` shows, so an item renamed before can be renamed again, and
`to` is a name, or a path that ends in one (`agents/<name>.md`, `skills/<name>`). Another folder isn't
used: the item goes in its kind's own, and the command prints where.

The command fails and leaves `mars.toml` unchanged when:

- `to` has no name the item can take.
- `to` is taken: any package (the item's own included), your project, the user level or a host has
  another item with that name, or a file Mars does not manage is there.
- What installs at `from` has changed since the last sync: the package changed or dropped the item, or
  another source's now comes first. Run `mars sync`, then choose again from `mars list`. After
  upgrading from a Mars before 0.54, this is also the answer for a name that Mars made up for a clash
  (`agents/reviewer__base.md`), which the sync replaces.

When two packages ship one name, only the installed one can be named here; to keep the other too,
write its `rename` in `mars.toml` ([same name](../packages.md#when-two-packages-ship-the-same-name)).

A name that a package's own `rename` gave the item can be renamed too: your entry wins. If
the item's package isn't in your `mars.toml`, the command fails and prints the entry to add there. That
entry picks only this item, so it doesn't install the rest of the package.

When a host's bundle (`--provided-root`) installs an agent over a package's agent of the
same name, `mars rename agents/<name>.md agents/<new>.md` renames the package's copy: the
host's agent keeps `<name>`, the package's installs as `<new>`, and `mars.lock` is the same
on machines with and without the host. An item only the host or the user level provides
can't be renamed from the project; the command fails and says so. To leave a host's item
out instead, sync with `--provided-root` and `--exclude-provided <name>`.

---

## `mars resolve`

Deprecated in 0.39.0 and removed in the next minor release; it warns on each run (`command.deprecated`). See [what to do instead](../config/retired-keys.md#mars-resolve).

---

## `mars override`

Set a local development override for a source.

```bash
mars override <name> --path <local-path>
```

Writes to `mars.local.toml` and re-syncs. A relative `--path` resolves and is stored as `mars add` does with a local path. The local path replaces the git URL for resolution. `<name>` is the dependency name from `mars.toml`. See [Your own agents and skills](../project-items.md) and [Writing and publishing a package](../publishing.md#try-it-in-a-project-before-you-release).

---

## `mars link`

Copy what the project installs into the directories your harnesses read. Name every harness you use in one command: Mars syncs once for all of them.

```bash
mars link <target>... [--force] [--local]
```

Separate several targets with spaces or commas: `mars link claude codex pi` and `mars link claude,codex,pi` do the same.

| Flag | Description |
|---|---|
| `--force` | Same as `mars sync --force`: adopt colliding paths in every target, not only the ones named, and reset local edits to managed items under `.mars/` |
| `--local` | Add every named target to `mars.local.toml` instead of `mars.toml`: only this machine syncs them, and their lock records are only in `.mars/machine.lock`, so `mars.toml` and the committed `mars.lock` do not change |

**Behavior:**
- Adds each `<target>` to `mars.toml [settings] targets` and runs one sync, so each gets everything a sync installs there: skills, agents, hooks, MCP servers and their config entries. Linking a target `mars.local.toml` names moves it: it leaves `mars.local.toml`, and `mars.lock` records it too, unless it holds only versions
- With `--local`, a target `mars.toml` already names stays a project target, nothing is written for it, and the command says so; any other is added to `mars.local.toml` and `min_mars_version = "0.39.0"` is written there unless the project's effective floor is already that high, so Mars 0.38.0 stops with `compat-version` instead of misreading the list; its records go to `.mars/machine.lock` (lock files)
- If a path in the target exists on disk without an installed-content claim for that `target_root` (no output record, or a pending-deletion record), Mars preserves it and warns `target-unmanaged-collision`, as a sync does. `mars link <target> --force` is `mars sync --force`: it adopts colliding paths in every target, not only this one, and resets local edits to managed items under `.mars/`, which a plain sync keeps with a `disk-lock-divergent` warning
- A harness target is named by its directory (`.agy`) or its harness (`agy`); either form is saved as the directory and reads back as the harness. `.agy` is not a copy of `.mars/` but an `agy` plugin: skills, agents, hooks and MCP servers under `.agy/`, plus `.agents/plugins.json` (a `{"path": ".agy"}` entry, appended after the user's) and `.agy/plugin.json`. See [Antigravity](../config/mcp-and-hooks.md#antigravity-agy). Linking `.agents` beside `.agy` warns, because `agy` reads `.agents/skills/` too and sees each skill twice.
- `mars link grok` copies the installed skills to `.grok/skills/`, which Grok reads. It writes no hooks or MCP servers. Without Meridian it also copies the agents to `.grok/agents/` as they stand in `.mars/`, not translated for Grok, so don't rely on their model or tool limits there
- A name without a dot must be one Mars knows: `claude`, `codex`, `opencode`, `pi`, `agy`, `agents` or `grok`. Any other, such as `mars link claude codx`, fails with exit 2 and the list of known names, and nothing is written: `claude` isn't linked either, and no project is created
- To give the skills to a tool Mars doesn't know, write its directory with the dot: `mars link .mytool`. It warns `target-unrecognized`, in `diagnostics` under `--json`, with the `mars unlink` that undoes it. Once the project links `.mytool`, `mars link mytool` works too
- `mars link cursor` fails: Mars no longer writes `.cursor` ([Cursor](../config/retired-keys.md#cursor)). A project whose `targets` still names it gets a `retired-target` warning on every sync
- `mars link --json` prints the sync's report and says which directories it linked: see [Which directories were linked](json-output.md#which-directories-were-linked)
- Materialization depends on target and `[settings.native_agents]` (e.g. `.opencode` receives skills/MCP while native agent files follow `harnesses` and `every_agent`)

```bash
mars link claude codex pi    # Copy managed content into .claude/, .codex/ and .pi/ in one sync
mars link .claude            # The directory's own name works too
mars link .opencode          # Copy skills/MCP into .opencode
mars link grok               # Copy skills into .grok/skills/
mars link agy                # Write an `agy` plugin into .agy and list it in .agents/plugins.json
mars link .claude --force    # Same as `mars sync --force`: adopts collisions in every target
mars link .agy --local       # Sync .agy on this machine only
```

---

## `mars unlink`

Stop managing targets and remove Mars-owned content from them.

```bash
mars unlink <target>... [--local]
```

Separate several targets with spaces or commas, as for `mars link`.

| Flag | Description |
|---|---|
| `--local` | Remove `<target>` from `mars.local.toml` only. A target `mars.toml` also names stays linked and keeps its files; one it does not name is removed as below |

**Behavior:**
- Removes each `<target>` from `targets` in `mars.toml` and `mars.local.toml` (`--local`: `mars.local.toml` only). Unlinking the last one unsets `targets`, so routing may again use any installed harness
- Runs the removal a sync runs for a target you took out of `targets` by hand: the next `mars sync` removes what Mars installed there the same way, so `unlink` is for removing it now and for a retired target the config still names
- Treats a target the lock still claims as managed, so an interrupted `link` or `unlink` can be finished
- Rejects `.mars`, the canonical store, which is not a target
- Removes only outputs and config entries owned by the target's lock records, which includes a hook's or MCP server's copy under `.mars/<surface>/<target>/` and its record on a target that takes none of it. For `.agy` that includes its entry in `.agents/plugins.json` and its keys in `.agy/plugin.json`. A config file the removal leaves empty is deleted only if Mars created it, and so is `.agents/` when that leaves it empty; a file you had before Mars wrote to it stays, empty ([ownership](../config/mcp-and-hooks.md#ownership))
- Removes empty ancestor directories, including the target directory when it becomes empty; preserves handwritten or otherwise unowned content
- Removes an output only while it is what Mars wrote. Files you added inside a skill directory stay, silently. An output that differs from its recorded checksum (an edited skill, a tree with a dangling symlink) stays, loses its record, and is reported once per target (`output-kept`); `removed_outputs` counts what was deleted. An output that cannot be deleted (`output-remove-failed`) keeps its record and the rest go on; the command then exits 3 with `"ok": false`, and the next sync or `unlink` retries it
- Says so when a target was not managed, and changes nothing for it. The others are still unlinked: `unlink` refuses no name for being unknown, because there is nothing it could wrongly create
- `--json` prints `targets`, one `{name, removed_outputs, removed_dir}` per target in the order named. `removed_outputs` and `removed_dir` beside it are the total and whether any directory went; `target` is there only when one target was named
- Works for a retired target (`.cursor`): it removes what the lock records, including the MCP servers and hook entries Mars added to `.cursor/mcp.json` and `.cursor/hooks.json` ([Cursor](../config/retired-keys.md#cursor))

```bash
mars unlink .agents          # Remove deprecated .agents target
mars unlink .claude          # Stop managing .claude
mars unlink claude,codex     # Stop managing both
mars unlink .agy --local     # Stop syncing .agy on this machine; the project's own link stays
```

---

## `mars validate`

Run the sync without writing anything and report what it found. Example output and CI use: [Fixing problems](../troubleshooting.md#mars-validate).

```bash
mars validate [--strict] [--provided-root HOST@VERSION=DIR [--exclude-provided NAME]]
```

| Flag | Description |
|---|---|
| `--strict` | Treat warnings as errors |
| `--provided-root HOST@VERSION=DIR` | The host bundle `mars sync` would get (see [`mars sync`](#mars-sync)), so a ref to one of its skills is judged as the sync judges it |
| `--exclude-provided NAME` | Repeatable, with `--provided-root`: judge the bundle without this item, as the sync with the same flag would |

It reports what `mars sync` would, from the same inputs: the skill references of Agents and skills among them (`missing-skill`, `skill-ref.self`, `skill-ref.load-cycle`, `user-only-skill`, `provided-skill-unavailable`, `provided-skill-undeclared`), plus the tool-rule notes only validate prints. Exit code 0 = no errors, 1 = an error, or with `--strict` a warning; 2 = it could not run (a config error, such as a `--provided-root` that is not a directory). `--json` prints `clean`, `diagnostics`, `error_count` and `warning_count`. `--user` validates the user level.

---

## `mars export`

Print what a sync would install, as JSON, and write nothing.

```bash
mars export [--user] [--root PATH]
```

The output is always JSON (`--json` changes nothing). It holds `schema_version` (1), `status` (`complete`), `root` (`kind` and `path`), `dependencies`, `items`, `outputs` and `diagnostics`. Each item names its `kind`, `name`, `source` and the `action` a sync would take; each output names the `dest_path` under `.mars/` it would hold. Agent and skill bodies are not in it.

```text
$ mars export
{"dependencies":[],"diagnostics":[],"items":[{"action":"skip","kind":"agent","name":"hi","source":"_self"}],"outputs":[{"dest_path":"agents/hi.md","item_name":"hi","kind":"agent","source":"_self"}],"root":{"kind":"project","path":"/work/proj"},"schema_version":1,"status":"complete"}
```

---

## `mars check`

Validate a source package before publishing.

```bash
mars check [path] [--verbose] [--offline]
mars check --root PATH
```

| Argument | Description |
|---|---|
| `path` | Directory to validate (default: current directory) |
| `--verbose` | Also list each dropped field per item and target, and `Approximate` mappings |
| `--offline` | Don't fetch `[dependencies]`; pass or fail on the package's own files. See [Without network](#without-network) |
| `--root PATH` | The same directory, named as every other command names its root; `path` wins when both are given, so `meridian mars check <path>` (which appends `--root`) checks `<path>` |

Does not require a mars project (no `mars.toml` needed). It prints the findings in the package's files, one group per file in the order `mars.toml` first and then by path, each with its code and file and each group sorted errors first. What only the binary checks (the `requires-mars` floor, hooks, plugin output, model aliases, dependency resolution) prints after the groups, without a file. Errors exit 1; warnings and info do not. Info prints here and not in a default `mars sync`.

What its files say is the same function `@meridian-flow/mars-schema` exports as `check` (`mars_schema::check`). A level says what the author loses: an error, the file or package won't load or install; a warning, something written won't take effect; info, nothing written is lost.

| Code | Level | When |
|---|---|---|
| `package.requirement` | error | `requires-mars` or `requires-meridian` is not a version requirement (both are reported) |
| `package.primary-agent` | error | `[package.primary] agent` (or the deprecated `primary-agent`) names no agent this package ships. `mars validate` and `mars sync` in the package's repository fail on it too. For a project that installs the package it is `info` for a git source and a warning for a local folder |
| `definition.duplicate-name` | error | two skills with one `name`; reported on each file. An Agent goes by its file name, so two Agents can share a `name` |
| `package-agent.missing` | warning | a `[package.agents.<name>]` names an Agent that is in neither the package nor its dependencies, so it changes nothing |
| `skill-ref.missing` | error | an Agent, a skill, or `[package.agents.<name>.skills]`, names a skill no package of the resolved graph ships. A dependency's own Agent or skill is `skill-ref.dependency` |
| `skill-ref.provider` | error | a ref `<skill>__<provider>` whose provider `[package] uses-providers` doesn't list |
| `skill-ref.self` | warning | a skill names itself in its `skills`, which does nothing |
| `skill-ref.load-cycle` | error | skills load each other in a circle (`a` loads `b`, which loads `a`), reported on each. Move one of the names to `available` |
| `skill.variant-invalid` | error | a skill's `variants/<harness>/SKILL.md` has frontmatter that breaks the rules for a base `SKILL.md`, or is not UTF-8 |
| `skill.no-definition` | warning | `skills/<dir>/` holds files and no `SKILL.md`, so none of it is installed |
| `selection.duplicate-slug` | warning, info | two dependencies install one name after `rename` (warning); a root item and a dependency's (info: the root's is installed) |
| `field.restriction-lost`, `field.execution-ignored` | warning | a translated file lost a restriction, or an ignored `effort`, `mode` or `harness`. A sync reports it as a warning for a dependency's file too, once, with the sync that installs it |
| `definition.name-mismatch` | warning, info | a `name` that differs from the Agent's file name, where it has no effect (warning), or from the skill's folder (info) |
| `agent.description-missing`, `agent.name-missing`, `frontmatter.repaired` | info | no `description` (Claude doesn't load such an Agent), no `name` (the file name is used), a value quoted so YAML could read it |

Every other finding is what `mars sync` applies: definitions against [schema v1](../config/schema-v1.md) (invalid values and malformed YAML are errors, a retired key is a `field.retired` warning, unknown keys are `info`, the deprecated `primary-agent` is a `field.deprecated` warning, a package with no `schema` is an error), and a `skills` ref, an Agent's or a skill's, resolves through the package, its `[dependencies]` and their dependencies, fetched for the check. A dependency that can't be fetched is `[dependency-resolution]`, and one the check lacks after the fetch, or one that could not be read (`unreadable_dependencies` of the function's result), is `[dependency-incomplete]`; all are errors. While the function's `missing_dependencies` or `unreadable_dependencies` is not empty its result is not a verdict: no skill ref was judged. `check` ignores host-provided content, so the verdict is the same on every machine. A symlink is read as its target, as `mars sync` reads it.

`mars check` also reports what depends on a machine, a target or a Mars version, which the function does not:
- Package structure: a package must ship at least one thing consumers can receive:
  - agents or skills (`agents/` or `skills/` at non-hidden depth up to five levels deep, plus package-root `SKILL.md` fallback)
  - exported hooks (`hooks/<name>/hook.toml` with `visibility = "exported"`)
  - MCP servers (`mcp/<name>/mcp.toml` or foreign plugin MCP servers)
  - bootstrap docs (`bootstrap/<doc>/BOOTSTRAP.md` or manifest-declared)
  - model aliases (`[models.*]` in `mars.toml`, with `[package]`)
  - `[dependencies]` (with `[package]`)

  A package with none of those fails. `[package.tools]` only folds into agents the package itself ships, so it does not make an otherwise empty package valid
- Configured plugin output: missing/skipped builds, stale inputs, a different package or Mars
  version, hand-edited or missing generated files, root files left holding an earlier build's
  output, and conflicts at generated package-root paths
- `[package].requires-mars` against the package's floor, which is the highest first-Mars among
  the keys it uses: `schema = 1` and `uses-providers` (0.20.0), `[plugin]` (0.19.0), `[hooks]` in a
  `hook.toml` (0.25.0), a `deny` or `ask` in `[package.tools]` (0.30.0), a `defer` there or in an agent's `tools` (0.56.1), a `load` or a `defer` on an MCP key in either (0.56.8), a `deny` or `ask` on part of an MCP name in either (0.56.11), a `deny` or `ask` on an MCP call's parameter, or on an MCP name with a character Mars turns into `_`, in either (0.56.13), `[package.agents]` (0.55.9), `[package.primary]` (0.56.2), and `skills` or `subagents` in a skill (0.56.14). A missing or lower
  requirement is an error that names the key and the line to write. See
  [mars.toml](../config/mars-toml.md#package-optional). This is about an older Mars, so `mars check` can fail a package `check` accepts
- Plugin compatibility: unknown `[plugin].harnesses` values
- Hooks (`hooks/<name>/hook.toml`) that use `[hooks]`: warns when an `if` sits on an event that is not a tool event (it never matches), and for each event, handler type or matcher a managed target cannot render. See [Declaring Hooks in a Package](../config/mcp-and-hooks.md#declaring-hooks-in-a-package)
- Model names in the package's own Agents (`model`, `models`, `model-policies`): a warning for each
  that is neither an alias nor a model in the models catalog, and for an alias pinned to another
  harness than the Agent's `harness:`, which can never run there. Aliases come from the package's
  `[models]` and from the `[dependencies]` it just fetched, as a consumer would get them.
  `mars.lock` is not read, so a fresh clone and a checkout with an old lock give the same answer,
  and an alias only a `[local-dependencies]` package defines is unknown. The catalog is the
  machine's cached one, which `mars models refresh` fetches. With no cached catalog (a new CI
  machine), Mars can't tell a typo from a real model ID, so it reports no unknown names
- The `source package validates` line, printed only when there are no errors

If a `mars.toml` is present in the target directory, also runs a **field-loss
preview** against the configured managed
targets — reports what each native target cannot express from the source tree's
agents and skills.

`--json` prints `agents`, `skills`, `errors` and `warnings` (strings, with each warning-level finding of a file among them), and `diagnostics`: one `{ source_path, code, severity, path, message }` per finding in a file, info included, in the order above. A `skill-ref.dependency` entry also has `dependency`, with the Agent's or skill's output path as `source_path`. A finding of level info is in `diagnostics` only, except a `field.unknown` note, which is also in `warnings` as it was before `diagnostics` existed.

For a [marketplace](#a-claude-marketplace), `agents` and `skills` add up its plugins, `errors` and `warnings` hold every plugin's (each line starting ``plugin `<name>`: `` when it lists several), and each entry of `diagnostics` from a plugin also has `plugin`, with `source_path` inside that plugin's folder. `plugins` lists `{ name, path, checked, agents, skills, errors, warnings }` per plugin in the marketplace's order: `path` is the plugin's folder (`""` for the marketplace's own), absent for a plugin in another repository, which has `checked: false` and `not_checked` saying why.

```bash
mars check                   # Check current directory
mars check ../my-agents      # Check another directory
mars check --offline         # Check only the package's own files, without network
```

### A Claude marketplace

A folder with a `.claude-plugin/marketplace.json` and no `mars.toml` is a Claude marketplace. `mars check`
checks each plugin it lists in this folder, read as [`mars add --plugin`](#mars-add) installs it:
the entry and the plugin's own `.claude-plugin/plugin.json` decide its files, and the findings are
what that import reports. A marketplace that lists one plugin prints as a package does; with
several, each plugin's verdict follows a ``plugin `<name>` (<folder>):`` heading, and an error in
any of them exits 1. A listed folder that is missing, or an entry `mars add` would refuse, is an
error. A plugin in another repository is named as not checked, not fetched, and does not fail the
check. A `marketplace.json` that does not parse is an error in that file.

```text
$ mars check ./my-marketplace
plugin `writer` (plugins/writer):
  0 agents, 2 skills

  ✗ [definition.duplicate-name] source `my-marketplace/plugins/writer/skills/draft/SKILL.md`: skill name `draft` is also the name of `skills/draft-old/SKILL.md`; ...
  ✗ [definition.duplicate-name] source `my-marketplace/plugins/writer/skills/draft-old/SKILL.md`: skill name `draft` is also the name of `skills/draft/SKILL.md`; ...

  2 error(s) found

plugin `reviewer`:
  ℹ plugin `reviewer` was not checked: it is in https://github.com/acme/reviewer, which `mars check` does not fetch; check it there

2 error(s) found in the marketplace's plugins
```

### Without network

`mars check` fetches `[dependencies]` to judge skill refs, so without network it fails with
`[dependency-resolution]` whatever the package's files say. In a sandbox, a reviewer runs
`mars check --offline` to learn whether the package's own files are right:

```text
$ mars check --offline
  1 agents, 1 skills, 1 dependencies
  the package's own files validate for .mars/ canonical store and native harness targets

  warning: [dependencies-unchecked] not the full check: `--offline` did not fetch `base`, so whether the dependencies resolve, and any skill, agent or model name not defined here, were not checked
  hint: run `mars check` with network access before publishing
```

It exits 1 when the package's own files have an error and 0 when they don't. The
`dependencies-unchecked` warning is in the `warnings` of `--json` too. It covers everything that
needs a dependency's contents: `skill-ref.missing`, `skill-ref.provider`, `skill-ref.dependency`,
`package-agent.missing`, a `selection.duplicate-slug` with a dependency, and model names the package
doesn't define. No dependency is read,
even one at a local `path` or already in the cache. A package with no `[dependencies]` has nothing
to fetch, so it gets the full check and no warning.

Someone who installs a source with no `[package]` doesn't receive its `[dependencies]`, so
`mars check` never fetches them there, with or without network. A skill only a dependency ships is
then a `skill-ref.missing` error, and `dependencies-unchecked` says once that model names the source
doesn't define were not checked. Add `[package]` to publish it with its dependencies.

[`mars version`](#mars-version) always runs the full check, so an offline pass never publishes.

---

## `mars doctor`

Diagnose problems in an installed mars project.

```bash
mars doctor
```

Checks:
- Config validity (parses `mars.toml`)
- Lock file integrity
- Each locked item of a managed target and of `.mars`: file exists on disk, no conflict markers, checksum computability
- Config-lock consistency: dependencies in config match lock entries
- Targets the sync does not manage (a retired one the config still names): their records and `.mars/<surface>/<target>/` copies are not checked
- Target health: each managed target has the expected files with correct content
- Curation files: `mars.curated.toml`, `mars.curated.local.toml` and the user `curated.toml` parse
- What the run read outside the root: a user `config.toml` or `curated.toml` still at the Mars 0.40 location, a set `MARS_CONFIG_DIR`, a home project (with the steps left to move it)
- At the user level (`--user`): files in `~/.mars` that the user `mars.lock` does not record (an old home project's store), named so you can delete them
- Target divergence: reports locally modified files (edited native agents and skills are kept until their package changes them; edited hooks until `mars sync --force`, which resets every diverged item in the project), missing files (`mars sync` restores them), items of the wrong kind (a file where a directory belongs, or the reverse) and items Mars could not read (fix the cause it names); see [troubleshooting.md](../troubleshooting.md#target-divergence)

Exit code 0 = healthy, 2 = an error was found. Doctor checks what is on disk against the lock; it does not judge an Agent's skill references. [`mars validate`](#mars-validate) does. With `--json`, `diagnostics` lists every finding with its `level`, `code` and `message`; `errors` and `warnings` keep listing the messages as before and are deprecated and stay for one minor release. See [Fixing problems](../troubleshooting.md).

---

## `mars repair`

Rebuild managed state from config + dependencies.

```bash
mars repair [--ignore-requires-mars] [--ignore-requires-meridian]
```

It also takes `--provided-root` and `--exclude-provided`, as [`mars sync`](#mars-sync) does.

Runs one forced sync. If `mars.lock` or `.mars/machine.lock` is corrupt, repair rebuilds
that file: `mars.lock` from config plus dependencies, resolving every version again, and
`machine.lock` from `mars.lock` and what the repair installs, so versions stay as they are.
Where `mars.lock` [holds only versions](../config/mars-toml.md#share-marslock-between-machines) and only
`machine.lock` is corrupt, `mars.lock` is not written.
It refuses a lock file a newer Mars wrote, because rebuilding would lose what that Mars
recorded; update Mars instead ([lock versions](../internals/lock-file.md#lock-v3-lifecycle-and-per-target-outputs)).
The corrupt on-disk bytes are replaced only when the full pipeline finalizes successfully. If recovery
encounters unreadable removed-schema hooks, it halts before materialization
and leaves the corrupt lock untouched.

This also works when an interrupted sync left its write journal,
`.mars/pending-canonical.json`, behind the corrupt lock: repair claims each pending
output whose bytes match what the interrupted sync recorded, and refuses one you
edited since, so you can move it aside first. A lock that changed after the
interruption but still parses (a `git pull`, a merge) needs no repair: a plain
`mars sync` recovers the same way.

---

## `mars cache`

Manage the global source cache.

```bash
mars cache <info|clean>
```

### `mars cache info`

Show cache location and disk usage (total, archives, git clone cache; `archives` holds one directory per fetched commit).

- Prints cache path plus total size breakdown.
- Supports `--json` with `path`, `total_bytes`, `archives_bytes`, and `git_bytes`.

### `mars cache clean`

Remove cached source trees (archives + git clones).

- Removes cache contents while preserving the cache directory structure.
- Prints reclaimed bytes (total, archives, git) and supports `--json`.

---

## `mars models`

Model identity, catalog metadata, and the human harness-model inventory are
separate commands:

```bash
mars models refresh
mars models list [--all] [--live] [--harness NAME] [--match GLOB] [--refresh-models|--no-refresh-models]
mars models aliases [--refresh-models|--no-refresh-models]
mars models catalog [--refresh-models|--no-refresh-models]
```

`mars models refresh` prints how many models it fetched and how many of them the project's
`catalog_providers` let through; `--json` carries both, as `fetched_models_count` (`null` when
it served stale data) and `models_count`.

`mars models refresh` fetches the models.dev catalog now and waits for it. Every other models
command (and `sync` and `build launch-bundle`) reads the catalog from disk and, when it is older
than `models_cache_ttl_hours` (24 by default), starts a refresh in the background and carries on
with what it has. `--refresh-models` makes that refresh synchronous; `--no-refresh-models` and the
`MARS_OFFLINE` environment variable read the disk only and start nothing. The catalog is shared by
every project on the machine. Why it behaves this way is in `src/models/.context/`.

### `mars models list`

Lists curated harness×model rows from installed-harness Possible evidence plus
literal declarations. The default view shows effective `show` rows; `--all`
includes hidden rows and their decision tier. Rows that
[`disabled-models`](../config/choosing-models.md#disable-models-labs-or-providers) covers are left
out too: the listing ends with a line counting them (`left_out` in `--json`, present only then), and
`--all` shows them with ELIGIBILITY `disabled` and the entry and file at the end of the row
(`disabled: true` and `disabled_reason` in `--json`). `--harness` accepts a registered
harness name; `--match` is an ad-hoc case-insensitive glob over the exact launch
model ID (`*` crosses `/`). Neither narrowing option changes curation or routing.
`--live` adds fixed-harness routing eligibility (`eligible`, `unverified`, or
`blocked`) and its reason; it never substitutes a different provider's model.
Probe-backed rows use retained listing evidence. A declared row for an
uninstalled harness is shown with `blocked/not_installed` under `--live`.

Text columns are HARNESS, MODEL (exact harness launch ID), PROVIDER, ORIGIN
(`possible`, `both`, or `declared`), VIA (`catalog`, `listed <age>`,
`listed <age>, refresh failed`, or `—`),
CURATION, ELIGIBILITY, and ALIASES. `--json` returns `models` rows with
`harness`, `harness_model_id`, `model_id`, `provider`, `origin`, full `provenance`,
`via`, `aliases`, `curated: {decision,tier}`, and `eligibility`/`reason`.
`eligibility` and `reason` are always present: both are `null` without
`--live`, except on a disabled row; with `--live`, eligibility is a string or `null` if no assessment
can be associated with that exact row, and reason is a string or `null`.
`provider` and `provenance` may be `null`; enumerated provenance
includes `probe`, `observed_at`, `auth_gated`, `latest_attempt_ok`, and
`last_error`. Harness and probe IDs use registry names, including `opencode`.
Top-level `diagnostics`, `routing_diagnostics`, `cache_warning`, and
`cache_refresh` report
problems without dropping rows. An installed in-scope harness without a
retained listing appears in `diagnostics`; a failed attempt includes its last
error. A retained listing with a failed latest refresh remains visible in row
provenance and also emits one top-level diagnostic per harness, even if every
row is hidden by curation.
`cache_refresh.status = "stale"` identifies last-good catalog data and `cache_refresh.refresh.status` says whether a background refresh started; it never reports that the fetch succeeded.

### `mars models aliases`

Lists statically resolved consumer, dependency, and built-in model aliases.
It never applies curation or probes harnesses. `--json` returns `aliases`
with `name`, `model_id`, `provider`, `harness`, `harness_candidates`, `mode`,
and alias metadata. `harness` is nullable static authored preference;
`harness_source` is not emitted because no route has been assessed. Meridian's
alias inventory should use this command. With `catalog_providers` set, both
`models aliases` and `models list` hide what is on a provider outside it: `models aliases` ends with
a line counting what it left out (`left_out` in `--json`, present only then), and `models list --all`
shows the hidden rows (`decision: hidden`). `models aliases` lists an alias of a disabled model like
any other; `models resolve` on it fails and names the entry.

### `mars models catalog`

Lists raw models.dev cache entries, independent of curation, installed
harnesses, and harness scope. It never probes harnesses. `--json` returns
`catalog` with each entry's `id`, `provider`, `description`, `release_date`,
`context_window`, `max_output`, and `cost_input`, `cost_output`,
`cost_cache_read`, `cost_cache_write`, `cost_reasoning` fields (optional
metadata and numeric fields are nullable). Meridian's exact-ID guard and
catalog sync should use this command. The old list-all `harness`,
`harness_candidates`, `matched_aliases`, `runnable_paths`, and `availability`
fields do not exist here.

`--include`, `--exclude`, `--providers`, `--no-visibility`, `--catalog`, and
`--unavailable` were removed from `models list`. Put display rules in
[`mars.curated.toml`](../config/choosing-models.md#curated-model-rules-the-file-format). Legacy
`[settings.model_visibility]` in `mars.toml` or `mars.local.toml` is no longer read, like any
key Mars has no field for. A dependency package's consumer-only settings are ignored by
manifest loading and never require the consumer to migrate upstream files.

### `mars models prompting`

Print the prompting guidance for an alias or an Agent, with the alias's `note` after it when it has one.

```bash
mars models prompting <reference> [--refresh-models|--no-refresh-models] [--json]
```

The reference is an Agent's name or a model alias; when both match, the Agent wins. For a model alias (`gpt55`), Mars prints the alias's `prompting` text. For an Agent, it prints the guide its list of models declares (with the config's `[agents.<name>]` applied), one line for each entry that has a `when`, ahead of the alias's text.

```text
$ mars models prompting coder
Model guide for coder:
- model-glob `gpt-*`: for small edits
```

Each line is the entry's kind (`alias` or `model`) and name, then its `when` text. `--json` returns `ref`, `ref_kind` (`agent` or `alias`), `agent_name`, `model_alias`, `model_name`, `found` and `prompting`. An unknown reference exits 1. See [`when`](../config/schema-v1.md#model-policies).

### `mars models resolve`

Show what an alias or a model ID runs, and what it gets: the harness, and in `--json` the `default_effort`, `autocompact` and `autocompact_pct` its [aliases](../config/choosing-models.md#set-a-models-effort-compaction-and-prompting-guidance) set.

```bash
mars models resolve <alias|model-id> [--refresh-models|--no-refresh-models]
```

```bash
mars models resolve opus
```

### `mars models alias`

Add a pinned alias to the `[models]` table of the config file this level writes (`mars.toml`, or the user level's with `--user`), or with `--user-config` to your user config (`config.toml`, which every project reads). It is the one step for a new model: it names the model, checks that something can run it, and can put it in agents' lists.

```bash
mars models alias <name> <model-id> [--harness HARNESS] [--description TEXT] [--note TEXT]
                  [--for AGENT[,AGENT...] [--backup | --first]] [--user-config]
```

| Argument/Flag | Description |
|---|---|
| `name` | Alias name to create |
| `model-id` | Concrete model ID to pin |
| `--harness` | Pin the alias to this harness. Without it the alias has no harness and routes by what the harnesses list, as a model named with `-m` does (before 0.42.0 it wrote `harness = "claude"`, which cannot run a model Claude does not serve) |
| `--description` | Optional human-readable description |
| `--note` | The alias's `note`: rules or cautions shown with it |
| `--for AGENTS` | Add the alias to these agents' `models` in the same file, as an on-request entry after `"..."`: `models = ["...", { model = "qwen", no-fallback = true }]`. The agent keeps the package's list and its updates. An agent whose line has no `"..."` is appended to. A model the line drops (`{ model = "x", drop = true }`) loses its drop and is placed, since you asked for it by name |
| `--backup` | With `--for`: a backup (tried when the entries before it cannot run) instead of on-request |
| `--first` | With `--for`: the agent's default instead. The line gains the alias at the front; with `"..."` the package's list follows as backups |
| `--user-config` | Write to your user config (`config.toml`), which every project on the machine reads, instead of this level's file |

The command decides the alias's route the way a launch's `-m NAME` does, prints it, and writes nothing when no harness can run the model (exit 2, with the launch's error). A harness model listing older than 60 seconds is read again before the model is rejected, so a model added to a harness a moment ago is found. A name in `--for` that is not an installed agent fails before anything is written. When the file already has an entry for the alias, the new `model` and `harness` replace its routing and its other fields stay. With `--for`, a model the agent already runs keeps its role: the command writes nothing for it and says so (`already in the models of X as its default; left as it is`; `already_listed` in `--json`), unless `--first` or `--backup` asks for another role. The file's comments and formatting are kept; the write is atomic. `--json` adds `route`, `agents` and `placement` to the output.

```bash
mars models alias opus claude-opus-4-6
mars models alias fast gpt-5.3-codex --harness codex --description "Fast coding model"
mars --user models alias qwen opencode-go/qwen3.8-flash --note "bulk reads only" --for explorer,coder
```

---

## `mars build`

Build artifacts from static project state.

```bash
mars build <launch-bundle|plugin> ...
```

### `mars build plugin`

Build installable plugin trees from a publishable package and the complete graph that `mars sync`
installs in that package's own checkout: its items plus dependencies under its own
`[dependencies]` filters, renames, and visibility rules.

```bash
mars build plugin [PATH] [--out <dir>] [--verbose]
```

`PATH` defaults to the detected project root. A relative `PATH` resolves against the working directory when it exists there; otherwise, with an explicit `--root`, against that root. `--verbose` lists every field a tree's agents do
not carry; by default only what you wrote and can fix is reported (see
[lossiness](../config/agent-compilation.md#lossiness-model)). With an explicit path the command can run outside
a Mars project. The build uses only `mars.toml` publish state: it does not read `mars.local.toml`,
the user `config.toml`, `mars.lock`, `.mars/`, project target configuration, or installed harness
model catalogs.

Without `--out`, `[plugin]` is required and the command writes `[plugin].dir` (default `plugin`).
The configured build also writes the Claude marketplace catalog plus the root OpenCode
`package.json`. With `--out`, Mars writes only the output directory and accepts a package without
`[plugin]`; an explicit destination cannot resolve to the configured directory.

The output is an owned nested artifact:

```text
<dir>/
  claude/    # Claude, Codex, and Grok
  opencode/  # OpenCode
  agy/       # Antigravity
  .mars-plugin.json
```

Only trees selected by `[plugin].harnesses` are written. The shared Claude tree contains native
agents, skills, exported hooks, exported MCP servers, and `.claude-plugin/plugin.json`; Codex
loads its skills, hooks, and MCP servers but not its agents. OpenCode receives an npm-shaped package that registers skills, agents and MCP servers and
composes default-export native hooks. Antigravity receives a standalone plugin directory with a root `plugin.json`, `agents/<name>.md` (explicit native `tools` allowlist, no `model`), `skills/<name>/SKILL.md` (with bare `/skill` references), `mcp_config.json` (`${PLUGIN_ROOT}`), and keyed `hooks.json` (for native `[targets.".agy"]` hooks; translated `[hooks]` are left out with a `plugin-agy-translated-hooks` warning because they need `mars` at runtime), and writes no package-root catalog file. `[hooks]` renders for Claude and OpenCode; a hook that renders nothing in a tree and has no native hook for it warns `plugin-native-hook-dropped` (see [Plugin builds](../config/mcp-and-hooks.md#plugin-builds)).

Mars records generated file hashes, input and dependency identities, version, and root-file
ownership in the sentinel. It atomically replaces owned output, recovers interrupted staging, and
refuses a non-empty directory or root file it does not own. See
[Build plugins](../publishing.md#build-plugins-for-harness-marketplaces).

### `mars build launch-bundle`

Build a harness-targeted launch bundle — a JSON artifact containing routing, execution policy, prompt surface, and tooling metadata for spawning an agent.

```bash
mars build launch-bundle [--agent NAME] [--model TOKEN] [flags]
```

A project whose `min_mars_version` the running Mars does not meet fails with `[compat-version]` and exit 2, and prints no bundle. A `min-mars-version-low` warning (a file that uses a newer key without a `min_mars_version` that says so) belongs to the author: `mars sync` prints it and the bundle's `warnings[]` does not.

**Two modes:**

**Ad-hoc mode** (no `--agent`):
- Requires `--model <token>`
- Does **not** require a `mars.toml` project — runs from any plain directory
- Uses no agent profile; routing is driven by `--model` and the installed harness environment

**Agent/profile mode** (`--agent <name>`):
- Reads the winner sync recorded in `.mars/agents/<name>.md`, reading host-won agents from `--provided-root` in place and falling back to `--provided-root` only for names no sync recorded ([Provided content](json-output.md#provided-content))
- Requires a `mars.toml` project; an agent from `.mars/agents/` needs `mars sync` to have run, and a provided agent does not
- An agent no layer has fails with exit 3 and the JSON error code `agent_not_found`
- Inherits the profile's fields (models, harness, effort, approval, sandbox, network, skills, tools, model-policies)
- The model is `--model`, else (when `--inherited-rank above-profile` is passed) `--inherited-model`, else the default of the agent's list (the `[agents.<name>]` overlay's `models` or `model`, else the profile's), else (under the default `below-profile` rank) `--inherited-model`, else `settings.default_model`. Without `--model`, the list's backups follow the default, in order, and an unrunnable `--inherited-model` is skipped with a warning.
- The list is built once for every caller: launch, native copies, plugin builds, `mars agents show` and `mars models prompting`.
- Effort, approval, sandbox and network follow the [precedence chain](../config/schema-v1.md#model-policies): CLI flag, the overlay's entry or rule for the chosen model, the overlay field, the profile's entry or rule, the profile's own value, inherited defaults (`--inherited-{effort,approval,sandbox}`, which move immediately below CLI flags when `--inherited-rank above-profile` is passed), `[[settings.model-policies]]`, then (`network` only) `[settings]` and user-config `default-network` or (`effort` only) `--config-effort` and the alias's `default_effort`.

| Flag | Description |
|---|---|
| `--agent <name>` | Agent name from `.mars/agents/<name>.md`. Omit for ad-hoc mode. |
| `--provided-root <dir>` | A host's bundle directory, read in place for host-won items and names no sync recorded; see [Provided content](json-output.md#provided-content). The `[agents.<name>]` overlay applies to a provided agent as to an installed one. |
| `--exclude-provided <name>` | Repeatable, with `--provided-root`: the bundle's agent or skill with this name or path is not found, unless the project or user level has its own. |
| `--model <token>` | Model token or canonical model ID. Required in ad-hoc mode; overrides profile in agent mode. |
| `--literal-model` | Treat `--model` as a literal model ID and skip alias lookup; an empty ID pins the harness default. |
| `--harness <name>` | Override harness target (`claude`, `codex`, `opencode`, `pi`, `agy`). `agy` can also be selected without a pin. Meridian 0.31 runs agy headless for spawns and execs it for `meridian agy`; the bundle's `harness_model` is one `agy` slug that carries the effort too ([Antigravity slugs](../config/agent-compilation.md#agy-model-and-effort)). |
| `--exclude-harness <name>` | Leave a harness out of this invocation. Repeatable; cannot widen the project's targets. |
| `--spawner-model <model>` | Spawning session's model ID; used when the agent sets `cross-family` ([Cross-family selection](../config/choosing-models.md#run-an-agent-on-a-different-lab-from-its-spawner)). |
| `--refresh-models` / `--no-refresh-models` | Refresh the models catalog and harness probes now and wait, or read the disk caches only. |
| `--effort <level>` | Override effort: `auto`, `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`. `auto` sends no effort; `none` asks for reasoning off. The bundle carries the level the model and harness take, with a warning when it moved; see [Effort](../config/schema-v1.md#effort). |
| `--config-effort <level>` | The caller's own configured effort (Meridian's `primary.effort`), same values as `--effort`. Below the Agent's and the model policies' effort, above the alias's `default_effort`; its source is `config`. |
| `--approval <mode>` | Override approval: `default`, `auto`, `confirm`, `never`. |
| `--sandbox <mode>` | Override sandbox: `default`, `read-only`, `workspace-write`, `danger-full-access`. |
| `--inherited-rank <rank>` | Where `--inherited-*` settings rank relative to the agent's profile and `[agents.<name>]` overlay: `below-profile` (default, for a new `-a` or fallback agent) or `above-profile` (for a same-agent `--from`, immediately below CLI flags). |
| `--inherited-model <token>` | Model token inherited from a source session. Under `below-profile`, used only when `--model` is unset and the agent sets no default of its own (above `settings.default_model`), and never moves a launch off a reachable agent `harness`. Under `above-profile`, tried first ahead of the agent's default (when `--model` is unset) and allowed to route off the profile's harness. In both ranks, if it cannot run (unknown alias, unavailable or excluded harness), the launch warns `skipped inherited model` and falls back to the agent's default, backups, or the harness's default model. Its source is `inherited`. |
| `--inherited-harness <name>` | Harness inherited from a source session. Ranked below or above the agent's profile and overlay `harness` according to `--inherited-rank`, above alias and config defaults, and ignored when the chosen model came from a higher layer. A preference, never a hard pin: when it is not installed, is excluded or can't run the model, the launch warns `skipped inherited harness` and routes on the next layer's harness (the overlay's or profile's, then the alias's, then the harness order). Its source is `inherited`. |
| `--inherited-effort <level>` | Effort inherited from a source session, same values as `--effort`. Ranked below or above the agent's profile, overlay and their model policies according to `--inherited-rank`, above `[[settings.model-policies]]`, `--config-effort` and the alias's `default_effort`; its source is `inherited`. |
| `--inherited-approval <mode>` | Approval inherited from a source session, same values as `--approval`. Ranked below or above the agent's profile, overlay and their model policies according to `--inherited-rank`; its source is `inherited`. |
| `--inherited-sandbox <mode>` | Sandbox inherited from a source session, same values as `--sandbox`. Ranked below or above the agent's profile, overlay and their model policies according to `--inherited-rank`; its source is `inherited`. |
| `--network <mode>` | Override shell network mode: `allow`, `deny`, `allowlist`. Built-in web tools remain controlled by `tools: web`. |
| `--network-allow <host>` | Add an allowed host. Repeatable; accepts exact hosts, IPs, `*.x`, and `**.x`. |
| `--network-deny <host>` | Add a denied host. Repeatable; uses the same host grammar. |
| `--skill <name>` | Add extra skills by name, with the [companions](../config/skill-compilation.md#skills-and-subagents) they load. Repeatable; also accepts `--skill a,b`. |
| `--agent-tool-rules <path>` | JSON file (`-` reads stdin) of tool rules that replace the agent's own profile and overlay rules; see below. |

The bundle is JSON, described field by field in [JSON output](json-output.md#the-launch-bundle).

---

## `mars agents` and `mars skills`

Inspect the installed agents or skills, after variants and overrides are applied.

```bash
mars agents [list] [--mode MODE] [--model-invocable] [--source NAME] [--exclude-harness HARNESS]... [--spawner-model MODEL] [--provided-root DIR [--exclude-provided NAME]...]
mars agents show NAME [--exclude-harness HARNESS]... [--spawner-model MODEL]
mars agents [list | show NAME] --as-config[=user|project|local]
mars agents set NAME --models A,B,C [--user-config]
mars skills [list] [--type TYPE] [--model-invocable] [--source NAME] [--provided-root DIR [--exclude-provided NAME]...]
mars skills show NAME
```

| Flag | Description |
|---|---|
| `--mode MODE` | Agents only: `primary` or `subagent` |
| `--type TYPE` | Skills only: match `metadata.type` exactly |
| `--model-invocable` | Only items a model may pick for itself |
| `--source NAME` | Filter by dependency name |
| `--exclude-harness HARNESS` | Agents only, repeatable: route as `build launch-bundle --exclude-harness` does. Cannot widen the project's targets |
| `--spawner-model MODEL` | Agents only: spawning session's model ID, routed as `build launch-bundle --spawner-model` does when an agent sets `cross-family` |
| `--as-config[=FILE]` | Agents only: print each agent's list of models as the `[agents.NAME]` lines to paste into `FILE`: `project` (`mars.toml`, the default), `user` (your user config, read by every project) or `local` (`mars.local.toml`). Write it with `=`. Not with `--json` |
| `--provided-root DIR` | A host's bundle directory, read in place for host-won items and names no sync recorded; see [Provided content](json-output.md#provided-content) |
| `--exclude-provided NAME` | Repeatable: hide the `--provided-root` bundle's item with this name or path from `list` and `show`. Accepted before or after `list`/`show`; without `--provided-root` the command fails |

The table shows name, mode or type, `M-INV` (model-invocable), scope (`root` or `provided`) and description. `--json` prints `{"agents": [...]}` or `{"skills": [...]}`; each entry has `name`, `description`, `mode` (agents; `subagent` when the profile omits it, and `--mode subagent` matches such agents) or `type` (skills), `model-invocable`, `scope` and `source_path`. Agent entries add these fields:

- `native-harnesses`: the harnesses the last `mars sync` installed the agent into natively. Always empty for a `mode: primary` agent (launched as its own session) and for a `fanout` agent (launched by `meridian spawn`), even where `every_agent = true` wrote its file.
- `fanout`: `true` when `[settings.meridian.fanout].agents` names it: it is launched by `meridian spawn` only.
- `subagents`: the agents it is offered to start: the profile's list and those of the skills it loads, with the config's [`subagents`](../config/mars-toml.md#subagents-in-an-overlay) applied.
- `default` and `models` (`--json` only): what the agent runs on, and every model in its list (`role` `default`, `backup` or `on-request`, with each alias's `description` and `note`), from cached data with no harness probe; see below. A disabled model is in `disabled_models` instead.

`show` prints the same entry for one item, plus `user-invocable`, `skills` (as `skills_structured` too, split into `load` and `available`) and `subagents`, and for agents the full launch profile. A skill's lists are its own; an agent's include what the skills it loads bring in. For an agent, `model` is the default of its list of models with the `[agents.<name>]` config applied (empty when there is none).

The JSON of `list` and `show` (the `default` and `selected` routes, each model entry's `role` and `reason` codes) is in [JSON output](json-output.md#what-an-agent-runs-on).

The text form of `show` prints the same: a `runs on:` line (the selected route and the file that decided it), then one row per entry with harness, effort, `when` (or the first sentence of the alias description), the alias's `note` in brackets and the reason in brackets. Reasons in text are sentences (for example `reading opencode's model listing failed`, a note on an unverified route that still runs the model); the codes stay in `--json`. The header fields (`harness`, `approval`, `sandbox`, `network`, `effort`) are what a launch uses, with the config's `[agents.NAME]` applied, as `build launch-bundle` reports them. Text `list` adds a `RUNS ON` column, `model · harness`, from the same `default` the JSON carries, and a line under the table for each disabled model: how many agents list it, whose default it is, and the entry and file that disabled it.

`list --json` and `show --json` carry the command's warnings (an agent file skipped as unreadable) in `warnings`, an array of the lines the text form prints on stderr; under `--json` they are not printed.

A name that matches nothing fails with exit 3 and, with `--json`, the error code `agent_not_found` or `skill_not_found`. `--source` keeps only items from that dependency, so it leaves out provided items. A failing `show` still carries what `list` would have warned about (an agent file skipped for bad frontmatter, say): `--json` adds a top-level `warnings` array of strings beside `error`, and text prints them before the error. Meridian's `meridian spawn subagents` reads `mars agents --json`.

`--as-config` prints, for `show NAME` or for every agent `list` keeps, the agent's list as the chosen file sees it (the profile and the model lines of that file and the files below it) as one `models` line, under a comment naming the file and what to do with the table: replace its `model` line, its `models` line, both, or add a `models` line when it has neither. A file of the root is named by file name; the user config, and every file at the user level (`mars --user`), by its path. Pasted unchanged, the agent runs as before; edited, it runs on the edit. Every entry is spelled out, with the `when` and settings the chosen file itself wrote, on-request entries say `no-fallback = true`, and a backup the files below hold on request (a `model` line promoted it) says `no-fallback = false`; what a lower file or the package set flows through a bare entry. The line ends with `"..."` unless the file's own line has none (a comment then says the line replaces the list below); with no default in the package, `"..."` comes first, where the harness's own pick is. A model that can't run on this machine keeps its entry, with the reason as a comment: the same line serves your other machines. On-request entries the list holds ahead of its default print after it, which changes no launch. A comment names a file above that also edits the list, since the edit may not show through it. The output is TOML.

`mars agents set NAME --models A,B,C` writes that agent's `models` line in `[agents.NAME]` of the config file this level writes (`--user` for the user level's, `--user-config` for your user config, which every project reads), default first; a `...` entry stands for the list the layer below produces. It replaces the `models` line and removes a `model` line in the same table that the new line makes inert (a line with no `...` replaces the list below, so `model` applies to nothing), and says so; any model that stays in the line keeps its per-model entry settings (`when`, `no-fallback`, `effort`, `approval`, `sandbox`, `network`, `append_instructions`), except promoting an on-request entry to default drops its `no-fallback` mark. The output names each setting it kept and its value, to be removed by editing the file (`kept_settings` in `--json`: `[{"model": "terra", "settings": {"approval": "never"}}]`), and each model it names that stays on request, marked so by this file or a layer below it (`on_request` in `--json`: model names). The line's drop entries (`{ model = "x", drop = true }`) stay when the new line has `...`, after the names and in front of `...`, and the output names each one it kept (`kept_drops` in `--json`); a line with no `...` has nothing to drop from, so they go. A model the new line names loses its drop. A model listed twice, `...` twice, and a name that is neither an alias nor a model the catalog lists (the check of `build launch-bundle -m`; a catalog that lists nothing cannot say, so it refuses nothing), fail. It adds `min_mars_version = "0.42.0"` under `[settings]` of the file it writes when that file lacks it (`"0.45.4"` when the line keeps a drop). A name no installed agent has fails with exit 3. The file's comments and formatting are kept.
