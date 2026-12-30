# Sync Pipeline

Every mutating command (`add`, `remove`, `sync`, `upgrade`, `override`, `rename`,
`repair`) enters the same pipeline. The pipeline normally resolves the full
desired state before materializing it. Recovery commands have one intentional
early-return path after resolution: the recovery halt described below may
persist only the user's config mutation.

## Pipeline Overview

The pipeline is implemented as typed phase functions in `src/sync/mod.rs`. Each phase consumes the prior phase's output struct by value (move semantics, no cloning).

```
user config.toml + mars.toml + mars.local.toml
        │
        ▼
┌─────────────────┐
│  1. Load Config │  Acquire sync lock, load config, apply mutations, merge effective config
└────────┬────────┘
         ▼
┌─────────────────┐
│  2. Resolve     │  Fetch sources, discover transitive deps, merge model aliases.
│                 │  PREPARE: each dep, then .mars-src and the local package,
│                 │  through mars_schema::prepare (read strictly, no writes)
└────────┬────────┘
         ▼
┌─────────────────┐
│  Gate           │  Any prepared error fails the sync here, before anything
└────────┬────────┘  is materialized. Then project prepared bytes + overlays
         │           into an ephemeral staging TempDir
         ▼
┌─────────────────┐
│ Recovery Halt?  │  For recovery commands, persist user intent and return
└────────┬────────┘  if removed-schema hook content is unreadable
         │ continue
         ▼
┌─────────────────┐
│  3. Build Target│  Take the selected items from the graph, apply renames, pick one
│                 │  source per name. Local (_self) items are projected before
│                 │  hashing, so the diff compares the installed form.
└────────┬────────┘
         ▼
┌─────────────────┐
│  4. Create Plan │  Diff target vs lock + disk → Add/Update/Conflict/Orphan → actions
└────────┬────────┘
         ▼
┌─────────────────┐
│  5. Apply Plan  │  Write resolved content to .mars/ canonical store (atomic writes)
└────────┬────────┘
         ▼
┌─────────────────┐
│  6. Sync Targets│  Copy from .mars/ to each configured target directory
└────────┬────────┘
         ▼
┌─────────────────┐
│  7. Finalize    │  Write lock, persist dep model aliases, build report
└─────────────────┘
```

### Phase handoff structs

| Phase | Struct | Key contents |
|---|---|---|
| 1 | `LoadedConfig` | `Config`, `LocalConfig`, `EffectiveConfig`, `old_lock`, `sync_lock` (a dry run holds it only when `.mars/sync.lock` already exists) |
| 2 | `ResolvedState` | `LoadedConfig` + `ResolvedGraph` + the moves an upgrade reports (`dependency_moves`) + the scratch generation (`preparation`) |
| 3 | `TargetedState` | `ResolvedState` + `TargetState` + validation warnings (the rename index is used inside `build_target` and dropped) |
| 4 | `PlannedState` | `TargetedState` + `SyncPlan` |
| 5 | `AppliedState` | `PlannedState` + `ApplyResult` |
| 6 | `SyncedState` | `AppliedState` + `Vec<TargetSyncOutcome>` + what the compiler's later stages recorded: config-entry records and outputs, rewritten hook files, changed MCP files, and compiled and removed native agent outputs |

