# JSON output for launchers and scripts

Meridian and scripts read `--json` output instead of the text. This page describes the shapes that
are more than a list of counts: how a sync reports failure, which directories a link linked, the routes `mars agents` reports, the launch bundle
`mars build launch-bundle` builds, and how lookups find a host's agents and skills. Flags and exit
codes are in the [CLI reference](commands.md).

## Whether a sync worked

Check the exit code first, then read the JSON. `mars sync --json`, and the other commands that sync, print one of two shapes:

- A sync that ran to its end prints its report, with `"ok": true` (exit 0) or `"ok": false`. `ok` is false with exit 3 when a file in a target could not be written or removed: `diagnostics[]` has an entry with `"level": "error"` for each problem, and any change the command made to `mars.toml` or `mars.local.toml` stays. It is false with exit 2 when the report has a `recovery_halt`.
- A failure that stops the sync (a bad config, a source that can't be fetched, an unwritable `.mars/`) prints `{"error": {"code": "...", "message": "..."}}` and no `ok`, with exit 2 or 3. A script that reads only `ok` finds nothing there.

```bash
if out=$(mars sync --json); then
  echo "synced"
else
  echo "$out" | jq -r '.error.message // (.diagnostics[] | select(.level == "error") | .message)'
fi
```

## The agent a project starts with

A package can say which of its agents people should start in
([`[package.primary]`](../publishing.md#name-the-agent-people-start-with)). `mars list --json`
reports the one this project gets, so a launcher can start it when the user's own settings name none:

```bash
mars list --json | jq -r '.primary.agent // empty'
# lead
```

| Field | Meaning |
|---|---|
| `primary` | `null` when no package supplies a default. Absent from Mars before 0.56.2 |
| `primary.agent` | The name the agent is installed under, after any `rename`, so it can be passed to a launch as it is |
| `primary.source` | The package that names it, even when the agent installed under that name is the user's own copy: its name in `mars.toml`, `_self` for the project's own, `team-agents (user level)` for the user level's |

- It is what the last sync worked out, read from `.mars/` with no network, so a fresh clone needs a
  `mars sync` first. After an upgrade from Mars before 0.56.2 it is `null` until the next sync.
- Ask at each launch instead of saving the answer: an upgrade, a `rename` or a removed package
  changes it.
- `--source` and `--kind` don't change it.
- [Name the agent people start with](../publishing.md#name-the-agent-people-start-with) says which
  package comes first, and when one is skipped.

`mars add --json` still reports `declared_primary_agent`, the agent the first package named in the
command declares. It is deprecated: it doesn't say what the project starts in when another package
comes first, and a copy of it goes stale. Read `primary` instead.

## Which directories were linked

`mars link --json` prints a sync's report and adds what it linked. A launcher that sets up a project
passes its whole list in one call, then reads `links`, because a name can be written in more than one
way (`claude`, `.claude`, `Claude`):

```bash
mars link claude,codex,claude --json | jq -c '.links'
# [".claude",".codex"]
```

| Field | Meaning |
|---|---|
| `links` | Each directory the command named, in the order named, once. It includes one that was linked already, and is there for a single name too |
| `target` | The directory, when the command named one. Absent when it named several, so a script that may pass several reads `links` |
| `settings_updated` | The command changed `mars.toml` or `mars.local.toml` |
| `local` | `--local` was given. A directory `mars.toml` already links stays there |
| `synced`, `removed` | Files copied into and removed from the directories in `links`, added up. In other syncs' reports `removed` counts items |
| `targets[]` | Each target the sync managed, with its own `synced`, `removed` and `errors`. It includes targets linked before, so use `links` to tell which this command named |

`links` says what the project now links, not that every file was written: check `ok` for that. When a
name is refused, nothing is linked and the output is the `error` object.

`mars init --json` prints `project_root`, `already_initialized` and `links` (`[]` with no `--link`).
With `--link` it is one document that also has every field above, and `ok` and the exit code are the
link's.

## `mars add`

`mars add --json` prints the sync's report and adds which apps it linked:

```bash
mars add ../team-agents --json | jq -c '{links, links_found}'
# {"links":[".claude"],"links_found":true}
```

| Field | Meaning |
|---|---|
| `links` | The targets this add put in `mars.toml`, in order. A target the project already linked is not listed; `[]` when it linked nothing |
| `links_found` | True when `--link` was not given and `links` came from app folders found when adding a project's first package. False with `--link`, when nothing was linked, and at the user level |

When no app is linked afterwards, `diagnostics` has a `no-app-linked` warning whose message holds
the `mars link` command to run. It comes with the sync that adds or moves the package, so a re-add
that changes nothing has none. A refused `--link` name prints the `error` object and writes nothing.

## What an agent runs on

Both agent views run the launch's own evaluation (`build launch-bundle`'s route, with the same `--exclude-harness` and `--spawner-model`), so what they say is what a launch would do. They differ in what they may read:

- `list --json` reads cached data only: no harness probe (an installed native harness counts as logged in, so the default is the one a launch picks when it is; nothing is checked), no network, so it stays fast for a project with dozens of agents. Each entry gains `default` and `models`, the agent's whole list in `show`'s row shape. Its rows are assessed from the same cached data, so where `show` blocks a row because its harness is not signed in, or marks it `unverified` because sign-in could not be confirmed, `list` shows it as running, verified. A cold catalog cache leaves an alias with `model_id: null` and routes without fetching.
- `show` runs what a launch runs, probes included: `selected` is what a spawn started now would get, and `models` is the agent's whole list, each entry evaluated as `-m <entry>` would launch it.

```json
{
  "name": "reviewer",
  "default": {
    "model": "opus",
    "model_id": "claude-opus-5-5",
    "harness": "claude",
    "effort": "medium",
    "decided_by": {"layer": "overlay", "path": "/home/me/.mars/config.toml"}
  }
}
```

`default` (in `list`) and `selected` (in `show`) share one shape:

- `model`: the alias or model ID as written in the list; `null` when the agent has no default. `harness` is still the one a launch runs the harness's own default model on, or the backup it falls back to.
- `model_id`: the model it names; `null` for an alias the cached catalog cannot resolve.
- `harness`, `effort`: where and how hard it runs; `harness` is `null` when no harness can run it.
- `note`, `prompting`: the alias's, for a briefing on the model; `null` when it has none.
- `decided_by`: the file that wrote the entry `model` names, so a backup the route fell back to names its own. `layer` is `overlay` (an `[agents.NAME]` table; `path` is the highest config file that names the model in `model` or `models`: `mars.local.toml`, `mars.toml`, then the user's `config.toml`), `profile` (the agent's own file) or `settings` (the project's `default_model`; `path` is the highest file that sets it).
- `fell_back_from`: set when `model` is a backup replacing the list's default, because the default had no eligible route, because `disabled-models` covers it, or because `cross-family: lab` moved off the spawner's lab.
- `fell_back_reason`: present alongside `fell_back_from`; `no_route` (the default had no eligible route), `model_disabled` ([`disabled-models`](../config/choosing-models.md#disable-models-labs-or-providers) covers it) or `cross_family_lab` (`cross-family: lab` picked a backup from a different lab than `--spawner-model`).
- `fell_back_message`: only with `model_disabled`; names the entry and the file that disabled the default.
- `error`: only when no route exists; `harness` is then `null`.
- `route_trace`: `show` only; the launch bundle's `routing.route_trace`, every harness tried and why each lost.

`show --json` also carries top-level `cross-family`, an array of the agent's effective cross-family categories (for example `["lab"]`, or `[]` when off; a category this Mars doesn't know is ignored and left out): an `[agents.NAME]` overlay's, else `[settings] cross-family`, else the profile's. `cross-family-decided-by` says which, in `decided_by`'s shape: `layer` is `overlay`, `settings` or `profile`, and `path` the highest config file that set it (the agent's file for `profile`). It is `null` when nothing sets `cross-family`.

Each entry of `models` (in `list` and `show`) carries the existing `model`, `role` (`default`, `backup` or `on-request`) and `when`, plus:

- `model_id`, `harness`, `effort`: as above, for that entry alone.
- `description`, `note` and `prompting`: the alias's; each is `null` when the alias has none.
- `runs`: `false` when no route exists for the entry.
- `reason`: `null`, or `{code, message}` saying why the entry is not what it looks like. `code` is `excluded_by_caller` (`--exclude-harness`), `disabled_target` (the project's targets leave the harness out), `other_harness` (the agent's `harness:` can't run it, so it runs on `harness` instead: `runs` is `true`), `unverified` (a route exists but authentication or the harness's cached model listing is unconfirmed, such as a failed OpenCode listing refresh; the model still runs with this note rather than swapping to a backup model), `no_model` (the alias names no model), or `no_route` (no installed, permitted harness offers the model). A harness the agent or alias prefers gives the reason; so does the harness the model's provider is made for (`claude` for an Anthropic model, `codex` for an OpenAI one) when the targets or `--exclude-harness` leave it out. Otherwise an entry with no route is `no_route`, and says "no alias or model named" only when no provider of the catalog lists the model, whatever `catalog_providers` leaves in. A launch that finds no route prints the same reason for each entry. `other_harness` and `unverified` are notes on an entry that runs; the rest say it can't.

A model that `disabled-models` keeps from running is not in `models`. It is in `disabled_models` beside it, in the same shape, with `runs: false` and a `reason` whose `code` is `model_disabled` and whose `message` names the entry and file. The field is present only when the agent lists a disabled model.

Each entry is assessed by the same walk a launch makes, so a row's harness and effort are what the launch would use if the walk reached that entry.

## Provided content

`--provided-root DIR` names a host's bundle directory (the same directory passed to `mars sync --provided-root`) and reads it in place: nothing is installed or recorded. The layout is `agents/<name>.md` and `skills/<name>/SKILL.md`; a name starting with `_` or `.` is not an entry, and neither is an agent file that is a symlink or a skill directory with a symlink anywhere in it. By-name lookups read the winner `mars sync` recorded in the store and lock (layer ranking lives in sync; see [`mars sync`](commands.md#mars-sync)). When the winner's lock record is a host's (`_provided-*`), lookup reads that file from `--provided-root` in place so a host upgrade takes effect without a sync. Lookup falls back to `--provided-root` only for a name no sync recorded (including host skills when no managed target takes provided content, and projects not yet synced with the host). If the bundle excludes or no longer has a name the host won, the store's copy is not served: the lookup fails. Outside a project the user level's sync never includes the host, so there the bundle beats the user level's packages and loses to its own items (`~/.mars/.mars-src`), as `mars sync` ranks them. An installed layer whose `mars.lock` cannot be read is skipped whole, with a warning (in a launch bundle, in its `warnings`). A `DIR` that is not a directory fails with exit 2.

A host that left items of its bundle out of the sync (`mars sync --exclude-provided`, see [`mars sync`](commands.md#mars-sync)) passes the same `--exclude-provided NAME` flags to lookups, one per item, by name (`explorer`) or by path in the bundle (`agents/explorer.md`, `skills/<name>`). The bundle then answers no lookup of those items: `mars agents list` and `mars skills list` leave them out, and `show` or `build launch-bundle --agent` fails with `agent_not_found` (a `--skill` comes back in `skills.missing`). When the last sync installed the host's copy, because it did not exclude the item, nothing installed answers for it until the next sync: the error says to run `mars sync`, and a `--skill` also warns `skill.stale_host`. An installed layer's item of the same name is unaffected and answers as before. Lookups record nothing, so the flags are needed on every call.

**Supplying the agent's tool rules (`--agent-tool-rules`):** a caller that stored an agent's rules (a session that continues) passes them back instead of combining them with `[settings.tools]` itself. The file is a JSON array; each entry has `capability`, `pattern` (string or `null`) and `action` (`allow`, `deny`, `ask`), and `origin` (`profile`, `overlay` or `package`), the fields of a bundle's `tools.rules` entry, so rules a bundle emitted can be passed back. Other fields are ignored; an entry of origin `project` is skipped, and any other `origin` fails the command like any bad entry. A `*` rule is `capability: "*"`; an MCP rule is `capability: "mcp"` with `pattern: "server/tool"`. The rules replace the agent's profile and overlay tool rules, order and origin kept, with or without `--agent`; the current `[settings.tools]` is then applied and projected as usual, so `rules`, `covered_by`, `native`, `allowed` and `disallowed` come out as for a profile that had written those rules. The supplied rules also stand in for the `[agents.<name>.tools]` overlay's rules, but with `--agent` an overlay rule entry replaces the same key in `[settings.tools]` only when the supplied rules also hold an `overlay` rule with that key and action (`allowed` and `disallowed` never did). An exemption added or changed after the rules were stored therefore applies from the next new session; until then the project rule joins and the strictest decides. Without `--agent` no exemption applies. An entry that does not parse fails the command with its index and the reason, exit 2, and prints nothing.

## The launch bundle

A launcher written in Rust reads the bundle with the `mars-schema` crate, whose types (`mars_schema::launch_bundle`) are the ones Mars prints, so a field it does not handle is visible in the type instead of missing in silence:

```rust
// Check the exit status first: a launch that fails prints an error, not a bundle.
let bundle = mars_schema::launch_bundle::read(&stdout)?;
let model = &bundle.routing.harness_model;
for rule in &bundle.tools.rules {
    println!("{} {}: {:?}", rule.rule.action.as_str(), rule.rule.render(), rule.native);
}
```

`read` checks `version` before it reads the rest and refuses any version but `LAUNCH_BUNDLE_VERSION` (5), naming the version found and the one supported. A reader in any language should do the same. At a version it supports, it can ignore a field it does not know, but not a value it does not know in a field it acts on.

The version goes up when an older reader would get the launch wrong or could not read the bundle: a field a launcher must act on (a restriction, instructions, a setting) is added; any field is removed, renamed or changes type or meaning, `route_trace` included; or a field `mars_schema` types as an enum (`native_status`, `outcome`, `origin` and so on) gains a value, even an informative one. A new field that is only informative does not raise it.

**Output JSON structure:**

```jsonc
{
  "version": 5,
  "root": { "kind": "project|user", "path": "/abs/path" },
  "agent": "agent-name-or-null",
  "agent_source_path": "...",
  "agent_body": "raw-agent-markdown-body",
  "append_instructions": [
    { "source": "alias", "name": "terra", "file": "mars.toml", "text": "..." }
  ],
  "routing": {
    "model": "...",
    "model_token": "...",
    "provider_constraint": "anthropic-or-null",
    "harness": "...",
    "selection_kind": "auto|fixed",
    "match_evidence": "confirmed|constrained|passthrough|none",
    "harness_model": "...",
    "harness_model_source": "provider-match|cached-probe|passthrough|synthesized",
    "harness_model_confidence": "confirmed|likely|unknown",
    "candidate_slugs": ["..."],
    "catalog_row": { "provider_key": "anthropic", "id": "claude-opus-4-8", "cost_input": 5.0, "cost_output": 25.0, "cost_cache_read": 0.5, "cost_cache_write": 6.25 },
    "route_trace": { "version": 3, "model_attempts": [{ "selected_by_preference": false }], "..." }
  },
  // `selected_by_preference` is kept for wire compatibility and is always `false`.
  "execution_policy": {
    "effort": "high",
    "approval": "auto",
    "sandbox": "workspace-write",
    "network": { "mode": "allow", "allow": [], "deny": ["blocked.example"] },
    "autocompact": null,
    "autocompact_pct": null,
    "timeout": null,
    "native_config": { "...": "..." }
  },
  "prompt_surface": { "..." },
  "scaffold_slots": { "..." },
  "tools": {
    "capability_natives": {
      "agent": { "native": ["Agent", "SendMessage", "ListAgents"], "native_status": "known" },
      "task": { "native": ["TaskCreate", "TaskGet", "TaskList", "TaskOutput", "TaskUpdate", "TaskStop", "TodoWrite"], "native_status": "known" }
    },
    "rules": [
      { "capability": "edit", "pattern": null, "action": "deny", "origin": "profile",
        "native": ["Edit", "Write", "NotebookEdit"],
        "native_tools": ["Edit", "Write", "NotebookEdit"], "native_status": "known" },
      { "capability": "bash", "pattern": "rg *", "action": "allow", "origin": "profile",
        "native": ["Bash(rg *)"], "native_tools": ["Bash"], "native_status": "known" }
    ],
    "allowed": ["Bash(rg *)"],
    "disallowed": ["Edit", "Write", "NotebookEdit"],
    "mcp": [],
    "opencode_permission": [
      { "permission": "bash", "pattern": "rg *", "action": "allow" }
    ]
  },
  "skills": {
    "loaded": [{ "name": "...", "skill_type": "...", "source_path": "...", "body": "..." }],
    "available": [{ "name": "...", "skill_type": "...", "description": "...", "source_path": "..." }],
    "missing": ["..."]
  },
  "subagents": ["..."],
  "provenance": {
    "model_source": "cli|overlay|overlay-model-policy|profile|profile-model-policy|inherited|project|unset",
    "harness_source": "...",
    "effort_source": "cli|overlay|overlay-model-policy|profile-model-policy|profile|inherited|settings-model-policy|config|alias|unset",
    "approval_source": "...",
    "sandbox_source": "...",
    "network_source": "cli|overlay|overlay-model-policy|profile|profile-model-policy|settings-model-policy|config|unset",
    "autocompact_source": "...",
    "autocompact_pct_source": "...",
    "native_config_source": "profile",
    "model_fallback_applied": "true|false",
    "append_instructions_sources": "alias:terra,overlay,overlay-model-policy",
    "matched_policy_rule": "profile:0",
    "selection_kind": "...",
    "match_evidence": "...",
    "candidates_tried": "..."
  },
  "warnings": ["..."],
  "diagnostics": [{ "level": "warning", "code": "home-project", "message": "..." }]
}
```

- `root` is the project or [user level](user-level.md) the bundle was built from, as every object `--json` prints does.
- `routing.model_token` is the model as it was asked for (an alias such as `opus`, or `openai/gpt-5.4-mini`), and `routing.model` the model it names. `routing.provider_constraint` is the provider that the token or its alias limits the route to, or `null`. `routing.candidate_slugs` lists the selected harness's matching model slugs, for debugging only: run `routing.harness_model`.
- `execution_policy.native_config` is the agent's [`harness-overrides`](../config/schema-v1.md#harness-overrides-and-the-consumer-namespaces) block for the selected harness, keys as written, for the launcher to apply. It and `provenance.native_config_source` (`profile`) are omitted when the agent has no block for that harness.
- `prompt_surface.system_instruction` is the composed system prompt, and `prompt_surface.supplemental_documents` lists the loaded skills as `{kind, name, content, skill_type}`. Each `scaffold_slots` value is the placeholder `###SLOT###`, for the launcher to fill.
- `agent_body` is the raw post-frontmatter markdown body of the agent's file in agent/profile mode, and `agent_source_path` is that file, wherever the lookup found it.
- `diagnostics` is a list of `{level, code, message}` about the user's setup rather than this launch, such as an environment variable Mars has renamed. It is omitted when empty. `warnings` holds what concerns the launch. Show both to the person launching.
- `agent_body` is omitted in ad-hoc mode (no `--agent`).
- `append_instructions` (top-level array of `{source, name, file, text}`, omitted when empty) holds the ordered pieces from `[settings] append_instructions` (`source: "settings"`, no `name`), every resolving model alias (`source: "alias"`, `name: "<alias>"`), the agent overlay (`source: "overlay"`, `name: "<agent>"`), and the matching `models` entry or `model-policies` rule (`source: "overlay-model-policy" | "profile-model-policy" | "settings-model-policy"`, `name: "<model-or-pattern>"`). `file` names the config file, `mars.lock` (`.mars/machine.lock` where `mars.lock` [holds only versions](../config/mars-toml.md#share-marslock-between-machines)), or agent profile path that contributed the piece (omitted when unavailable). `prompt_surface.system_instruction` also includes the pieces joined by `\n\n`. `settings-model-policy` is a `[[settings.model-policies]]` rule, not `[settings] append_instructions`. `provenance.append_instructions_sources` lists each contributing piece's `source:name` (`settings` alone for `[settings]`) in order, comma-separated, and is omitted when empty. `mars agents show --json` exposes the same array on `selected.append_instructions` along with `selected.replaced_append_instructions` (`{source, name, file, replaced_by, text}`) for pieces replaced by a higher layer; `mars models resolve --json` exposes both for a launch on the model with no agent, and `mars models aliases --json` for each alias's own text, omitted for an alias of a disabled model.
- `subagents` is the agents this one is offered, and a non-empty list lets it start agents (any installed one, not only these): its profile's list and those of the loaded skills, with the config's [`[agents.<name>] subagents`](../config/mars-toml.md#subagents-in-an-overlay) applied, `[]` when there are none. Decide from it, not from the profile file. A name in it need not be installed. Version 5 added it.
- `skills.loaded` holds the agent's and `--skill`'s skills, and every skill those load through their own [`skills`](../config/skill-compilation.md#skills-and-subagents); `skills.available` also has what the loaded ones offer. A named skill that isn't installed is in `skills.missing`.
- `skills.*.skill_type` is the skill's `metadata.type`, or `reference` when it sets none.
- `execution_policy` holds `effort`, `approval`, `sandbox`, `network`, `autocompact`, `autocompact_pct` and `timeout`. Compaction comes only from the model's alias, also when the launch names the model by its ID (`model_token` is then the ID, and the source is still `alias`); an Agent has no compaction setting. `effort` is the resolved level, or `null` when none is sent (`auto`, a model that does not reason, or Antigravity, which folds the level into `harness_model`); a request the model or harness does not take moves to the nearest level they share, with a `launch.warning`. `routing.catalog_row` is the models.dev row of the model the harness runs, `{provider_key, id, cost_input, cost_output, cost_cache_read, cost_cache_write}`, or `null` when there is none; read prices from it instead of joining the catalog yourself.
- `execution_policy.network` is one resolved `{mode, allow, deny}` object. `mode` is
  `"allow"`, `"deny"`, `"allowlist"`, or `null`; Meridian resolves a remaining unset mode
  from the sandbox. Mars removes inert sets (`deny` removes both; `allow` removes `allow`) and
  turns an empty allowlist into `deny` with a warning. The field governs shell connections
  only; `tools: web` separately governs built-in web tools. See [Network](../config/schema-v1.md#network).
- Each `provenance.*_source` names the step of the precedence chain that supplied the value (`"inherited"` sits below the profile and overlay by default, or immediately below `"cli"` when `--inherited-rank above-profile` is passed), and `matched_policy_rule` names the one `model-policies` rule that matched the chosen model (`profile:<index>`, `overlay:<index>` or `settings:<index>`), even when a higher step then set the field; it is absent when no rule matched. `provenance.model_fallback_applied` is the string `"true"` when fallback picks a backup, or anything after a skipped `--inherited-model` (at either rank), and `"false"` otherwise. When it is `"true"`, `provenance.model_fallback_from`, `provenance.model_fallback_to`, and `provenance.model_fallback_reason` (`"no_route"`, `"model_disabled"` or `"cross_family_lab"`) record the switch. `provenance.cross_family_source` (`overlay`, `settings` or `profile`) names the layer that set the agent's `cross-family`, and `provenance.cross_family_file` the config file for `overlay` and `settings`; both are absent when nothing sets it.

**`tools.capability_natives`** is always present, independent of the profile's tool policy. It
maps the `agent` (sub-agent) and `task` (task-list) capabilities to the resolved harness's
native tools so a launcher can enforce platform rules without maintaining its own name table.
Each entry has `native` and `native_status` with the same meaning and projection source as a
`tools.rules[]` entry, plus `note` when the status is `unknown`. `absent` means the harness has
no such tool. The native list deliberately includes names retained for supported older harness
builds, such as Claude's `TaskOutput`.

**`tools.rules`** is the tool-policy contract: one entry per statement in the profile, in
profile order, for the resolved harness. Read meaning from `capability` and emission from
`native`, and tool availability from `native_tools`; do not derive any one from another.

| Field | Meaning |
|---|---|
| `capability` | Canonical capability (`bash`, `edit`, `web`, …), `*` for "every other tool" (an allowlist; it names no tool, so `native` and `native_tools` are empty and `native_status` is omitted), `mcp` for MCP refs, or the author's spelling when Mars does not recognize the name |
| `pattern` | Scope inside `capability(...)`, or `null`. A `bash` prefix `X:*` is normalized to `X *`. For `mcp`, the `server/tool` reference |
| `action` | `allow`, `deny` or `ask`. A `load` or `defer` rule is `allow` here, with a `note`: Mars tells no harness it launches when a tool's definition loads |
| `origin` | Where the rule came from: `profile` (the agent's own), `overlay` (a rule entry in `[agents.<name>.tools]`), `package` (the package's `[package.tools]`, added to an Agent that does not name the key) or `project` (`[settings.tools]`; also an `ask`, `load` or `defer` cut down to an agent's own allow, when the agent closes `*`). Not part of a rule's identity: a profile rule and a project rule with the same key and action are one rule, and it keeps the profile's origin |
| `native` | The harness's permission names for the rule, after scoped-name and conflict resolution. Empty unless `native_status` is `known`; a known rule is also empty when a stricter rule covers it or owns the shared permission. Already resolved: `edit: deny` + `write: allow` on Claude gives the `edit` deny `Edit`, `Write`, `NotebookEdit` and the `write` allow none, so emit `native` as given |
| `native_tools` | The unscoped harness tool names concerned by the surviving `native` permissions. Never strip patterns or otherwise derive this field from `native`. For a `*: deny` allowlist, the availability set (such as Claude `--tools`) is the union from known `allow` and `ask` rules; a `deny` rule never grants availability. Empty whenever `native` is empty |
| `native_permission` | `agy` only: the permission strings (`command(git reset --hard)`) Mars carries for this rule's action, for a launcher to pass in `--settings` `permissions.deny` or `permissions.ask`. Omitted on every other entry and harness. Read it only from entries with no `covered_by`; it does not change `native`, `native_tools` or `native_status` |
| `native_status` | `known`: Mars knows the harness permission, whether it survives conflict resolution or is shadowed. `absent`: the harness has no such tool, nothing to enforce. `unknown`: Mars cannot name it for this harness, a gap to report. Omitted for `*` |
| `covered_by` | Present only when a stricter rule wins every call this rule would match, or every name it has on this harness: `{"action": "deny", "key": "bash(uname *)"}`, the covering rule as its author wrote it. The rule never applies, and `native` and `native_tools` are empty. Test for it with this field, not with an empty `native`. A reader that ignores it stays safe: a covered rule carries no native name to emit. Omitted when the rule is not covered |
| `note` | A harness-specific consequence the consumer must surface. On an `unknown` rule, why Mars could not name it (`"codex loads skills by reading files; no switch"`); on a `known` rule, why the valid native permission is broader, or why a stricter rule left it no native name. Permission gaps never add an entry to `warnings[]`: `note` is the only channel |

**`tools.opencode_permission`** is present only when the resolved harness is OpenCode: the
`permission` map Mars writes to the agent's native file, as a list in the order OpenCode's
last-match rule reads it. Each entry is `{permission, pattern, action}`; a map key with a plain
value has pattern `*`, and a `*` entry comes first. It comes from the same function as the
file, over the same effective `rules` (the profile, the overlay, `[settings.tools]`, or
`--agent-tool-rules`) and the author's `harness-overrides.opencode.permission` in written
order, and it is never looser than either. An agent with neither gets `[]`. A launcher appends
what only it knows after these entries (a refusal in place of `ask` when headless, its own
grants and denies). `execution_policy.native_config.permission` still carries the author's
override with its keys sorted, as before; read the list, not that.

**`tools.set_aside`** is always `[]`. It listed the rules a project-wide deny covers; those now
stay in `rules` with empty `native` and `native_tools`, a `covered_by` and a `note` naming the stricter rule
(see [Project-wide tool rules](../config/mars-toml.md#project-wide-tool-rules)). It stays for one
release so a reader of the field keeps working.

`tools.allowed`, `tools.disallowed` and `tools.mcp` are flat native-name lists derived from
`rules` for consumers that predate it. They cannot express `ask`, `*`, or the capability behind
a name; `allowed` never reflects an allowlist, and `mcp` never contains server definitions or
commands. Prefer `rules`. A native name that rules of different actions share goes to the
strictest, so no name is in both `allowed` and `disallowed`.

Claude path scopes use its permission categories, not every bare tool name:
`write(path)`, `edit(path)` and `notebook(path)` become `Edit(path)`, while `read(path)`,
`glob(path)` and `grep(path)` become `Read(path)`. If two scoped capabilities become the same
permission, Mars keeps the strictest action (`deny`, then `ask`, then `allow`) and notes the
shadowed rule. `native_tools` separately keeps the callable tools: scoped `write` names
`["Write"]`, scoped `edit` names `["Edit", "Write", "NotebookEdit"]`, and scoped `grep`
names `["Grep"]`. `WebFetch(domain:...)` is already the native scoped form.

The two fields stay distinct on every harness:

| Harness | Canonical rule | `native` permission | `native_tools` availability |
|---|---|---|---|
| Claude | `write(src/**)` | `Edit(src/**)` | `Write` |
| Codex | `bash(git *)` | `exec_command(git *)` | `exec_command` |
| OpenCode | `web` | `websearch`, `webfetch` | `websearch`, `webfetch` |
| Pi | `edit(src/**)` | `edit(src/**)`, `write(src/**)` | `edit`, `write` |

**Warning semantics:** `warnings[]` contains only unexpected, user-actionable conditions. Routing path facts are NOT warnings — `harness_model_source: "passthrough"` and `harness_model_confidence: "unknown"` (e.g., Pi or explicit harness) appear in routing/provenance fields and do not produce warnings. Real warnings include: enabled-target constraints exhausting auto-routing candidates.

**`harness_model` resolution:** Alias `provider` does not always become `provider/model` in
`routing.harness_model`. Native Codex/Claude preserve the requested spelling;
Pi/OpenCode use the selected probe slug. Example: `-m gptmini` on a project with that alias → Codex +
`harness_model: "gpt-5.4-mini"` (`provider-match`), not `openai/gpt-5.4-mini`. See
`src/models/.context/CONTEXT.md` in the source tree.

```bash
# Ad-hoc: route gpt-5.4-mini from any directory
mars build launch-bundle --model gpt-5.4-mini --json

# Agent mode: build bundle for a synced agent
mars build launch-bundle --agent my-agent --json

# Agent mode with a host's built-in agents; [agents.router] still applies
mars build launch-bundle --agent router --provided-root /opt/tool/bundle --json

# Override harness explicitly
mars build launch-bundle --model gpt-5.4-mini --harness codex --json

# Add extra skills
mars build launch-bundle --agent my-agent --skill my-skill --json
```
