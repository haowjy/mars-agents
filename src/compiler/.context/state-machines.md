# Compiler state machines

`src/compiler` reads the resolved graph and turns it into files: canonical content in `.mars/`,
target copies, native agent files, and hook and MCP entries in a harness's own config. What is
state here is two filesystem lifecycles (native agent files claimed by the lock, hook entries in
someone else's JSON) and one resolution pass (which model a native agent file gets). The index of
all machines is [state-machines/index.md](../../../.context/state-machines/index.md).

Order of one sync inside `compile` (`mod.rs`):

1. `build_target` writes every normalized package tree into `.mars/.staging.pending`.
2. `create_plan`, the frozen gate and the hook preflight run; nothing is mutated yet.
3. `apply_plan` writes canonical files, then `publish_staging_generation` swaps the generation
   into `.mars/staging` and source roots are rebased onto it (see the
   [staging generation](../../platform/.context/state-machines.md)).
4. `sync_targets` copies into `.claude/`, `.codex/` and the rest.
5. `compile_config_entries` reconciles hook and MCP entries.
6. `run_native_agent_post_sync_lifecycle` reconciles, then compiles, native agent files.
7. `finalize` (`src/sync/finalize.rs`) writes the lock, then the native agent manifest.

Steps 3 to 7 touch the filesystem outside `.mars/.staging.pending`, and each is a machine in this
page or the [sync phases](../../sync/.context/state-machines.md).

## Native agent files

An agent file Mars writes into a harness's own directory (`agents/<name>.md`, or `.toml` for
Codex). It lives outside target sync, so only the lock owns it. Defined in `native_agents.rs`:
`scan_mars_agents` finds the canonical agents and records `failed_canonical_paths` for files it
cannot read; `desired_native_agent_outputs` computes the desired set;
`run_native_agent_post_sync_lifecycle` resolves overlays once, then runs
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
  owned_edited --> kept: the save failed; warn conflict-save-failed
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

Which model string goes into one native agent file for one harness (`Set`), the author's own
token kept as written (`Unchecked`), or no model (`Clear`). `NativeModelDecision` is in
`native_agents.rs`, over `NativeModel` (`agents/lower.rs`). A copy of what `meridian spawn` runs is
the launch's own `build::policy::resolve_policy_in` result (every harness installed and each native one assumed signed in, so the
same ranking as `agents list`, and an alias the catalog resolves to no model is skipped: a copy names a model ID, a launch would run the token; an error of the walk is a `native-route-failed` warning naming the agent): `copy_model` takes `Routing.harness_model` when the launch runs on a delivered harness and `Routing` shows the file can name it, and no file is written otherwise. `emit_all` walks the candidates itself with
`emit_all_decision`; `route_candidate` (memoised per run) calls `accepted_model_id`,
acceptance and `native_model_id` (the model ID the launch passes to that harness: Pi gets `provider/model`, and OpenCode needs it). The routing evaluator is `crate::routing`
(see [harness routing](../../routing/.context/state-machines.md)).

```mermaid
stateDiagram-v2
  [*] --> candidate
  candidate --> constrained_out: policy names another harness
  constrained_out --> candidate: next candidate
  candidate --> routing: profile.model, then each model-policy entry
  routing --> set: route accepted and the model id is usable
  routing --> candidate: harness or acceptance rejected
  candidate --> unchecked: none routes, every candidate named no alias or catalog model, emit_all
  candidate --> clear: the agent has no default (the harness picks), or no candidate left, emit_all
  set --> [*]
  unchecked --> [*]
  clear --> [*]
```

An instance of [an ordered fallback walk](../../../.context/state-machines/fallback-walk.md).

- **One concrete model per file, or none; never a token the harness cannot run.** When routing
  accepts a token but OpenCode has no provider/model slug, `native_model_id` (`emit_all`) returns
  `None` and the next candidate is tried; for a selective copy `copy_model` returns `None` and
  there is no copy. A bare model id is never written for OpenCode.