In a dry run, phase 1 takes the sync flock only when `.mars/sync.lock` already exists (it never
creates it or runs cleanup sweeps), so a preview (`mars sync --diff`, `mars validate`,
`mars version`'s validation) creates no project paths. Taking an existing lock keeps the preview
from reading `mars.lock` and the intent journal while a real sync rewrites them. Both real and
dry-run syncs stage into an ephemeral temporary directory outside the project.

Every later phase runs in a dry run too, and each step takes `dry_run` where it would write. The
plan's items go to a temporary directory instead of `.mars/`, `AppliedStore` gives target sync and
the compiler the store as the sync would leave it, and `finalize` builds the new lock and hands it to
`recovery::publish`, whose writers compare the lock files, `native-agents.json`, `ignore-rules.json`
and git's `info/exclude` with what is there. The interrupted-write records
(`pending-canonical.json`, `pending-targets.json`) are not compared: what is left in one after its
lock is written changes nothing, and anything else in it shows as a write of its own. So the preview's report and a sync's come from the same code. `mars validate` and the
other checks take the same path and drop the messages about files in the targets.

A `DiagnosticCollector` is threaded through all phases. No `eprintln!` in library code — all warnings/info go through structured diagnostics.

## Step Details

### 1. Load Config (`load_config`)

Acquires `.mars/sync.lock` via advisory file locking, then loads `mars.toml`, `mars.local.toml` and the user `config.toml` (`~/.mars/config.toml`, or under `MARS_HOME`). If the command includes a mutation and `mars.toml` doesn't exist, an empty config is created (auto-init for `mars add` on a fresh project).

Under the sync lock, applies the command's mutation atomically:

| Mutation | Source |
|---|---|
| `UpsertDependencies` | `mars add`, with one source or several, and the targets it links |
| `RemoveDependency` | `mars remove` |
| `LinkTargets` | `mars link`, `mars init --link` |
| `SetOverride` | `mars override` |
| `SetRename` | `mars rename` |

`UpsertDependencies` carries `link` (`LinkOnAdd`: explicit `--link` targets, auto-detection of harness folders for the first package of a project with no `targets` or `[package]`, or none), resolved under the sync lock before applying `link_in_project`, so the dependency and its apps are saved by one sync or not at all. `mars add` resolves in `ResolutionMode::Maximize` for the added names only, so a re-add takes the newest release its spec allows. With no target managed afterwards, `load_config` holds a `no-app-linked` warning on the added dependencies' records.

For `UpsertDependencies`, filter replacement is atomic: if any filter field is present in the new entry, the entire filter config replaces the existing one. If no filter fields are set (e.g., version bump only), existing filters are preserved.

`SetRename` carries the lock's record of the item at the given path: its source, kind and source checksum. `set_rename` finds the item that source installs there in the resolved graph and writes its full path in the package. `check_rename` then requires the built target to install that same item, by checksum, at the new path, with no other item offered under that name and none that now comes before it at the old one. Otherwise the command fails before `mars.toml` is written.

Then folds the layers into `EffectiveConfig`, lowest first: user `config.toml`, `mars.toml`, then `mars.local.toml` (`config::layering::fold`). For each dependency:

- Validates `url` XOR `path` (exactly one required)
- Validates filter combinations (see [configuration.md](../config/mars-toml.md#filter-mode-rules))
- Applies local overrides (path replaces URL, preserves original git spec)
- Computes `SourceId` for each dependency (git URL or canonical path)
- Rejects `_self` as a dependency name (`_self` is reserved for local package items from the current project)

### 2. Resolve (`resolve_graph`)

Fetches sources, resolves concrete versions, and prepares each package.

**Preparation (dependency packages).** After selecting a concrete version and applying `subpath` (or fetching a marketplace plugin's files), the resolver core (`mars_schema::resolve`) reads the tree through the answerer, calls `mars_schema::normalize` and keeps the result, a `Prepared`, on the graph node. The authored tree is never modified. See [Preparation and the gate](#preparation-and-the-gate).

**Algorithm (src/resolve/mod.rs):**
1. Fetch dependencies from EffectiveConfig
2. Read `mars.toml` manifests in source trees to discover transitive dependencies (including the skills that agents and skills name)
3. Settle each package's constraints (`mars_schema::version::settle`: one pin, or a pin beside a range refuses)
4. Select concrete versions (`mars_schema::version::keeps_lock`, then `select`, the rule below; `choose` is all the steps for a caller with no tags to avoid listing, such as the WASM package's `selectVersion`)
5. Select the items the consumer installs (`mars_schema::selection::select`, one pass over the settled graph; it computes the registry order skill refs resolve in). Selection places the skills an Agent or an installed skill names; a ref it cannot place fails nothing here, because the graph lacks the project's own `.mars-src` items. The Validate step judges every ref against what was installed.

**Version selection strategy:**

| Mode | Strategy | Used by |
|---|---|---|
| Normal | The locked version or bare commit when it still satisfies every constraint, including a dependency with no `version` (whether or not its tag still exists upstream; a commit-only lock holds when no constraint is a semver range), otherwise the newest compatible version | `mars sync`, `mars add` |
| Maximize | The newest compatible version, ignoring the lock | `mars upgrade` |
| Frozen | The locked version, or an error | `--frozen` |

Mars never picks the oldest version that satisfies the constraints. A sync keeps what the lock recorded, so versions move only when a constraint stops allowing the locked one or `mars upgrade` asks.

**Two resolutions.** Where `mars.lock` [holds only versions](lock-file.md#version-4-only-versions), its rows
are what `mars.toml` resolves to without this machine's `[overrides]`, engine limits or missing
commits (`sync::shared`). A machine that one of these affects resolves a second time, with them,
for what to install; the versions it takes instead are `stand_ins` in `machine.lock`. With
`--frozen`, the first has to give exactly the rows in the file, and the second takes everything but
the overridden packages from them. If the first fails, nothing is written, except by a plain sync
with an override active or a locked commit gone: that one keeps the rows and installs.

**Lock replay:** When a lock file exists, the resolver tries to reuse locked commits for sources whose version constraints haven't changed. This makes locked `mars sync` deterministic and offline after the first install (no remote upgrade-hint scan runs during `mars sync`; `--no-upgrade-hint` is kept as a deprecated no-op). `mars outdated` and `mars upgrade [--diff] [name...]` resolve with `Mode::Upgrade`, and a finished sync or upgrade reports each dependency whose version or commit moved (`moved_dependencies`). In `--frozen` mode, lock replay failures become hard errors (the lock must fully reproduce the previous state).

**Source types:**

| Source | Resolution |
|---|---|
| Git with version constraint | List tags → filter by semver constraint → select version → fetch tree |
| Git without version | Fetch HEAD (default branch tip) |
| Git with ref pin | Fetch the specific branch/commit ref |
| Local path | Resolve to canonical path, no version logic |

Additionally, this phase merges model aliases from the dependency tree. Each resolved dependency's `[models]` config is collected in **declaration order** (the order deps appear in the consumer's `mars.toml`, not alphabetical). `merge_model_config()` applies two layers: dependencies first (declaration-order first-wins on sibling conflicts), consumer config on top (always wins). Within transitive subtrees, each parent's manifest declaration order determines its children's ordering. Diamond deps inherit the position of the earliest direct dep that reaches them. See [configuration.md](../config/mars-toml.md#merge-precedence) for the full precedence rules, conflict warnings, and examples.

### Preparation and the gate

Mars reads every package as [schema v1](../config/schema-v1.md) before it writes any content to the project. The reading is `mars_schema::prepare`, the same code the npm package compiles to WebAssembly; the binary only supplies a lazy, package-confined view of the files (`src/package_prepare/`).

```mermaid
flowchart TD
    R["Resolve: prepare each dependency"] --> L["Prepare .mars-src and the local package"]
    L --> G1{"Prepared<br/>errors?"}
    G1 -- yes --> F["Exit 2<br/>no content written"]
    G1 -- no --> M["Project prepared bytes and overlays<br/>into ephemeral TempDir"]
    M --> B["Build target, plan,<br/>hook and MCP preflight"]
    B --> G2{"Any<br/>errors?"}
    G2 -- yes --> F
    G2 -- no --> A["Apply: config mutation,<br/>canonical store"]
```

What preparation decides for a package root:

| Root | Result |
|---|---|
| `mars.toml` with `[package] schema = 1` | Read strictly |
| `mars.toml` with no `schema` | Refused: `manifest.schema-missing` names the file |
| `mars.toml` with another `schema` | Refused (`field.type`) |
| No `mars.toml` | Translated to schema v1 by the dialect's rules (Claude by default), then read strictly |
| A marketplace | An error that lists its plugins, unless the dependency names one with `plugin` |

The order inside one `mars sync`:

1. **Prepare.** Each dependency is prepared during resolution. The project's own `.mars-src` and `[package]` follow. Preparation reads manifests, definitions and directory listings, never the bytes of payload files.
2. **Gate.** Every error-level diagnostic collected so far (`field.removed`, `field.value`, `field.type`, `field.required`, `tools.list-form`, `yaml.*`, `frontmatter.*`, config errors) fails the sync with exit 2. The only writes before this point are `.mars/sync.lock`, best-effort removal of any legacy `.mars/staging*` directories, and the removal of a skill directory a killed install left staged under `.mars/skills` (a dry run makes none of them). A `mars add` rejected here has not written the dependency, because the config mutation is saved only when the plan applies.
3. **Project.** The prepared bytes, the payload files the crate listed, and the binary-owned hook, MCP, bootstrap and plugin-manifest surfaces are written into an ephemeral temporary directory (`TempDir`) outside the project. `[skills.<name>]` overlays and dependency renames apply here, after preparation. Nothing outside the temporary directory changes.
4. **Binary and compiler checks.** Building the target, planning, and the hook and MCP preflight report their own errors, and the gate runs after the target is built and again after the preflight, so those errors also fail before apply.
5. **Apply.** `compile` saves the config mutation, then `apply_plan` applies the plan to the `.mars/` canonical store. The target, config-entry and native-agent stages read from the ephemeral staging directory, which is removed automatically when `sync::execute` returns.

Warnings never stop a sync: the lossiness a target cannot express, and a `field.retired` key are printed and the run continues. Unknown keys (`field.unknown`) are `Info`: `mars sync --verbose`, `mars validate` and `mars check` print them. `--diff` runs the same steps and writes nothing.

Other commands read the same `Prepared`. `mars check` and `mars validate` report its diagnostics (validate returns schema errors as report data, never mutating), and `mars outdated` reads tags only, so it never classifies a package. An unusable version is refused by sync with its error.

### Recovery halt (reader/compiler boundary)

Upgrade, override, remove, and repair opt into recovery behavior for packages
that still contain unreadable removed-schema hook surfaces. After the reader
resolves, prepares and projects the graph, `sync::execute` checks
`unreadable_hook_surfaces` before calling the compiler.

When blockers exist, Mars persists only the requested `mars.toml` or
`mars.local.toml` mutation (unless `--dry-run`), attaches a `RecoveryHalt` to
the report, and returns. It does not build the target, compile or apply
content, sync targets, or write `mars.lock`. The command exits 2 with the
blocking packages and a suggested next step. Strict `mars sync` does not take
this branch; it enters the compiler and reports the schema error.

### 3. Build Target (`build_target`)

Constructs the desired target state from the resolved graph.

For each source in alphabetical order:

The graph already carries the selection: which Agents, skills, hooks, MCP servers and bootstrap documents the consumer's entries install. Agents and skills come from each package's `Prepared` result, and this step only checks membership in that selection. For project-local (`_self`) items, `staging::materialize_local_prepared` projects the selected definition and its crate-listed payload into the scratch generation before hashing, so the sync diff compares the installed form, not the raw source.
1. **Select** the prepared Agents and skills; the binary discovers only hooks, MCP servers and bootstrap documents itself (`bootstrap/` directories at non-hidden depth up to `MAX_DISCOVERY_WALK_DEPTH = 5`)
2. **Keep the selected items** (the filter ran earlier, inside `select`)
3. **Apply renames**, the consumer's own and then the packages' (`SelectionResult::renames`)
4. **Compute source hash** (SHA-256 of source content)

After building all items:
5. **Pick one source per name** — `TargetState::select` installs the first source in `layer::ClaimOrder` at each destination and leaves the others out, the project's own items, hooks and MCP servers included; explicit `rename` mappings run first, so a renamed item no longer clashes (see [conflicts](conflicts.md#naming-collisions))
6. **Check unmanaged collisions** — prune items that would overwrite a canonical path Mars does not own (`.mars/machine.lock` does not claim it; see [canonical ownership](lock-file.md#canonical-ownership)). MCP server directories take the same check.
7. **Rewrite frontmatter** — build one `RenameIndex` from the explicit renames, then apply one rewrite pass per agent and skill; which references follow a rename is in [conflicts](conflicts.md#keeping-both-explicit-renames) (`frontmatter` is the YAML metadata block at the top of each agent's file and each `SKILL.md`). Then fold what packages add to an agent (`[package.agents.<name>]`) into it: the skills into its frontmatter, the instructions into its lock record. This comes after the rewrite, because each package's names resolve through its own renames
8. **Validate** — validate skill references in agent frontmatter; report the body links of dependency skills that no longer land on anything in the installed tree (`skill.reference-to-skill`, `skill.outside-reference`, judged after filters and renames by `mars_schema::links::check`; the project's own `.mars-src` skills are judged by the same check, against the installed tree); and warn when a config name (`[agents.*]`, `[skills.*]`, `fanout`) no longer means the item it was written for: `config-rename-dangle` for a name a rename replaced, or the name an older Mars gave one side of a clash the packages still have, `config-agent-not-filename` for another agent's frontmatter `name`. Both are judged from the current files, not the lock, so they repeat until fixed

### 4. Create Plan (`create_plan`)

Computes diff and converts to executable actions.

Compares target state against the lock file and disk to produce diff entries.

Uses dual checksums from the lock:
- `source_checksum`: what the source provided (before any rewriting)
- `installed_checksum`: what mars wrote to disk (after frontmatter rewriting)

The diff matrix:

| Source changed? | Local changed? | Result |
|---|---|---|
| No | No | **Unchanged** (skip) |
| Yes | No | **Update** (clean overwrite) |
| No | Yes | **LocalModified** (keep local) |
| Yes | Yes | **Conflict** → source wins overwrite + warning |
| — | — | **Add** (new item) |
| — | — | **Orphan** (in lock but not in target → remove). Records on a target the sync does not manage are not in the lock the diff sees (`LockFile::split_targets`): a retired or locally unmanaged target's stay, and a target no config file names has them removed after the lock is built (`target_sync::removal`) |

With `--force`, the baseline for "local changed" shifts to `source_checksum`, so conflicted files are treated as local modifications and get overwritten.

Also injects project-local items under the `_self` source name (`_self` is the reserved local-project source identifier):
- Items from `.mars-src/` are always prepared like a dependency package, regardless of whether `[package]` is present; with no `mars.toml` there, they are read as schema 1. Nested `.mars-src/**/agents/`, `.mars-src/**/skills/`, and `.mars-src/**/bootstrap/` folders are included when they are in the shallowest discovered package layer.
- Repo-root `agents/`/`skills/` directories are not local discovery roots; published source packages expose `agents/`, `skills/`, and `bootstrap/` convention folders at non-hidden depth up to `MAX_DISCOVERY_WALK_DEPTH = 5` when consumed as dependencies.
- Dot-prefixed directories are skipped during default discovery. Import a foreign hidden layout explicitly with dependency `subpath` (for example `.claude`) and `dialect`.
- If one source exposes duplicate `(kind, name)` items through convention scanning, manifest declarations, or both, discovery fails with `DiscoveryCollision`; sync does not choose a winner inside that source.

### 5. Apply Plan (`apply_plan`)

Executes planned actions against the `.mars/` canonical store:

| Action | Behavior |
|---|---|
| Install | Atomic write (tmp + rename) or atomic directory install |
| Update | Replace with new source content |
| Overwrite | Replace with source content (conflicts: source wins) |
| Remove | Delete file or directory |
| Skip / KeepLocal | No-op, recorded in outcomes |

Project-local (`_self`) items follow the same Install path as dependency items — there is no special handling for them here.

In `--diff` (dry run) mode the same actions run against a temporary directory, and `AppliedStore`
reads the changed items from it.

### 5.1 Config Entry Compilation (`compile_config_entries`)

Runs after target sync, so a server's installed directory exists before the
config entry that points at it is written. Compiles MCP server
registrations and lifecycle hooks from all packages in the resolved graph and
writes them to per-target config files. Target construction picks one server per name and
target and makes a token-using winner's directory a target-scoped item, the same way a hook
directory is installed and pruned; this phase consumes that selection. A hook's or token-using
server's entry is withheld when target sync did not install that directory, and target sync's own
line says why: an unmanaged path (`target-unmanaged-collision`), a user-edited copy
(`target-divergent`) or a failed copy (`target-sync-error`). A server
that never names the token has no directory and needs none.

**Steps:**

1. Discover `mcp/<name>/mcp.toml` items from each package (local first, then
   dependencies in topological order).
2. Discover `hooks/<name>/hook.toml` items from each package.
3. Filter items whose `visibility` is `"local"` (default) when they originate
   from a dependency — only `"exported"` items cross the package boundary.
4. Check env references — warn (or error under `--strict`) for missing env vars.
5. Use the per-target MCP winners from target construction
   ([order](conflicts.md#across-sources-the-first-in-order-wins)).
6. Order hooks deterministically: package depth → declaration order → `order`
   field → hook name.
7. Render `[hooks]` for each target that can take the hook, skipping targets
   in `skip-targets`, and validate native hooks. Validation depends on
   origin: the project's own hooks are strict, a dependency's invalid hook
   keeps its last good install (`hook-invalid-kept`), and a dependency's
   unknown event is skipped with a warning. A target that cannot render an
   event reports `hook-event-skipped`. See
   [Validation by origin](../config/mcp-and-hooks.md#validation-by-origin).
   How an entry names its installed directory is decided in one place, `config_entries/install_dir.rs`:
   the absolute path, or in a project that [commits its tool configs](../README.md#committing-tool-configs)
   a form that is the same on every machine.
8. Lower desired entries and derive native lock keys such as
   `hook:PreToolUse:audit`.
9. Compare desired entries against the previous lock. Remove prior hook groups
   that still match their records for targets without desired merge hooks. MCP
   servers and targets with desired merge hooks reconcile in step 10.
10. Write desired entries to target config files: MCP through each target's
    `McpFile` spec (`.mcp.json`, `.codex/config.toml`, etc.), reconciled in one
    pass per file (`keyed_entries::reconcile`: stale owned entries removed, desired
    ones written, at most one save), hooks through the adapter (`settings.local.json`,
    `hooks.json`: remove obsolete recorded groups, adopt identical desired groups,
    prune surplus copies and append missing groups) and, for OpenCode and Pi, as generated files
    (`.opencode/plugins/mars-<name>.hooks.ts`, `.pi/extensions/mars-<name>.hooks.ts`). A same-named MCP entry the lock does not own is kept.
    A failure is an `Error`, and the other targets still finish.

In `--diff` (dry run) mode the same steps run and only the saves are skipped.

See [mcp-and-hooks.md](../config/mcp-and-hooks.md) for the full reference.

### 6. Sync Targets (`sync_targets`)

Copies content from `.mars/` canonical store to each configured target directory (`.claude/`, `.codex/`, etc.). Implemented in `src/target_sync/mod.rs`.

- Targets are the directories in `settings.targets`, which `mars link` writes. Mars creates none by default: with none set, a sync copies nothing outside `.mars/`
- All targets get file copies
- Uses `platform::fs` for atomic operations (tmp+rename)
- Orphan cleanup: scoped per target via `output_dest_paths_for_target(target_root)` — only removes paths Mars previously managed **in that target** (`target_root` + `dest_path` on lock `OutputRecord`). A `.mars`-only record does not authorize deletes under `.claude` or other targets. Untracked collisions are preserved unless `mars sync --force` adopts them (see `src/target_sync/.context/CONTEXT.md`)
- An error on one target does not stop the others. It is recorded in `TargetSyncOutcome` and reported as an `Error`, so the sync exits 3 after `finalize` has written the lock

### 7. Finalize (`finalize`)

Writes lock and constructs the final `SyncReport`.

- **Lock write**: constructs the new `machine.lock` from the apply outcomes (checksums), and `mars.lock` from the resolved graph: its versions only in version 4, with the project's records in version 3. A version 4 file whose rows did not change is not written. Keys sorted deterministically for clean git diffs. They are written **regardless of target sync outcome** — this ensures the lock always reflects what's in `.mars/`, even if a target sync failed.
- **Model aliases**: persists dependency-only alias winners (`dependency_model_aliases`) to `machine.lock`, or to a version 3 `mars.lock`. Consumer aliases are not baked into lock state, so `mars models aliases` overlays current consumer config at read time.
- **Default agent**: `finalize::default_primary` takes the first package in `layer::ClaimOrder`, among those the project or the user level declares, whose `[package.primary]` agent is installed from it or replaced by the user's own (`.mars-src/`, the user level's included), and records it in `.mars/machine.lock`. It is worked out from scratch on every sync, so an upgrade, a `rename` or a removed package changes it.
- **Validation warnings**: emits diagnostics for missing skill references in agents and skills, the one judgement of a ref in a sync: a `missing-skill` Warning whoever wrote the item (the project, a dependency, the user level), never a failed sync, and a `user-only-skill` Warning for a project's Agent or skill that names a skill only the user level supplies (a project copy that gave way to the user level's counts as the project's). A dependency's is held until a sync installs or updates that source's items, and a ref to a provider's skill (`<skill>__<provider>`) also until a sync changes the host's `_provided-<provider>` row, as one that excludes the skill or takes a host release without it does: `finalize` compares the old lock with the new one (`DiagnosticCollector::settle`). `report_skill_graph` adds `skill-ref.self` and `skill-ref.load-cycle` for the installed skills: a Warning when the user can edit one of them, else Info, because a walk ends at a skill it has seen and nothing is lost.
- **Report**: assembles `SyncReport` with apply outcomes, target sync outcomes, diagnostics, and dry-run flag.

## Project-Local Items (`_self`)

Project-local agents and skills are discovered, hashed, and installed into `.mars/` via the normal sync pipeline — the same install/copy path as dependency items.

**Discovery sources:**

| Source | When included |
|---|---|
| `.mars-src/` | Always; scanned by the same convention walk as dependency packages |

`.mars-src/` is the only project-local source root. Nested `.mars-src/**/agents/`, `.mars-src/**/skills/`, and `.mars-src/**/bootstrap/` convention folders are included when they are in the grounded package layer. Repo-root `agents/` and `skills/` directories remain valid package contents when the project is consumed as a dependency, but `mars sync` no longer scans them as local `_self` items in that same project.

All `_self` items follow the same behavior:
- Shadow external dependency items if names collide (with a warning)
- Cleaned up on the next `mars sync` when removed from source
- Appear in `mars list` output after sync (Mars reads from the lock + `.mars/` cache)
