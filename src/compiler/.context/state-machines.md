# Compiler state machines

`src/compiler` reads the resolved graph and turns it into files: canonical content in `.mars/`,
target copies, native agent files, and hook and MCP entries in a harness's own config. What is
state here is two filesystem lifecycles (native agent files claimed by the lock, hook entries in
someone else's JSON) and one resolution pass (which model a native agent file gets). The index of
all machines is [state-machines/index.md](../../../.context/state-machines/index.md).

Order of one sync inside `compile` (`mod.rs`):

1. `reader::read` projects every normalized package tree into an ephemeral `TempDir`, then
   `build_target` constructs the target state.
2. `create_plan`, the frozen gate and the hook preflight run; nothing is mutated yet.
3. `apply_plan` writes canonical files; `plan_agent_emissions` resolves overlays and routes
   each managed `.mars/agents/` file once, feeding both `KeptLoadable` and step 6.
4. `sync_targets` copies into `.claude/`, `.codex/` and the rest.
5. `compile_config_entries` reconciles hook and MCP entries.
6. `run_native_agent_post_sync_lifecycle` reconciles, then compiles, native agent files from the
   planned emissions.
7. `finalize` (`src/sync/finalize.rs`) writes the lock, then the native agent manifest.

Steps 3 to 7 touch the filesystem outside the ephemeral staging directory, and each is a machine in this
page or the [sync phases](../../sync/.context/state-machines.md).

## Native agent files

An agent file Mars writes into a harness's own directory (`agents/<name>.md`, or `.toml` for
Codex). It lives outside target sync, so only the lock owns it. Defined in `native_agents.rs`:
`scan_mars_agents` reads the canonical agents the lock records (any other file in `.mars/agents/` is the
user's) and records `failed_canonical_paths` for those it cannot read; `plan_agent_emissions` resolves overlays and routes each managed canonical agent
once; `desired_native_agent_outputs` computes the desired set;
`run_native_agent_post_sync_lifecycle` runs
`reconcile_native_agent_surfaces` (removals), then `compile_native_agents` and
`emit_lowered_native_agent` (writes). On disk, `surface_ownership::resolve_copy` gives the pair
(file exists, lock has an installed claim). `recorded` is a `CompiledNativeOutput`.

```mermaid
stateDiagram-v2
  [*] --> canonical: .mars/agents has a parseable agent
  [*] --> unreadable_canonical: it does not parse or read
  canonical --> undesired: not in the lock, or policy suppresses this harness
  undesired --> [*]: nothing written
  canonical --> desired: a qualifying emission for this harness
  desired --> user_file: path exists, lock holds no installed claim
  desired --> owned_same: bytes already equal
  desired --> owned_stale: disk matches the record, rendering differs
  desired --> owned_edited: disk differs from the record
  desired --> owned_written: atomic_write
  owned_same --> recorded
  owned_written --> recorded
  owned_stale --> owned_written: rewritten silently
  owned_edited --> owned_written: canonical changed this sync, or --force; saved, warn conflict-overwrite
  owned_edited --> kept: the save failed; error conflict-save-failed
  owned_edited --> kept: canonical unchanged; warn target-divergent, record keeps its checksum
  user_file --> [*]: skipped, warned, not overwritten
  recorded --> [*]: lock written in finalize
  kept --> [*]: lock keeps the old claim
  recorded --> removed: next run no longer desires it
  removed --> [*]
  desired --> carried: scan failed for this canonical path
  carried --> recorded: previous claim kept
  unreadable_canonical --> [*]: warned, prior claim kept only if still owned
```

An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- **An edit lasts until the package changes the agent.** "Changed" is the canonical outcome
  (`NativeAgentCompileCtx::changed_canonical`, `target_sync::classify::package_changed`:
  `Installed` or `Updated`; a kept `.mars` edit is not one), not the rendering: an overlay or model
  change in `mars.toml` does not replace an edit. The states and the rule are the shared
  `TargetDest` / `TargetAction` ([target sync](../../target_sync/.context/state-machines.md)).
- **Native files are written before the lock.** A kill in between leaves files with no installed
  claim. The next sync treats them as someone else's and warns instead of overwriting. That is
  deliberate, but `user_file` is a dead end that only a human or `--force` clears.
- **Removal happens before compile inside one pass.** A kill after removal and before the lock
  write leaves the lock claiming files that are gone; reconcile treats that as `absent` and drops
  the claim without error.
- **A failed scan does not prove removal.** Prior claims for those canonical paths are carried
  forward, but only while the post-apply ownership view still owns the same canonical path, so a
  rename or delete still prunes.
- **Wrong edits**: recording a native output the file does not exist for (the next run removes it
  and reports a removal that never happened); compiling before reconciling (removals delete a
  file that was just rewritten); skipping the `contains_output` gate so a canonical agent Mars did
  not install gets a native file.
- Persisted: only the lock's per-output installed checksum and the derived
  `.mars/native-agents.json`. Dry runs write and record nothing.

## Native model decision

Which model string goes into one native agent file for one harness (`NativeModel::Set`), the
author's own token kept as written (`Unchecked`), or no model (`Clear`). Both unfiltered
(`every_agent = true` or a required plugin-hosted harness) and routing-filtered (`every_agent =
false`) paths delegate to `build::policy::resolve_policy_in` (every harness installed and each
native one assumed signed in, so the same ranking as `agents list`) and share one tail,
`emission_from_launch` -> `copy_model` (`native_agents.rs`).

```mermaid
stateDiagram-v2
  [*] --> policy: resolve_policy_in (pinned to H if unfiltered, else project targets)
  policy --> copy_check: Ok(launch)
  copy_check --> set: copy_model names a concrete model
  copy_check --> clear: copy_model returns Clear, or None on unfiltered path
  copy_check --> skipped: copy_model returns None on selective path, or H not selected
  policy --> unchecked: model_candidates_exhausted, every entry unknown, unfiltered path
  policy --> clear: model_candidates_exhausted (known candidate), or router error on unfiltered path
  policy --> skipped: model_candidates_exhausted or router error on selective path
  set --> [*]
  unchecked --> [*]
  clear --> [*]
  skipped --> [*]
```

An instance of [an ordered fallback walk](../../../.context/state-machines/fallback-walk.md).

- **One concrete model per file, or none; never a token the harness cannot run.** `copy_model`
  takes `Routing.harness_model` when `Routing` shows the file can name it (native passthrough or
  proven probe slug, and `provider/model` for OpenCode). When `copy_model` returns `None`, the
  unfiltered path writes the file without a model (`Clear`) and the selective path writes no file
  so a selective copy never runs a different model than `meridian spawn`.
- **Unchecked fallback applies only on the unfiltered path.** When `resolve_policy_in` returns
  `model_candidates_exhausted` and every entry in the agent's list satisfies `names_no_model`
  (requiring a loaded catalog), the first token is written verbatim (`NativeModel::Unchecked`) to
  every unfiltered harness whose file has a model field (not OpenCode unless `provider/model`),
  with one held `agent.model-unchecked` warning per agent. Any other router error on the
  unfiltered path still writes the file with `Clear` plus a `native-route-failed` warning.
- **Selective copies write only where the harness's own agent tool is a route.**
  `is_native_route` withholds `mode: primary` agents and `[settings.meridian.fanout]` agents when
  `every_agent = false`; the reconcile pass uses the same function, so the next sync removes
  copies that stopped qualifying.
- Nothing is persisted. The decision is recomputed every run. Effort resolves per target harness:
  the same Agent can send `low` to Claude and `minimal` to Codex.
- The plugin build resolves a model separately in `src/build/plugin/model.rs`
  (`NativeModel::Set` or `Clear`, with no routing and no `Skip`). A change to what a model token
  means here has to be made there too.

## Hook and MCP config entries

One harness's shared config file (`hooks.json`, `opencode.json`, `config.toml`) with Mars entries
merged into it, plus the lock's per-entry record. Defined in `config_entries/mod.rs`. Per target
root: desired records are planned in memory (from `lower_merge_outputs` and
`mcp_file::render_all`), `RemovalPlan` gates writes, and the lock's `config_entries` hold what
was recorded. A dry run takes the same path and
skips the saves. File-placement hooks (OpenCode, Pi) are a second branch: files recorded in the lock and
removed when no longer desired through `remove_recorded`, which keeps a file whose hash is no longer the record's.

```mermaid
stateDiagram-v2
  [*] --> planned: every target lowered, nothing written
  planned --> removing: plan for prior hook records
  removing --> removal_failed: hook removal errors
  removing --> removed: nothing yet for a target that gets a write; the removal runs inside the write
  removal_failed --> blocked: write permit withheld
  removed --> writing
  blocked --> [*]: info diagnostic, next sync retries
  writing --> adopted: desired entries already present, file unchanged
  writing --> recorded: merge file changed and saved once
  adopted --> [*]: lock written in finalize
  recorded --> [*]: lock written in finalize
```

The permit rules are in [hook-entry removal](../../surface_ownership/.context/state-machines.md);
the entries themselves in [MCP server entry and hook entry](../../target/.context/state-machines.md).
An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- **Removal must complete before any write for that target.** A partial merge leaves the file
  holding old and new entries, and Codex keys trust on position.
- **A removal that fails keeps the prior record and suppresses the write.** Dropping the permit
  appends new entries beside the ones that could not be removed.
- **Do not rewrite an unchanged merge file.** Codex skips moved handlers that have not been
  re-trusted (`hook_file::trust_positions` snapshots positions before and after).
- **Reconcile matched groups, not handler fragments.** A prior group that no longer matches
  warns `config-divergence`. An existing group equal to the desired one can be adopted even
  when the old record is stale or missing. Reconciliation shares one load and at most one save
  (`hook_file::replace`), so no crash leaves the file between removal and installation
  and no other writer of the same physical file, such as an MCP entry through a symlink alias,
  runs between the load and the save. MCP reconcile runs before the hook write for that reason.
- **In a portable project, `leftover::settle` runs between planning and removing.** A pull can bring
  the file into the portable form while this machine's records still hold the absolute one. It drops
  such a record when the file already holds the desired entry, so the writers adopt it and report no
  divergence. On Windows, a group that matches the portable rendering replaces the prior claim
  even when the number of groups did not change, so the writer removes it before appending the
  absolute form. An unrecorded entry that runs a target folder by absolute path is a leftover: the
  desired hook or server of that name is taken out of the plan, so it is never there twice, unless
  `--force` saves the file and hands the leftover to the writer as recorded. An unrecorded entry in
  the portable form whose folder is not in the project (a teammate's user-level or host hook) is
  only reported.
- **What a sync says once about a shared file is a record too:** `note:<about>` among the target's
  config entries (`leftover::Notes`), so the warning is news only when it changes. No writer reads
  these keys.
- **Every write goes through `atomic_write_preserving_permissions`** (`config_doc::write_through`),
  so a killed process leaves the old file.
- Persisted: `ConfigEntryRecord::emitted_json` per key in the lock, the exact entries, so removal
  finds them by value, not by name. The MCP source of a recorded server is not kept, which is why
  a failed scan keeps every recorded server.