- **`Route` keeps two rejections apart.** `Unsupported` is a model Mars knows that the harness
  cannot run: nothing is written. `Unknown` names no alias and no model of any catalog provider,
  `catalog_providers` or not (`sonnet` in a project with no such alias, a typo, a model newer than
  the catalog); a model of a provider the list leaves out is known, so it is `Unsupported` where
  the harness can't run it: Mars cannot say it is
  wrong. That needs a loaded catalog: with an empty one (offline first sync, failed refresh, the
  lossiness preview) `names_no_model` is false, the token is `Unsupported`, and nothing is written. It is the walk's deferred candidate: a later candidate that routes outranks it, and a
  known candidate the harness cannot run (`Unsupported`) cancels it, since that shows the
  author meant a model this harness cannot run. When every candidate is unknown, the first
  unknown token is written verbatim (`NativeModel::Unchecked`) to every
  `EmitAll` harness whose file has a model field (not OpenCode when the token is not
  `provider/model`: OpenCode drops the whole agent file for it), with one held `agent.model-unchecked` warning
  per agent naming those files. `EmitSelective` (harnesses whose agents Meridian delivers) never takes it: the launch
  bundle refuses an unroutable model, and must not pass one through.
- **`Clear` writes the agent without a model; no file is a different outcome.** A selective
  copy is written only for the harness the launch runs on, and only when `copy_model` can name
  its model; `EmitAll` with nothing left clears.
- **`EmitSelective` writes only where the harness's own agent tool is a route.** `AgentCopySpec::copies`
  withholds a `mode: primary` agent and one in `[settings.meridian.fanout]` before any model is
  routed; the reconcile pass uses the same function, so the next sync removes copies that stopped
  qualifying.
- Nothing is persisted. The decision is recomputed every run; the memo is keyed on (token,
  harness). Effort resolves per target harness: the same Agent can send `low` to Claude and `minimal` to Codex.
- The plugin build resolves a model separately in `src/build/plugin/model.rs`
  (`NativeModel::Set` or `Clear`, with no routing and no `Skip`). A change to what a model token
  means here has to be made there too.

## Hook and MCP config entries

One harness's shared config file (`hooks.json`, `opencode.json`, `config.toml`) with Mars entries
merged into it, plus the lock's per-entry record. Defined in `config_entries/mod.rs`. Per target
root: desired records are planned in memory (from `lower_merge_outputs` and
`mcp_file::render_all`), `unchanged_records` decides what to leave alone, `RemovalPlan` removes,
and the lock's `config_entries` hold what was recorded. Dry runs stop after planning with
previews. File-placement hooks (OpenCode, Pi) are a second branch: files recorded in the lock and
removed when no longer desired through `remove_recorded`, which keeps a file whose hash is no longer the record's.

```mermaid
stateDiagram-v2
  [*] --> planned: every target lowered, nothing written
  planned --> unchanged: desired records equal lock records and the file holds them in order
  planned --> removing: records differ, or an entry was edited or moved
  unchanged --> [*]: left alone, file not rewritten
  removing --> removal_failed: hook removal errors
  removing --> removed: nothing yet for a target that gets a write; the removal runs inside the write
  removal_failed --> blocked: write permit withheld
  removed --> writing
  blocked --> [*]: info diagnostic, next sync retries
  writing --> recorded: merge file loaded, stripped, appended and saved once, records updated
  recorded --> [*]: lock written in finalize
```

The permit rules are in [hook-entry removal](../../surface_ownership/.context/state-machines.md);
the entries themselves in [MCP server entry and hook entry](../../target/.context/state-machines.md).
An instance of [an ownership record](../../../.context/state-machines/ownership-record.md).

- **Removal must complete before any write for that target.** A partial merge leaves the file
  holding old and new entries, and Codex keys trust on position.
- **A removal that fails keeps the prior record and suppresses the write.** Dropping the permit
  appends new entries beside the ones that could not be removed.
- **Do not rewrite an unchanged merge file.** It moves every entry, and Codex skips hooks it has
  not re-trusted (`hook_file::trust_positions` snapshots positions before and after).
- **Removal is one entry at a time and tolerates a missing entry**, warning `config-divergence`.
  A crash after the file's save and before the lock write looks exactly like a user edit on the
  next sync, and the new entry is appended again: a duplicate, a known gap that the config-entry
  journal closes. Equal content in the file is never taken as Mars's own. Removal and append
  share one load and one save (`hook_file::replace`), so no crash leaves the file between them
  and no other writer of the same physical file, such as an MCP entry through a symlink alias,
  runs between the load and the save. MCP reconcile runs before the hook write for that reason.
- **Every write goes through `atomic_write_preserving_permissions`** (`config_doc::write_through`),
  so a killed process leaves the old file.
- Persisted: `ConfigEntryRecord::emitted_json` per key in the lock, the exact entries, so removal
  finds them by value, not by name. The MCP source of a recorded server is not kept, which is why
  a failed scan keeps every recorded server.
