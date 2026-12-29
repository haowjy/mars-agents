# Agent Compilation

During `mars sync`, every agent is compiled to a canonical full-fidelity
artifact in `.mars/agents/`. Native harness artifacts
(`.claude/agents/`, `.codex/agents/`, etc.) are emitted according to
`[settings.native_agents]`. Outside Meridian, Mars defaults to writing every
agent to every configured target harness; under Meridian (`MERIDIAN_MANAGED=1`),
Mars defaults to withholding native copies unless `[settings.native_agents]`
names the harnesses that should receive them.

## The Two Surfaces

Every agent produces a `.mars/agents/<name>.md` artifact regardless of whether `harness:` is set. This is the canonical compiled output: all frontmatter fields preserved, body unchanged. Meridian reads from here at spawn time. Every native file is named after this one, and carries that name inside; the frontmatter `name` is not read ([`name`](agent-profiles.md#name)).

When native emission selects an agent for a harness, a second artifact is emitted in the harness-native directory:

| Target harness | Native artifact |
|---|---|
| `claude` | `.claude/agents/<name>.md` |
| `codex` | `.codex/agents/<name>.toml` |
| `opencode` | `.opencode/agents/<name>.md` |
| `pi` | `.pi/agents/<name>.md` |
| `agy` | `.agy/agents/<name>.md` |

Harness-native artifacts are format-translated and field-stripped. They serve as agent discovery surfaces for harness-native invocation (e.g. `codex --agent coder`). Meridian always uses the `.mars/` artifact for its own spawn logic and applies all policy fields through its own projection layer.

Universal agents (no `harness:`) are always installed to `.mars/agents/` and
can be launched by Meridian against any harness. When `every_agent = true` (the
default outside Meridian), every agent is lowered to each harness in
`[settings.native_agents].harnesses`. When `every_agent = false` (the default
under Meridian), an agent gets a copy in a listed harness only when the first
model of its list that routes — the one `meridian spawn` would run — runs on
that harness, and the copy names that model. A `mode: primary` agent and an
agent in `[settings.meridian.fanout]` never qualify when `every_agent = false`:
neither is launched through a harness's own agent tool.

### Models Mars does not know

Each native file gets the model its `model:` routes to for that harness (`claude-sonnet-5-5` is
`console-anthropic/claude-sonnet-5-5` for OpenCode), and none when Mars knows the model but the
harness cannot run it. A `model:` that names no alias and no catalog model (`sonnet` where no alias
`sonnet` exists, a typo, a model newer than the catalog) is written as is to every file that has a
`model` field, and the sync warns once per agent that Mars could not check it; the harness decides.
Under a list of models (`models`, or `model` with `model-policies`), the first entry that routes wins. When none routes and any
candidate is a model Mars knows, the file gets no model; the unknown token is written only when
every candidate is unknown (then the first one). `mars models alias sonnet <model-id>` defines the alias and translates it.
`mars build launch-bundle` still refuses a model it cannot route.

## Emission Control

Native artifact emission is controlled by `[settings.native_agents]` (also accepted as `[settings.native-agents]`) in `mars.toml`, `mars.local.toml`, or `~/.mars/config.toml`:

```toml
[settings]
targets = [".claude", ".codex"]

[settings.native_agents]
harnesses = ["claude"]
every_agent = false
```

Both fields are optional and merge field by field across config layers (`~/.mars/config.toml < mars.toml < mars.local.toml`). Their defaults depend on `MERIDIAN_MANAGED` independently of each other:

| Field | Outside Meridian (`MERIDIAN_MANAGED` unset) | Under Meridian (`MERIDIAN_MANAGED=1`) |
|---|---|---|
| `harnesses` | Every configured harness in `settings.targets` | `[]` |
| `every_agent` | `true` | `false` |

An explicit `harnesses` list applies outside Meridian too: if you set `harnesses = ["claude"]`, a plain `mars sync` writes native agents only to `.claude/agents/` (while still syncing skills, hooks, and MCP servers to `.codex/`). `harnesses` never activates a target that is not in `settings.targets`: an unknown harness warns (`native-agents-invalid-harness`) and a harness not in `settings.targets` warns (`native-agents-harness-not-in-targets`) and is skipped. Setting `every_agent = true` when no harness is selected and no generic target is configured warns (`native-agents-no-harnesses`): nothing would be written.

Generic (non-harness) targets in `settings.targets` follow `every_agent` alone: they receive canonical `.mars/agents/` copies when `every_agent = true` and withhold them when `every_agent = false`.

Both paths pick the model the way `meridian spawn` and `mars build launch-bundle` do:
- **`every_agent = true` (unfiltered):** every agent (including `mode: primary` and `[settings.meridian.fanout]`) is written to every selected harness. For each harness, Mars routes the agent's model list pinned to that harness; if a model cannot be named for that harness, the file is written without a `model` field (or verbatim as an unchecked token if every candidate is unknown).
- **`every_agent = false` (routing-filtered):** `mode: primary` agents and agents in `[settings.meridian.fanout]` are skipped. For every other agent, Mars routes once across `settings.targets`; if the winning harness is in `harnesses` and `copy_model` can name its model, Mars writes that one copy. Otherwise no copy is written, so a selective copy never runs a different model than `meridian spawn`.

**`MERIDIAN_MANAGED=1`** — when Meridian invokes Mars, it sets this env var, switching the defaults of `[settings.native_agents]` to `harnesses = []` and `every_agent = false`.

**`MERIDIAN_DELIVERS_AGENTS`** — set by Meridian beside `MERIDIAN_MANAGED=1`: a comma-separated list of plugin-hosted harness IDs (`agy`) whose agents Meridian delivers itself. Any configured plugin-hosted harness not named in `MERIDIAN_DELIVERS_AGENTS` always receives every agent in its native directory (today: `.agy/agents/` for `agy --agent <profile>`), regardless of `harnesses` or `every_agent`, both inside and outside Meridian. When Meridian's agy custom-agent setting is off, Meridian sets `MERIDIAN_DELIVERS_AGENTS=agy`, so Mars treats `agy` like any other delivered harness and withholds `.agy/agents/` unless `agy` is listed in `harnesses`. Nothing else changes for it: Antigravity keeps its skills, hooks, and MCP servers in `.agy/`, and routing is independent of agent delivery.

Mars 0.54 no longer reads `settings.agent_emission` or `[settings.meridian.agent_copy]`, which this table replaced. For the line that does what each old value did, see [Retired keys](retired-keys.md#agent_emission-and-agent_copy).

When a native artifact is not emitted because `harnesses` excludes it or
routing-filtered mode does not qualify it, Mars reconciles all harness shapes in
scope for agents currently in `.mars/agents/`. Removal requires an exact prior
lock ownership record, so changing an agent's `harness:` value does not leave
the previously owned native artifact behind.

## Harness Override Passthrough

Mars does not merge `harness-overrides.<target>` into top-level profile values. Top-level fields are the semantic controls for native lowering, prompt assembly, tool policy, and launch-bundle execution policy.

Each harness's own block is written into its native file: `harness-overrides.claude` into `.claude/agents/*.md` and the Claude plugin tree, `harness-overrides.codex` into the Codex TOML, and so on. A block never reaches another harness's file. Mars validates the outer shape and serializability, then leaves nested keys and values alone.

A key Mars lowers itself keeps Mars's value, whether or not the profile set it (`name`, `description`, `model`, `skills`, `tools`, `disallowedTools` and `effort` for Claude; the fields of each target's table below). The override is dropped. A key that carries permissions (`tools`, `disallowed-tools`, `permission`, `permissions`, `permission-mode`, `sandbox_mode`, `approval_policy`) counts as a lost restriction, and every sync reports it. Any other dropped key (`name`, `model`, `developer_instructions`, an unknown key) is not known to restrict, so only `mars sync --verbose` shows it: ``agent `x`: 1 field dropped for .claude (harness-overrides.claude.model)``.

For launch bundles, Mars also selects the `harness-overrides.<resolved-harness>` block and preserves that mapping exactly in `execution_policy.native_config`.

Example: an agent has `effort: low` and `harness-overrides.codex.effort: high`. Codex native lowering writes `model_reasoning_effort = "low"` and adds the other Codex keys of the block; the launch bundle carries `{ "effort": "high" }` under `execution_policy.native_config` for the harness/runtime to interpret.

`harness-overrides.meridian-flow` and `harness-overrides.meridian-cli` are reserved consumer namespaces, not harnesses. A block stays in `.mars/agents/` and is never lowered or selected for a launch. See [Schema v1](schema-v1.md#harness-overrides-and-the-consumer-namespaces).

## Per-Target Field Mapping

### Skill references in native agents

Both lists here already hold what the agent's loaded skills
[bring with them](skill-compilation.md#skills-and-subagents), less what a config file drops.

Native agent files preserve the `skills.load` / `skills.available` distinction instead of
copying the raw field:

- Claude subagents preload only `skills.load` through their native `skills:` field.
  `skills.available` is never put in that field.
- Every available-only `skills.available` entry is named in a generated body instruction.
  Codex, OpenCode and Pi, which have no per-agent preload field, receive the same kind
  of instruction for `skills.load`. If a name occurs in both channels, `load` takes precedence just
  as it does in a launch bundle.
- Claude also receives the load instruction because one file serves both native subagents, which
  preload `skills:`, and `claude --agent` sessions, which do not. The instruction says "unless
  they are already in your context" so the subagent path does not reload them.
- Agy has no preload field either, and its file holds the text of each `skills.load` skill
  ([below](#loaded-skills-in-an-agy-agent-file)) instead of the instruction to load it.

Mars appends a paragraph for each list after a blank line at the end of the authored body:

```text
Load these skills before starting, unless they are already in your context: /review.

Additional skills are available if relevant to the task (check their descriptions before loading): /diagnose.
```

The available skills get their own paragraph, worded as an offer, so a model does not read them
as more skills to load at startup.

Keeping the guidance last leaves the authored instructions intact and gives every harness a
native `/name` reference to resolve. Outside Agy, Mars does not inline skill bodies: the harness
loads the skill itself, so its text would be there twice. In Claude and OpenCode plugin
builds, the plugin passes qualified names into lowering so generated references are born qualified
(for example, `/meridian-dev-workflow:review`), and the prose pass qualifies authored `/skill`
references across lowered agent bodies and every `.md` file copied into each skill directory; Agy
plugin builds keep bare `/skill` references.
Native preload fields and the text in an Agy file are exact. Body guidance preserves the requested names and intent, but the
harness may not act on a prose instruction, so the tables classify it as approximate rather than
dropped. It is the designed per-target representation and does not emit a lossiness warning.
Claude `skills.load` is exact for native subagents but approximate for the dual-use
`claude --agent` path.

### `.mars/agents/<name>.md` (Canonical)

Full fidelity — all source frontmatter preserved after compilation. No fields are stripped. Body unchanged.

### `.claude/agents/<name>.md`

YAML frontmatter + markdown body. Claude Code reads this directly.

| Source field | Claude native | Classification |
|---|---|---|
| the filename | `name:` | exact |
| `description` | `description:` | exact |
| `model` | `model:` | exact |
| `skills.load` | `skills:` plus the end-of-body reminder used by `claude --agent` | exact for subagents; approximate for `--agent` |
| `skills.available` | end-of-body `/name` guidance; never put in `skills:` | approximate |
| `tools` allowlist (`'*': deny`) | `tools:` (+ projected `mcp__…` MCP tokens) | Claude's `tools:` restricts the agent to what it lists, so only an allowlist lowers to it. An allowlist with nothing Claude can name is `tools: []`, which Claude reads as no tool. Map-form grants write no `tools:` (an omitted `tools:` inherits every tool, so nothing is lost) |
| `tools` denials | `disallowedTools:` (+ projected `mcp__…` MCP tokens) | deny rules projected to Claude's tool names. Claude reads `disallowedTools` in an agent file and ignores `disallowed-tools` (a skill's key); a scoped entry such as `Bash(git push *)` would remove the whole tool there, so only whole-tool denies are written and each scoped deny is a lost shell or tool restriction, shown by default (one line for the project, one per agent with `--verbose`) |
| `tools` `ask` rules | dropped | Claude agent files have no field for them (a `tools:` list would also strip every tool the map does not name); Mars records each as dropped lossiness |
| `effort` | `effort:` | exact: the level the model and Claude Code both take (`low` to `max`). A level outside that, `none` included, moves to the nearest one with an `agent.effort-moved` warning |
| `approval` | dropped | dropped |
| `sandbox` | dropped | dropped |
| `network` | dropped | meridian-only |
| `network-allow`, `network-deny` | dropped | meridian-only |
| `mode` | dropped | dropped |
| `model-invocable`, `user-invocable` | dropped when `false` | dropped |
| `model-policies` | dropped | meridian-only |
| `models` (more than one entry) | dropped | meridian-only |
| `harness-overrides` | the harness's own block, as extra keys | the harness's own block, as extra keys |
| `harness` | dropped | dropped |

`approval`, `sandbox`, `network` and the network host sets are applied at launch time by Meridian through its harness projection layer, not stored in the agent file. The same holds for the `effort`, `sandbox`, `approval` and `network` a matching `model-policies` rule or `[agents.<name>]` overlay sets: Mars resolves them for the native file with the [launch bundle's precedence](schema-v1.md#model-policies) minus the command line, so the file and the bundle agree.

### Project-wide tool rules in agent files

`mars sync` writes each agent's rules after joining the project's `[settings.tools]` rules and
the agent's `[agents.<name>.tools]` overlay (the launch bundle builds the same rules; see
[Project-wide tool rules](mars-toml.md#project-wide-tool-rules)). An unscoped project-wide deny
reaches `.claude` as a `disallowedTools` entry and `.opencode` as a permission entry, like the
agent's own denies; the other targets carry none. A rule that a stricter one covers stays in the
bundle with no native name and a `note`, and is not written to the file.

### `load` and `defer`

Mars tells no harness here when to load a tool's definition, so `load` and `defer` are written as
`allow` for all of them, before anything below is worked out: the agent has the tool, and its
definition loads as the harness loads any other. For an agent's own rules, the files are the ones
`allow` would give, MCP rules included. A `load` or `defer` in `[settings.tools]` can add an entry
where a project-wide `allow` is dropped (an agent with a `'*'` rule), such as `mcp__github__search`
for an agent that allows `mcp(github)`; it names only tools the agent already allows. The launch
bundle's rule says `allow` with a `note`, and `--verbose` lists the rule as not carried. `'*': defer` and
`'*': load` are `'*': allow`, not an allowlist. An OpenCode `permission` block under `harness-overrides` is in OpenCode's own words, which have no `load` or
`defer`: Mars leaves such an entry out and reports it.

### Tool name projection

Mars owns both permission-rule names and unscoped harness tool names. A profile's capability
(`edit`, `web`, `ask_user`, …) becomes both facts through one explicit table per harness
(the table below is the vocabulary Mars reads);
no name is derived by convention. The launch bundle puts permission spellings (including
patterns) in `native` and unscoped availability names in `native_tools`. A capability can cover
several native tools, and the launch bundle reports one of three outcomes per rule:

- `known`: the table names it.
- `absent`: the harness cannot do this at all, so there is nothing to allow or deny.
- `unknown`: Mars cannot name it for this harness. A deny there is not enforced, and `absent`
  would report it as met. The tool is left out of native output, the bundle rule carries an
  empty `native` and a `note` with the reason, and Meridian reports the gap rather than
  guessing around it. The `note` says which of three it is: the harness can do the thing but
  has no tool to switch it (Codex reads, globs and greps through its shell; Codex and Pi load
  skills by reading `SKILL.md`; "codex loads skills by reading files; no switch"), Mars has no
  entry for the tool on this harness, or Mars does not recognize the name (a typo, most
  likely). The bundle adds no warning for any of them: Meridian prints `warnings[]` at every
  launch, so a permission gap travels in `native_status` and `note` alone, and `mars sync`
  is where an author hears about a typo.

The bundle's `*` rule (the `*: deny` of an allowlist) names no tool, so it has empty `native`
and `native_tools` lists and no `native_status`. Absent, unknown and fully shadowed rules also
have an empty `native_tools`; it follows the same `native_status` semantics as `native`.
For a `*: deny` allowlist, consumers build the availability set from known `allow` and `ask`
rules' `native_tools`; `deny` rules name what they concern but grant no availability.

These are all the capabilities a profile can name, besides `*` (every tool no other rule
names) and `mcp(server)` / `mcp(server/tool)` (MCP tools, below). Each cell is what the
bundle's `native` carries for a bare rule; "(scoped: ...)" is the spelling once the rule has
a pattern. *absent*: the harness has no such tool, so a deny is already met. *no switch*: the
harness can do it but has no tool to turn off (`native_status: unknown`, with a `note`).
The table follows
`crates/mars-schema/src/tool_natives.rs`, which is the source of truth; change both together.

| Capability | Covers | Claude | Codex | OpenCode | Pi | Agy |
|---|---|---|---|---|---|---|
| `bash` | shell commands | `Bash` | `exec_command` | `bash` | `bash` | `run_command` |
| `read` | read a file | `Read` | no switch | `read` | `read` | `read_file` |
| `write` | create or overwrite a file | `Write` (scoped: `Edit(path)`) | `apply_patch` | `edit` | `write` | `write_file` |
| `edit` | change a file (on Claude and Pi this also covers writing) | `Edit`, `Write`, `NotebookEdit` (scoped: `Edit(path)`) | `apply_patch` | `edit` | `edit`, `write` | `edit_file`, `write_file` |
| `agent` | start or message sub-agents | `Agent`, `SendMessage`, `ListAgents` | `spawn_agent`, `send_input`, `resume_agent`, `wait_agent`, `close_agent`, `send_message`, `followup_task`, `interrupt_agent`, `list_agents` | `task` | absent | `invoke_subagent`, `define_subagent`, `manage_subagents`, `send_message` |
| `task` | the task list (todo tools) | `TaskCreate`, `TaskGet`, `TaskList`, `TaskOutput`¹, `TaskUpdate`, `TaskStop`, `TodoWrite` | `update_plan` | `todowrite` | absent | `update_steps` |
| `skill` | load a skill on demand | `Skill` | no switch | `skill` | no switch | no switch |
| `workflow` | run a multi-agent workflow | `Workflow` | absent | absent | absent | `run_workflow` |
| `glob` | find files by name | `Glob` (scoped: `Read(path)`) | no switch | `glob` | `find` | no switch |
| `grep` | search file contents | `Grep` (scoped: `Read(path)`) | no switch | `grep` | `grep` | no switch |
| `notebook` | edit a Jupyter notebook | `NotebookEdit` (scoped: `Edit(path)`) | absent | absent | absent | absent |
| `web` | `web_search` and `web_fetch` together | `WebSearch`, `WebFetch` | `web_search` | `websearch`, `webfetch` | absent | `search_web` |
| `web_search` | search the web | `WebSearch` | `web_search` | `websearch` | absent | `search_web` |
| `web_fetch` | fetch a URL | `WebFetch` | no switch | `webfetch` | absent | absent |
| `ask_user` | ask the human a question | `AskUserQuestion` | `request_user_input` | `question` | absent | `ask_question` |
| `cron` | scheduled jobs | `CronCreate`, `CronDelete`, `CronList` | absent | absent | absent | `schedule` |
| `notifications` | push notifications | `PushNotification` | absent | absent | absent | absent |
| `plan_mode` | enter or leave plan mode | `EnterPlanMode`, `ExitPlanMode` | absent | `plan_enter`, `plan_exit` | absent | absent |
| `worktree` | enter or leave a git worktree | `EnterWorktree`, `ExitWorktree` | absent | absent | absent | absent |
| `lsp` | language-server queries | `LSP` | absent | `lsp` | absent | absent |
| `monitor` | watch a background process | `Monitor` | absent | absent | absent | absent |
| `send_user_file` | send the user a file | `SendUserFile` | absent | absent | absent | absent |
| `schedule_wakeup` | schedule its own wake-up | `ScheduleWakeup` | absent | absent | absent | `schedule` |
| `remote_trigger` | remote triggers | `RemoteTrigger` | absent | absent | absent | absent |
| `tool_search` | load deferred tool definitions | `ToolSearch` | `tool_search` | absent | absent | absent |
| `image` | view an image file | no switch | `view_image` | no switch | no switch | no switch |
| `generate_image` | generate an image | absent | `image_generation` | absent | absent | `generate_image` |
| `generate_speech` | generate speech audio | absent | absent | absent | absent | `generate_speech` |
| `generate_music` | generate music | absent | absent | absent | absent | `generate_music` |
| `ls` | list one folder | absent | absent | `list` | `ls` | no switch |
| `work` | Meridian Flow's work tool | absent | absent | absent | absent | absent |

¹ `TaskOutput` was removed from Claude in 2.1.277, which ignores the name. It stays because
older builds offer it and Meridian denies it with the task list.

OpenCode names are the v1 permission
vocabulary; the consumer that knows the running OpenCode version translates to v2 spellings
(`bash` → `shell`, `task` → `subagent`). OpenCode has one `edit` permission for `edit`,
`write` and patch, so `write` and `edit` share a name there. Codex `bash` names `exec_command`
alone: `write_stdin` only feeds a session `exec_command` opened. Each row is pinned by a test
against the harness's real tool list, with the source (docs, binary, probe) written beside the
table. Antigravity (`agy` 1.6.4) lists only names a probe loaded as agent tools: `absent` there means Mars knows no name to write, not that `agy` has no such tool. Mars writes only 1.6.4's canonical names. `write_to_file`, `replace_file_content` and `view_file` are deprecated aliases of `write_file`, `edit_file` and `read_file`, and an agent that lists a name beside its alias fails to start. `find_by_name`, `grep_search`, `list_dir` and `multi_replace_file_content` still load but do nothing, so `glob`, `grep` and `ls` are no switch: `agy` does them through its shell. `cron` and `schedule_wakeup` share `schedule`, so a deny of either removes both. `manage_task` is given to every agent, even one with `tools: []`, so no capability can deny it.

The table shows bare Claude tool rules. Claude uses permission categories for scoped file
rules instead: `write(path)`, `edit(path)` and `notebook(path)` project to `Edit(path)`;
`read(path)`, `glob(path)` and `grep(path)` project to `Read(path)`. Claude accepts
`Write(path)`, `NotebookEdit(path)`, `Glob(path)` and `Grep(path)` spellings but does not
consult them. The separate `native_tools` list still names the callable tools: scoped `write`
names `Write`, scoped `edit` names `Edit`, `Write` and `NotebookEdit`, and scoped `grep` names
`Grep`. The bundle adds a `note` to a scoped rule when the valid category spelling also covers
sibling built-in tools. Bare rules keep the table's names. `WebFetch(domain:...)` is already
Claude's valid scoped spelling and stays unchanged.

MCP refs keep their own projection ([below](#mcp-tool-policy-references)). A wire token (`mcp__server__tool`) is
projected as the `mcp(...)` ref it stands for, except that on Codex and Pi a token for one tool passes
through as its own name.

**The strictest rule keeps a native name.** On every harness, of the rules that match a call
the strictest action wins (deny, then ask, then defer, then load, then allow), however narrow a key is. Mars applies
that to each native permission name before anything is emitted: when rules of different
actions name the same name, the strictest keeps it and the others lose it. `edit: deny` with
`write: allow` denies `Write` on Claude and `write` on Pi, because `edit` covers `Write` and the
`write` allow loses it; `web: deny` beside `web_fetch: allow` likewise. A rule that loses every
name gets empty `native` and `native_tools` lists and a `note` saying so. Where a harness names
one tool for two capabilities (Codex and OpenCode for `write` and `edit`) the same step decides
it, so the deny wins there too. The bundle's `native` and `native_tools` lists, the flat lists
and Claude agent files all carry the resolved names.

**Native agent files cannot hold everything.** An `ask` rule has no field in an agent file.
An allowlist with nothing allowed does: it is written as `tools: []`, because an omitted
`tools:` inherits every tool. A map-form `allow` is a grant, not an allowlist, so it writes no `tools:` field: Claude
would read `tools: [Bash]` as "only Bash". Omitting `tools:` inherits every tool, so the
grant loses nothing and Mars records no lossiness for it.
Mars records an `ask` rule as dropped lossiness on a file that cannot
hold it and never drops it silently; Meridian enforces them from the launch bundle. Codex and Pi agent files carry no tool list at
all, so any allow, ask or deny rule is recorded as dropped there too; OpenCode's file carries
them all in its `permission` map (below).

### `.codex/agents/<name>.toml`

TOML format. Codex reads this for native agent invocation.

| Source field | Codex native key | Classification |
|---|---|---|
| the filename | `name` | exact |
| `description` | `description` | exact |
| `model` | `model` | exact |
| `effort` | `model_reasoning_effort` | exact: the level the model takes. Codex passes any level through, so the model's models.dev row decides; a level it lacks moves to the nearest with an `agent.effort-moved` warning |
| `sandbox` | `sandbox_mode` | exact |
| `network` | dropped | dropped |
| `network-allow`, `network-deny` | dropped | dropped |
| `approval` | `approval_policy` | exact |
| body | `developer_instructions` | exact |
| `skills.load` | end-of-body `/name` guidance | approximate |
| `skills.available` | end-of-body `/name` guidance | approximate |
| `tools` allow list (`{"*": deny, read: allow}`) and `ask` rules | dropped (reported as `tools (…)`); a plain grant is not a loss | dropped |
| `tools` deny rules | dropped (reported as `tools (deny …)`) | dropped |
| `mcp(...)` in `tools` | dropped (lossiness); enable servers via `mcp/<name>/mcp.toml` | approximate |
| `mode` | dropped | dropped |
| `model-invocable`, `user-invocable` | dropped when `false` | dropped |
| `model-policies` | dropped | meridian-only |

Mars does not write `network_access` or host sets into Codex native TOML. Native Codex
therefore keeps its own network default (off for `workspace-write`) rather than
honoring the profile's `network` value. An Agent's own `network`, `network-allow` or `network-deny` is reported as dropped on that Agent. A project's `[settings]` network (`default-network`, `network-allow`, `network-deny`) is not any one Agent's: `mars sync` reports it once for the `.codex` target, not on every Agent. A launch through Meridian enforces `network` from
the bundle's `execution_policy.network`.

**Approval value mapping:**

| `approval:` | `approval_policy` |
|---|---|
| `default` | (omitted) |
| `auto` | `"on-request"` |
| `confirm` | `"on-request"` |
| `never` | `"never"` |

`auto` and `confirm` write the same value: Codex has dropped `"untrusted"`, and `approvals_reviewer` is not written in an agent file. Meridian sets the reviewer on its own launches. Codex does not validate this key in agent files, so whether it takes effect there is unconfirmed.

**Example output:**

```toml
name = "coder"
description = "Implementation agent for code changes"
model = "gpt55"
model_reasoning_effort = "high"
sandbox_mode = "workspace-write"
approval_policy = "on-request"
developer_instructions = """
# Coder

You turn approved plans into working code.
"""
```

### `.opencode/agents/<name>.md`

YAML frontmatter + markdown body.

| Source field | OpenCode native | Classification |
|---|---|---|
| the filename | `name:` | exact |
| `description` | `description:` | exact |
| `model` | `model:` | exact |
| `mode` | `mode:` | approximate |
| body | body | exact |
| `skills.load` | end-of-body `/name` guidance | approximate |
| `skills.available` | end-of-body `/name` guidance | approximate |
| `approval` | dropped | dropped |
| `sandbox` | dropped | dropped |
| `network` | dropped | meridian-only |
| `network-allow`, `network-deny` | dropped | meridian-only |
| `tools` allow list (`{"*": deny, read: allow}`), `ask` rules, scoped rules (`bash(git *)`), `deny` rules (`mcp(...)` refs included) | the `permission` map, in the order below | exact |
| an allow in an allow list that Mars cannot name on OpenCode (`image`: no switch) | dropped (reported as `tools (allow …)`): the `*` default denies it | dropped |
| a plain grant (`bash: allow`, no `*`) | nothing: it restates OpenCode's default and would override the project's own `opencode.json` rules | not a loss |
| `effort` | dropped from frontmatter (any value, `none` included) | approximate |
| `mcp(...)` in `tools` | `permission` entries named `<server>_<tool>`, like any rule; the launch bundle projects the same tokens | approximate |
| `model-invocable`, `user-invocable` | dropped when `false` | dropped |
| `model-policies` | dropped | meridian-only |

OpenCode's agent file has one tool control, the `permission` map (its `tools` booleans are
deprecated). A rule lowers to `<tool>: <effect>`, or `<tool>: {<pattern>: <effect>}` when it is
scoped, using the permission names in the table above (`write` and `edit` both become `edit`);
`*: deny` or `*: ask` becomes the `"*"` key. OpenCode loads the v1 map and renames `bash` to
`shell` itself.

**The guarantee.** Three names. The *policy* is the agent's tool rules as projected above
(`execute: deny` included). The *override* is the author's
`harness-overrides.opencode.permission`, written in OpenCode's language: its meaning is the
last matching entry in the author's order. The *outside rules* are everything OpenCode composes
that Mars does not write: its built-ins (`* allow`, `read *.env: ask`), the project's and the
user's `opencode.json` (top-level and `agent.<name>`), plugins and a launcher's config.

> Read on its own by OpenCode's last-match rule, the `permission` map gives every call an
> action at least as strict as the policy gives it and at least as strict as the override
> gives it, exactly the policy's action when there is no override, and no rule at all for a
> call both leave at the default.

**The boundary.** The guarantee stops at the map. OpenCode appends an agent file's rules after
the built-ins and `opencode.json`, and the last match wins, so for a call the map has a rule
for, the outside rules before it do not apply. An `ask` or an allowlist `allow` in the file
beats the project's `opencode.json` deny for that tool, and `read: allow` skips the built-in
`read *.env: ask`; a `*` rule in the map does this for every tool. This is OpenCode's agent
precedence and holds for a hand-written agent file too. A restriction every agent must keep
belongs in `[settings.tools]`, which is part of the policy and so is held by the guarantee.
Rules a launcher adds after the file (Meridian's `OPENCODE_CONFIG_CONTENT` entry) and plugin
rules come last and decide first.

**Reading the two sources.** Both become rules `(key, resource, effect)`.

- Keys are compared by the name OpenCode matches: it renames v1 keys on load and glob-matches
  action keys against the new name, so `bash` and `shell` are one key, as are `task` and
  `subagent`, and `write`, `patch` and `edit`. `"sh*"` matches the shell; `"ba*"` does not.
- The override is read in the author's order, `*` included: OpenCode applies `{read: allow,
  "*": deny}` as `read` allowed, then everything denied. An entry before the author's `*`
  (or a rule before a later rule that covers it in the same action) never applied and is not
  written. An entry Mars cannot read (not an effect, or a map of pattern to effect) is not
  written. Each is reported.

**Joining them.** Two rules with the same key and resource become one with the stricter effect.
The map's `*` is the stricter of the policy's `*` and the author's. A rule only one source
wrote must not answer weaker than the other source does for the calls it matches. That answer
is the other source's resource-`*` rule in the same key when it has one (that rule is written
and already sets the floor), otherwise its `*`. A weaker `ask` is written as `deny`. A weaker
`allow` is written at that bound, except in a key sorted below, where it is left out when the
map's `*` already equals the bound and the call falls to `*`. An allow in the policy is written
only under a restricting `*`: elsewhere it restates OpenCode's default and could only override
outside rules.

**Emit order.** Mars resolves a call by the strictest matching rule; OpenCode, by the last
matching rule. The map is ordered so the last match is the strictest:

1. `"*"` first, when the map has one.
2. Keys in three bands: keys whose rules are all `allow`, then every other key, then keys whose
   rules are all `deny`. Inside a band, the policy's keys in policy order, then keys only the
   override names in the author's order. Action keys are globs, so two keys can match one call
   (`mcp(srv)` is `srv_*`, `mcp(srv/x)` is `srv_x`); the bands put the deny after the allow
   whatever the policy's order.
3. Inside a key the policy names, rules go allow, ask, deny; the sort looks at the effect only,
   so it holds for any pattern syntax. A key only the override names keeps the author's order,
   so `bash: {"*": ask, "git *": allow}` still means what it says. Spellings of one key
   (`write`, then `edit`) keep the order the author wrote them in.
4. Two keys in the middle band that can match one call (one is a glob that matches the other's
   name; two globs count as overlapping) are safe only when every rule in both has one effect.
   Otherwise each glob key of the pair is written as `deny`.

The map can be stricter than both sources in three places: a key both sources name (the sort
overrides the author's order), a rule raised by the join, and a glob key written as `deny`.
Each is a dropped permission, and `mars sync` prints it. So is an override entry that is not
written, and a policy allow left out under the author's `*`.

Rules are grouped by OpenCode action, not by capability, so a `write` allow and an `edit`
scope land in one list.

A shell deny, `ask` or scoped rule that is not an allow also denies `execute`, OpenCode's code
mode, which runs arbitrary code and stays offered when only the shell is restricted (checked on
OpenCode 2.2.5: `bash: deny` left `execute` running `return 1+1`, and `execute: ask` ran it
without asking). Under `*: deny` it is already closed. `skill` needs no
extra rule: `*: deny` refuses loading an existing skill, though the tool is still listed and a
name that does not exist answers "Unable to load skill" before any permission check.

The file keeps the v1 `permission` map and not the v2 `permissions` array. OpenCode 2.2.5 loads the v1
map from an agent file and keeps its key order; a file with `permissions` ignores `name`,
`permission` and `tools`; and the Claude-style plugin build reads this same map.

What stays lost on OpenCode: `ask` in a non-interactive `opencode run` is refused unless the
run passes `--auto`, because the file cannot say otherwise; `sandbox`, `approval` and `network`
have no field (Meridian applies them at launch); and a tool Mars has no OpenCode
name for (`image`) cannot be allowed or denied. `mcp(*)` is written as `*_*`, which OpenCode
glob-matches against every action, so it also denies OpenCode's own tools whose names have an
underscore (`experimental_image_generate`, checked on OpenCode 2.2.5); Mars cannot name an
unknown server's tools any other way. Two MCP references can also project to one name
(`mcp(my/srv_tool)` and tool `tool` of server `my_srv` are both `my_srv_tool`), and a rule for
one then covers the other.

The boundary above is one line per sync: when the project's `opencode.json` (or `.jsonc`, here
or under `.opencode/`) has a `permission` key and any agent's map holds a rule that is not a
deny, `mars sync` prints that those agents decide the tools they name themselves over it, and
`--verbose` shows the text. It looks for the key as text and does not read the file.

OpenCode has no per-agent skill preload field. Its separate `.opencode/skills/` surface makes the
generated `/name` references resolvable.

`effort` on OpenCode subprocess maps to `--variant`; on streaming/TUI launches it's dropped.

### `.agy/agents/<name>.md`

YAML frontmatter + markdown body, in an `agy` plugin: `agy` reads `.agy/` through the project's
`.agents/plugins.json` (see [mcp-and-hooks.md](mcp-and-hooks.md#antigravity-agy)), and tolerates
frontmatter keys it does not know. `mars build plugin` writes the same lowered agent files to
`plugin/agy/agents/<name>.md`, with bare `/<skill>` references (since `agy` lists plugin skills
under their bare name). `agy` skips any agent whose frontmatter has no `description`, so Mars warns
(`native-agent-no-description`) when one is missing.
Under Meridian with `MERIDIAN_DELIVERS_AGENTS=agy`, none is written ([Emission Control](#emission-control)).

| Source field | Antigravity native | Classification |
|---|---|---|
| the filename, `description` | `name:`, `description:` | exact |
| `mode` | not written: `agy` takes `mainAgent: false` to mean "not selectable by `--agent`" and runs the default agent instead, so Mars writes neither role key | meridian-only |
| `tools` | `tools:` (see below) | exact for an allowlist, for no rules and for whole-tool denies; scoped denies and `ask` are dropped |
| `model`, `effort` | not written: the model and effort come per session from `meridian agy -m`/`--effort` (or `agy --model` by hand), as one `--model` slug ([below](#agy-model-and-effort)) | meridian-only |
| `skills.load` | the skill's text, at the end of the body ([below](#loaded-skills-in-an-agy-agent-file)) | exact |
| `skills.available` | a body line that names them (`agy` loads a skill by reading it) | approximate |
| `approval`, `sandbox`, `network`, `model-policies` | not written | meridian-only |

`tools` is always written, because an `agy` agent with no `tools` key has no write and no shell.
`agy` has no wildcard (`*` and `all` fail the agent at its first prompt), so with no rules, or rules that only allow, it is every tool name Mars knows for `agy`. With an allowlist (`"*": deny` plus allows)
it is the native names of the allowed tools. Mars never writes `call_mcp_tool`: an agent whose
`tools` lists it fails at its first prompt, and `agy` gives every agent every MCP server whatever
`tools` says. `tools` is an allowlist, so a deny of a whole tool (`edit: deny`) is carried by leaving
that tool's names out of the list. Two capabilities that share a native name (`write` and `edit` both name `write_file`) resolve as everywhere else, the deny wins: `write: allow` beside `edit: deny` leaves `write_file` out, and sync reports the allow as lost. `agy` has no deny list and its shell takes no pattern, so a scoped
deny (`bash(rm *)`), an `ask` and an MCP deny stay out of the file and sync reports each as a lost restriction, and so
is an allow the file cannot name or scope (`bash(npx test *)`, which would otherwise need the whole shell): the agent
has less than the profile grants. The native agent file does not enforce those lost restrictions. Meridian 0.31 runs agy headless for spawns and execs it for `meridian agy`; launch-time scoped permissions are described below. An allowlist that names no tool Mars
can spell writes `tools: []`: `agy` then gives the agent no tool but its MCP servers, where
leaving the key out would give it the read and web tools.

**Scoped denies and asks on `agy`.** `agy --settings` takes `permissions.deny` and `permissions.ask` for one
launch, so the launch bundle (`mars build launch-bundle --harness agy`) carries a scoped rule there as
`native_permission`, a list of permission strings, with a `note` saying what `agy` does not catch. `native`, `native_tools` and `native_status` keep their meaning (tool names and whether Mars knows them), so a scoped rule on `agy` still reads `native_status: unknown`. Every other entry omits `native_permission`. `agy`
blocks only these forms; every other rule stays `unknown` with its reason
appended to the `note`, and an allow is never carried, because `--settings` replaces the user's allow list.

| Rule | `agy` permission |
|---|---|
| `bash(<words>)`, `bash(<words> *)`, `bash(<words>:*)`, plain words only (letters, digits, `_ . / = @ + , -`, single spaces), not starting with `VAR=value`, `env`, `cd`, `timeout` or `nice` (agy looks through those, so the prefix would never match) | `command(<words>)`, a whole-word prefix |
| `write(<path>)`, `edit(<path>)` | `write_file(<path>)` |
| `read(<path>)` | `read_file(<path>)` |
| `skill(<name>)`, deny only | `read_file(.agy/skills/<name>)` and `read_file(.agents/skills/<name>)` |
| `mcp(<server>/<tool>)` | `mcp(_agy_<server>/<tool>)` and `mcp(<server>/<tool>)` |
| `mcp(<server>)`, `mcp(<server>/*)` | the same two with `/*` |

An MCP rule carries both spellings because `agy` names a server from the `.agy/` plugin's `mcp_config.json` `_agy_<server>` (which is where Mars installs servers), and a server from `.agents/mcp_config.json` or `agy mcp add` keeps its bare name; the cost is that it also stops a same-named server from the other source. Not verified: whether a top-level `mcp_<server>_<tool>` call is stopped as well, and whether `agy` finds a name that has characters other than letters, digits, `_` and `-`, which the rule writes as `_`. A server Mars installs is safe, because Mars [gives it the same form](mcp-and-hooks.md#antigravity-agy) in `.agy/mcp_config.json`. A tool with such a name, and a server you added with `agy mcp add` or in `.agents/mcp_config.json`, may not be stopped; for the server, use letters, digits, `_` and `-` in the name you give it.

A file path is relative, with no `..`, `~` or glob, and a trailing `/` is dropped; `dir/*` and `dir/**` mean the directory and
everything under it. A permission string never reaches the agent file's `tools:` or the bundle's
`allowed` and `disallowed` lists: one unknown name in `tools:` fails the agent at its first prompt.
The agent file still lacks these rules, so sync reports each one as lost. Meridian passes
the launch-time permissions for both headless spawns and `meridian agy`;
`agy --agent <name>` run by hand reads only the file.

#### Loaded skills in an `agy` agent file

`agy` puts the agent file in its system prompt, which stays when it compacts a long conversation.
Text the model read from a skill file does not. So Mars writes the text of every `skills.load` skill
into the file, after the profile and the line that names the available skills. For an agent with
`load: [review]` and `available: [diagnose]`:

```text
You review pull requests.

Additional skills are available if relevant to the task (check their descriptions before loading): /diagnose.

The full text of the skills below is already loaded. Relative paths in a skill start from its `Files` folder, which is given from the project root.

# Skill: /review (loaded)

Files: `.agy/skills/review/`

Read the diff first, then [the checklist](resources/checklist.md).
```

- **What the text is.** The body of the installed `.agy/skills/<name>/SKILL.md`, without its
  frontmatter, in the order `load` lists the skills. It is therefore the
  [`agy` variant](skill-compilation.md#skill-variants) when the skill has one, and it is whole even where
  `agy` stops reading a skill file (24,000 bytes).
- **When it changes.** On `mars sync`. After you edit a skill, in `.mars-src/` or in place, the agent
  file holds the old text until the next sync; a skill `agy` reads by itself is current at once. An
  agent file you edited by hand keeps your version, old skill text included, until you run
  `mars sync --force` or its package changes the agent.
- **A skill with no readable copy** in `.agy/skills/` is named instead: `Load these skills before
  starting, unless they are already in your context: /review.`
- **Folders are relative**, so a committed file works in any checkout. In a plugin the folder is
  `skills/<name>/`, from the plugin's root.
- **Your own skills stay yours.** You may commit a project agent's file, so it holds only the text
  of skills the project supplies, and every teammate gets the same file and `mars.lock`. A skill only
  your [user level](../cli/user-level.md) or a host supplies is named, as above, and `agy` loads your
  copy when the model asks for it. If your copy replaces one of the project's, the file still holds
  the project's text, while `.agy/skills/<name>/` holds yours. Your own agents get the text of
  your copies.
- **Edits you make in place** in `.agy/skills/` or `.mars/skills/` do reach the agent file at the next
  sync, and change its checksum in `mars.lock`. Put a change meant to last in `.mars-src/`.

#### `agy` model and effort

`agy --model <slug>` takes the model and its effort as one value, and `agy --model <tiered slug>
--effort <other>` fails. `mars build launch-bundle --harness agy` therefore resolves both to one
slug from `agy models`, and `routing.harness_model` is the value to pass as `--model`; the
`execution_policy.effort` is the tier that slug carries. Routing can select `agy` automatically or through a profile, overlay or alias harness,
`harness_order`, `default_harness`, or a `--harness agy` pin. Target scope and caller
exclusions apply in every case.

| Model asked for | `harness_model` |
|---|---|
| a family with an effort (`gemini-3.8-flash`, `high`) | the listed slug for it (`gemini-3.8-flash-high`); a level the family lacks moves to the nearest one it lists, with a warning |
| a family, no effort | the bare family, which `agy` starts at its Medium tier |
| a family with one tier (`gpt-oss-120b`) | that tier's slug, whatever effort was asked (warning if it differs) |
| a slug with no tier (`gemini-pro-orchestrator-neon`) | the slug; an effort is not sent, with a warning |
| a tiered slug (`gemini-3.8-flash-low`) | the slug; its tier is the effort at the precedence of the layer that named the model. An effort at that layer or above overrides it, with a warning |

A tier is a trailing effort-level name (`low`, `medium`, `high`, `xhigh`, ...): `-neon` is not
one. Without a usable `agy models` listing the model passes through unchanged and an effort is
not sent, with a warning.

### `.pi/agents/<name>.md`

YAML frontmatter + markdown body.

| Source field | Pi native | Classification |
|---|---|---|
| the filename | `name:` | exact |
| `description` | `description:` | exact |
| `model` | `model:` | exact |
| `mode` | `mode:` | approximate |
| body | body | exact |
| `skills.load` | end-of-body `/name` guidance | approximate |
| `skills.available` | end-of-body `/name` guidance | approximate |
| `effort` | dropped (any value; Pi's own off spelling is `--thinking off`) | approximate |
| `mcp(...)` in `tools` | dropped (lossiness) | approximate |
| `network` | dropped | meridian-only |
| `network-allow`, `network-deny` | dropped | meridian-only |
| All other policy fields | dropped | dropped |
| `model-policies` | dropped | meridian-only |

## MCP tool-policy references

MCP access is gated with inline `mcp(...)` entries in `tools` (`allow`, `load`, `defer`, `deny` or `ask`). This
replaces the removed `mcp-tools:` frontmatter field. Grammar and authoring examples:
[Changing an agent for your project](../agent-settings.md#what-to-write).

Names keep their case. Mars gives every server and tool name one form when it reads it, and writes and
compares that form everywhere, Meridian Flow included: `_` for each character that is not an ASCII
letter, a digit, `_` or `-` (two for one outside the Basic Multilingual Plane, such as an emoji). In a name that
starts with `claude.ai `, a run of `_` becomes one and none stays at either end. So `mcp(claude.ai Gmail)` and
`mcp(claude_ai_Gmail)` are one rule. This is Claude Code's own renaming (checked on 2.1.358), and the one
OpenCode 2.1.3 uses, except that OpenCode has no `claude.ai ` case: a server you name `claude.ai A & B` there is
`claude_ai_A___B`, which `mcp(claude_ai_A___B)` matches and `mcp(claude.ai A & B)` does not.

`*` is the only wildcard and matches any characters, or none, in either name. The forms:

| Canonical | Meaning |
|---|---|
| `mcp(server)` | Whole server (equivalent to `mcp(server/*)`) |
| `mcp(server/tool)` | One specific tool |
| `mcp(server/*)` | All tools on one server |
| `mcp(server/delete_*)` | The tools of one server whose names match |
| `mcp(*/tool)` | A tool name across any server |
| `mcp(*/*)` | All MCP tools |
| `mcp(server/tool(parameter:value))` | The tool's calls with that value; `deny` and `ask` only |

### Per-harness projection

Mars projects canonical `mcp(...)` refs to harness-native permission tokens during native
lowering (Claude agents) and in the **launch bundle** (`tools.rules[].native` is the
contract; `ToolsSpec.mcp` duplicates allowed names for older consumers). Neither field
contains MCP server definitions. Unsupported refs are **omitted** from native output (never
broaden permissions) and recorded as approximate lossiness.

| Canonical example | Claude | OpenCode | Codex | Pi |
|---|---|---|---|---|
| `mcp(server/tool)` | `mcp__server__tool` | `server_tool` | — | — |
| `mcp(server)` / `mcp(server/*)` | `mcp__server__*` | `server_*` | — | — |
| `mcp(server/delete_*)` | `mcp__server__delete_*` (launch only) | `server_delete_*` | — | — |
| `mcp(*/tool)`, `mcp(git*/tool)`, `mcp(git*)`: deny, ask | `mcp__*__tool`, `mcp__git*__tool`, `mcp__git*__*` (launch only) | `*_tool`, `git*_tool`, `git*_*` | — | — |
| `mcp(*/tool)`, `mcp(git*/tool)`, `mcp(git*)`: allow | — (lossy) | — (lossy) | — | — |
| `mcp(*/*)` | deny, ask: `mcp__*`; allow: — (lossy) | `*_*` | — | — |
| `mcp(server/tool(repo:x*))`: deny, ask | `mcp__server__tool(repo:x*)` (launch only) | — (lossy) | — | — |

**Claude** — an agent file's `tools` and `disallowedTools` take one MCP tool or one whole server, and
ignore a `*` in any other place without a message (checked on Claude Code 2.1.358). Mars leaves such a
rule out of the file and reports it as lost. The names marked *launch only* are in the launch bundle, for
`--allowedTools`, `--disallowedTools` and permission settings, which do match them. An allow there needs the
server named in full; Claude ignores `mcp__*` as an allow. An allowlist entry that an unwritten deny
covers is left out too, so the file doesn't open a tool the policy closes.

**A rule on a call's parameter** ([what it matches](agent-profiles.md#deny-an-mcp-call-by-its-parameter)) is
applied by Claude Code 2.1.352 and later, from permission settings, and by Meridian Flow. A backslash in the value is
doubled in Claude's name, which reads `\\` as one. An entry with parentheses in a Claude agent file's
`disallowedTools` removes the whole tool, so Mars leaves the rule out of the file and reports it. No other app can
match a parameter: the rule is `native_status: unknown` with a `note`, and Mars never widens it to the whole tool.
Its `native_tools` is empty, because an `ask` on a parameter must not put the tool on an allowlist; an `ask` whose tool
only `'*': deny` decides has no native name, with `covered_by` set to that rule.

**OpenCode** — it joins server and tool into one name with `_` and matches the pattern against that, so
`git*_tool` also matches `github_other_tool`, and `*_prod_*` matches `github_get_prod_data`. A deny or `ask` is written and may refuse such a tool
as well; the bundle's `note` says so. An allow would open it, so it is not written and is reported.

**Antigravity** — `agy` gives every agent every MCP server and no `tools` entry names one. An `mcp(...)` `allow`, `load` or `defer` writes nothing and loses nothing. A deny or `ask` cannot be applied: it is reported as a lost restriction.

**Codex** — per-tool MCP gating lives in server config (`mcp_servers.enabled_tools`), not
the agent tool list. Tool-list `mcp(...)` refs record lossiness; whole-server enable is
governed by the `mcp/<name>/mcp.toml` server lane (see
[mcp-and-hooks.md](mcp-and-hooks.md#tool-policy-mcp-references-vs-server-definitions)).

**Pi** — Mars writes no per-tool MCP gating; all `mcp(...)` refs are dropped with lossiness (a deny or `ask` is reported).

**Emission surfaces:**

| Surface | MCP behavior |
|---|---|
| Claude agent native | Projected `mcp__…` tokens merged into Claude's `tools:` (allowlist) and `disallowedTools:` (denials) |
| Skill native files | None: a skill carries no tool policy |
| OpenCode agent native | An MCP ref is a `permission` entry (`<server>_<tool>: <effect>`) |
| Antigravity agent native | Nothing is written for MCP; a deny or `ask` is reported as lost |
| Codex / Pi agent native | Tool lists not emitted today → MCP lossiness |
| Launch bundle | `tools.rules[].native` carries permission tokens; legacy `ToolsSpec.mcp` duplicates allowed names. Neither carries server definitions |

## Lossiness Model

Every field lowering is classified as one of four categories:

| Classification | Meaning |
|---|---|
| **exact** | 1:1 native equivalent with identical semantics |
| **approximate** | Closest native equivalent; semantics differ slightly |
| **dropped** | No native equivalent; value is discarded in the native artifact (preserved in `.mars/`) |
| **meridian-only** | Consumed exclusively by Meridian; never lowered to any harness-native format |

A lost restriction that changes what an agent can do is shown by default. Every other lost
field is available under `--verbose`. The exception is a skill's
[`compatibility`](skill-compilation.md#compatibility): no native file gets it, and no command says so.

A plain `mars sync`, `mars upgrade` or `mars add` prints one line for the project (code
`agent-restriction-dropped`) when a target cannot carry a restriction, **for the items whose native
file that run wrote or changed**: a loss is news when the file that lacks the restriction appears,
and a sync that leaves the file as it was says nothing. `mars check`, `mars init` and
`mars build plugin` write no native file in place, so they cover every item, and `--verbose` on
any command lists every item whether it was written or not. The line lists the agents, skills,
targets and kinds lost as separate sets, so it stays true for any mix: each listed item loses at
least one of the listed kinds on at least one of the listed targets. `--verbose` pairs them.

A skill's loss (`model-invocable: false` on a target with no switch for it, so the model can
pick the skill by itself) is in the same line, unless an Agent [keeps the skill loadable there](skill-compilation.md#model-invocable), whether the skill is yours or a dependency's: the
installed file does less than the package says.

```
warning: 17 agents (`architect`, `browser`, `coder` and 14 more) lose what they declare across .codex, .opencode and .pi (shell, tool) that the target does not apply; run `mars sync --verbose` for the rules per item and target
```

The command in the line is the one you ran: `mars check --verbose` for `check` and `init`,
`mars build plugin --verbose` for a plugin build, `mars sync --verbose` otherwise.

What counts:

| Kind | Lost when |
|---|---|
| shell | a `bash` rule the file cannot carry: a scoped `bash(git reset --hard *)` deny, a `bash: ask`, or an allow list that does not grant `bash` (on Codex and Pi; OpenCode's file carries them) |
| tool | any other tool deny, `ask` or allow list the file cannot carry, such as `workflow: deny` or `edit: deny` |
| MCP | an MCP `ask`, or a deny the target does not write |
| project tool rule | a `[settings.tools]` deny the target's agent files cannot carry (see [Project-wide tool rules](mars-toml.md#project-wide-tool-rules)), listed as a `project setting` named `tools.<key>` and counted once per target however many agents lose it; its kind is shell, tool or MCP by the rule |
| network | `network: deny`, `allowlist`, `network-allow`, `network-deny` on Codex, whose file carries no network setting; the project's `default_network` (anything but `allow`), `network-allow` and `network-deny` in `[settings]` once a Codex agent is written, listed as `project setting` |
| skill hooks | a skill's own `hooks`, which Claude runs only while the skill is active; no other target has a hook scoped to a skill |
| text past the body limit | a skill body longer than the target loads: Antigravity reads the first 24,000 bytes |
| permission | a `harness-overrides.<harness>` key that carries permissions and Mars discards: `tools`, `disallowed-tools`, `permission`, `permissions`, `permission-mode`, `sandbox_mode`, `approval_policy`; a scalar OpenCode `permission` |

The kind of a rule follows the rule, not the target: a `bash: ask` is a shell loss on Claude as on
Codex, an `mcp(...)` `ask` an MCP loss. Names past the third are counted (`and 2 more`).

Quiet by default, listed with its reason under `--verbose`:

| Quiet class | Why |
|---|---|
| Launch-time fields: `model-policies`, `sandbox`, `approval`, `mode`, `fanout`, `cross-family`, and the network fields on targets that do not lower them | Meridian applies them at spawn |
| `network: allow` on Codex | A grant, not a restriction |
| A deny of `edit`, `write` or `notebook` on a Codex agent with `sandbox: read-only` | The Codex file carries that sandbox, which already blocks file writes. Mars checks the agent's sandbox; any other sandbox, and every other target (whose files carry none), keep the line |
| `network: allow` or `default_network = "allow"`, a plain grant, `user-invocable: false`, `model-invocable: false`, an OpenCode `permission` entry that Mars's rules for the same tool replace, an MCP grant on Pi, every skill field | Nothing the author withheld is lost, or the field restricts nothing |
| A `harness-overrides` key that is not a known permission key (`name`, `model`, `developer_instructions`, `mode`, an unknown key, …) | Not a known restriction; recorded, shown by `--verbose` |
| A `load` or `defer` rule | The tool is allowed, and its definition loads as usual |
| Approximate mappings | The closest native equivalent; the semantics differ slightly |

`--verbose` (on `sync`, `upgrade`, `check` and `build plugin`) prints one warning per agent and
target for every lossy field, with the field names you wrote, each kind under its own label
(`shell (deny bash(git push *))`, `tools (deny edit)`, `mcp (…)`), and the reason for each quiet one:

```
warning: agent `reviewer`: 1 field approximately mapped for .opencode (effort: effort maps to --variant on subprocess only)
```

`meridian spawn --dry-run` also reports what Meridian itself cannot enforce at launch.

Expected body-guided skill channels are documented mappings and do not emit warnings.

These are non-fatal warnings. The sync continues and the native artifact is still written.

`mars validate` also prints one `info` note about tool rules, which `--strict` leaves alone:

| Code | What it lists |
|---|---|
| `tool-rule-covered` | each allow or ask a stricter rule covers, so it never applies, one line per rule and covering rule naming its agents (see [Project-wide tool rules](mars-toml.md#project-wide-tool-rules)) |

`mars validate` shows no lossy-field summary, but it lists every loss a package declares that never reaches a file (a retired key, a dependency's skipped hook) each time it runs, as it writes nothing for a sync to make news; and `mars validate --strict` turns the warnings it does show into errors; an unknown field (`field.unknown`) is an `Info` and stays one. Lossiness appears in `mars sync`, `mars upgrade`, `mars add`, `mars check`, `mars init` and `mars build plugin`.

## Lossiness Matrix

Compact per-field, per-target classification:

| Field | `.mars/` | Claude | Codex | OpenCode | Pi | Agy |
|---|---|---|---|---|---| --- |
| `name` | preserved, not read: native files carry the filename | exact | exact | exact | exact | exact |
| `description` | preserved | exact | exact | exact | exact | exact |
| `model` | preserved | exact | exact | exact | exact | meridian-only (not written) |
| `harness` | preserved | dropped | dropped | dropped | dropped | dropped |
| `mode` | preserved | dropped | dropped | approximate | approximate | meridian-only |
| `approval` | preserved | dropped | exact | dropped | dropped | meridian-only |
| `sandbox` | preserved | dropped | exact | dropped | dropped | meridian-only |
| `network` | preserved | meridian-only | dropped | meridian-only | meridian-only | meridian-only |
| `network-allow`, `network-deny` | preserved | meridian-only | dropped | meridian-only | meridian-only | meridian-only |
| `model-invocable`, `user-invocable` | preserved | dropped when `false` | dropped when `false` | dropped when `false` | dropped when `false` | dropped when `false` |
| `tools` allowlist and denials | preserved | exact for an allowlist and whole-tool denies (incl. projected MCP); scoped denies dropped | dropped | exact (`permission` map) | dropped | exact allowlist; denials dropped |
| `tools` `ask` rules | preserved | dropped | dropped | exact (`permission` map) | dropped | dropped |
| `mcp(...)` in `tools` | preserved | exact (projected into tool lists) | approximate | approximate | approximate | allow exact (nothing to write); deny and `ask` dropped |
| `effort` | preserved | exact (moved to a level the model takes, with a warning) | exact (same) | approximate | approximate | meridian-only (not written) |
| `skills.load` | preserved | exact for subagents; approximate for `--agent` | approximate | approximate | approximate | exact (text in the body) |
| `skills.available` | preserved | approximate | approximate | approximate | approximate | approximate |
| `model-policies` | preserved | meridian-only | meridian-only | meridian-only | meridian-only | meridian-only |
| `cross-family` | preserved | meridian-only | meridian-only | meridian-only | meridian-only | meridian-only |
| `standing-context` | preserved | not written, no note | not written, no note | not written, no note | not written, no note | not written, no note |
| `harness-overrides.<target>` | preserved | extra keys | extra keys | extra keys | extra keys | extra keys |
| body | preserved | exact | approximate | exact | exact | exact |

## Stale Artifact Cleanup

When an agent is removed from a source package and mars removes it from `.mars/agents/`, mars also removes the corresponding native artifacts from all harness directories (`.claude/agents/`, `.codex/agents/`, etc.) for both `.md` and `.toml` filename shapes.

A native file that cannot be deleted is an `output-remove-failed` error: the sync finishes the rest, exits 3, and the next one retries it.

## Dry Run

`mars sync --diff` lists each native agent file a sync would write or remove, with the lossiness warnings and validation errors that sync would print, and writes nothing. It is the way to see what a change to `[settings.native_agents]` does before you make it:

```text
$ mars sync --diff
  + .claude/agents/reviewer.md (native agent)

  would emit   1 native agents
```
