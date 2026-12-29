# Agent Profile Reference

An agent profile is a markdown file with a YAML frontmatter block. The frontmatter declares identity, routing and runtime policy. The markdown body becomes the agent's system prompt.

This page describes each field. The format's contract (what schema 1 promises, the retired keys, the value tables) is [Schema v1](schema-v1.md). Keys Mars no longer reads are listed in [Retired keys](retired-keys.md).

```yaml
---
name: coder
description: Implementation agent for code changes
harness: claude
mode: subagent
approval: auto
sandbox: workspace-write
network: allowlist
network-allow: [github.com, "*.github.com"]
effort: high
skills:
  load: [dev-principles, shared-workspace]
  available: [diagnose]
tools:
  bash: allow
  write: allow
  edit: allow
  read: allow
  agent: deny
  "bash(git revert *)": deny
harness-overrides:
  codex:
    model_reasoning_summary: concise
models:
  - opus
  - {model: sol, effort: high, when: Default choice for implementation}
  - {model: fable, no-fallback: true, when: Rare full step-back review}
---

# Coder

You turn approved blueprints into working code. Focus on correctness, then clarity.
Commit after each passing step.
```

## File Location

| Context | Path |
|---|---|
| Source package | `agents/<name>.md` |
| Project-local | `.mars-src/agents/<name>.md` |

The filename without `.md` is the agent's name everywhere: `agents/coder.md` is `coder` in every `mars` command, in `[agents.coder]`, in other agents' `subagents`, in `meridian spawn`, and in each harness, whose native file is named `coder` and says `name: coder` inside. To give an installed agent another name, use [`rename`](mars-toml.md#renaming).

## File Format

```
---
name: coder
description: Implementation agent for code changes
model: gpt55
harness: claude
skills: [dev-principles, shared-workspace]
tools:
  bash: allow
  write: allow
  edit: allow
---

# Coder

You turn approved plans into working code. Focus on correctness, then clarity.
```

The frontmatter is the block between a first line that is exactly `---` and the next line that is exactly `---`. A file whose first line is something else has no frontmatter: it is all body, no profile field is set, and under schema 1 that is an error (`frontmatter.missing`). A fence that opens and never closes is an error. The other file rules are in [Schema v1](schema-v1.md#file-rules).

---

## Fields

### `name`

| | |
|---|---|
| Type | string |
| Required | no |
| Default | the filename |

Has no effect in Mars: the [filename](#file-location) names the agent. Write the same name, or leave it out. Claude reads `name` when it loads the file without Mars, so keeping it lets one file work both ways. `mars check` warns (`definition.name-mismatch`) when it differs from the filename.

Before Mars 0.54.0, `name` named the native files: `agents/foo.md` with `name: coder` was `foo` to Meridian and `coder` in Claude, and two agents with one `name` overwrote each other's file. The first sync after upgrading removes `.claude/agents/coder.md` and writes `.claude/agents/foo.md`, in every harness. A native file you edited by hand stays, no longer managed: delete it once you have moved the edit. If you want the agent to stay `coder`, rename the package's file, or write `rename = { foo = "coder" }` on the dependency. An `[agents.coder]` table or a `fanout` entry that used the old name no longer applies to `foo`; if another agent's file is `coder.md`, it applies to that one instead. Each sync warns (`config-agent-not-filename`) and names both agents. Write `foo` in the config; the warning stops when no other agent's `name` is `coder`, so correct the `name` in the file too, or `mars rename` that agent if it comes from a package.

```yaml
name: coder
```

---

### `description`

| | |
|---|---|
| Type | string |
| Required | no |
| Default | none |

One-line summary of the agent's purpose. Shown in `mars list` and passed through to harness-native artifacts.

```yaml
description: Implementation agent for code changes
```

---

### `models`

| | |
|---|---|
| Type | list of entries |
| Required | no |
| Default | none (harness default) |

The agent's ordered list of models. The first entry is the default. Each later entry is a **backup**, tried in order when the entries before it cannot run, or, with `no-fallback: true`, an **on-request** choice that only a caller's `-m` runs.

An entry is a model name (an alias, else a model ID, as `-m` takes it) or a mapping with `model` and any of `when`, `no-fallback`, `append-instructions` (or `append_instructions`), `effort`, `sandbox`, `approval` and `network`. The settings apply when that model runs; `when` is a one-line guide for whoever picks a model (`mars models prompting NAME` prints it), and `append-instructions` is appended to the prompt after any alias and agent `append-instructions` (requires Mars `>=0.52.0`). At the top of the frontmatter `append-instructions` does nothing: text for every model goes in the profile's body.

```yaml
models:
  - opus
  - {model: sol, effort: high, when: "Proving invariants, brute-forcing edge cases"}
  - {model: fable, no-fallback: true, when: "Rare full step-back review"}
```

A profile that sets `models` sets no `model`, and its `model-policies` holds only glob rules. Config layers change the list with their own `models`; see [`[agents.<name>]`](mars-toml.md#agentsname-overlay). A package that uses `models` sets `requires-mars` to `>=0.42.0`; `mars check` says so.

`mars check` reports as errors: `model` or a concrete `model-policies` rule beside `models`, an empty `models`, a model listed twice, `no-fallback` on the first entry, and `...` (which stands for the list of the layer below; a profile has none). It warns when a `when` sits on a glob rule (only entries are shown) and when an agent that pins `harness:` lists an alias that pins another harness.

---

### `cross-family`

| | |
|---|---|
| Type | string or list of strings |
| Required | no |
| Allowed values | `lab` (unknown categories warn once and are ignored) |
| Default | `[]` (off) |

Asks Mars to skip the agent's default model when the spawning session's model matches it in the listed respect, and run the first eligible backup that differs instead. Use this on reviewers or second-opinion agents so a session does not review its own work on the same lab's models.

```yaml
models: [opus, neon, astra, sol]
cross-family: lab          # shorthand for cross-family: [lab]
```

With `lab`, Mars compares the lab that made the spawner's model (passed via `--spawner-model`) against each list entry's resolved model ID, using models.dev's `canonical_model_id`, or for a model models.dev names no lab for, the lab of the models named like it. A lab Mars knows only from the ID's prefix (`acme/thing`) counts as unknown. When the default is from the same lab as the spawner, Mars picks the first runnable backup from another lab. On-request entries (`no-fallback: true`) are never chosen, an explicit `-m` always wins, and if no backup from another lab can run, the default runs.

An `[agents.<name>]` overlay in `mars.toml`, `mars.local.toml`, or `~/.mars/config.toml` replaces the list for that agent, and `[settings] cross-family` in any of them replaces it for every agent; set `cross-family = []` to turn it off ([Turn it off for every agent](choosing-models.md#turn-it-off-for-every-agent)). Unknown categories keep the profile loadable so a package written for a newer Mars still installs.

---

### `model`

| | |
|---|---|
| Type | string |
| Required | no |
| Default | none (harness default) |

The older spelling of the first entry of `models`: model alias or concrete model ID. Aliases defined in `[models]` in `mars.toml` are resolved per-target during compilation. If omitted, the harness uses its default model.

```yaml
model: gpt55                # an alias
# model: claude-opus-4-6    # or a concrete model ID
```

Mars reads `model` with the concrete [`model-policies`](#model-policies) rules as the same list: `model` is the first entry (the default) and each rule that is not a glob is a following entry, in order. A rule that names the default again is that entry's settings, not a second entry. A profile with rules and no `model` has no default: the harness picks, and the rules are settings and backups.

---

### `harness`

| | |
|---|---|
| Type | string |
| Required | no |
| Allowed values | `claude`, `codex`, `opencode`, `pi`, `agy` (case-insensitive) |
| Default | none (universal agent) |

Routing and model-selection hint. Native emission is controlled separately by
`[settings.native_agents]`. When `every_agent = true` (the default outside Meridian), every canonical
agent is lowered to every selected target harness, whether or not
`harness:` is set; a nonmatching model field is omitted from that native artifact.
When `every_agent = false` (the default under `MERIDIAN_MANAGED=1`), agents stay canonical-only unless
`[settings.native_agents].harnesses` lists a harness and the agent routes there. An unknown harness name is an error.

```yaml
harness: claude
```

See [agent-compilation.md](agent-compilation.md) for what each harness target produces.

---

### `mode`

| | |
|---|---|
| Type | string |
| Required | no |
| Allowed values | `primary`, `subagent` |
| Default | none |

Execution mode hint. `primary` agents are launched interactively (full TUI, session-level approval). `subagent` agents are spawned programmatically by orchestrators. Some harnesses use this to select default approval behavior.

```yaml
mode: subagent
```

---

### `model-invocable` and `user-invocable`

| | |
|---|---|
| Type | boolean |
| Required | no |
| Default | `true` |

Who can invoke the agent. `model-invocable: false` keeps another model from choosing the agent by itself; `user-invocable: false` keeps the user from invoking it directly (a slash command or picker). Only the hyphenated spellings exist: `model_invocable` and `user_invocable` are `field.retired` warnings: validation passes, they have no effect, and the agent stays invocable. See [Retired keys](retired-keys.md#agent-underscore-spellings). A value must be `true` or `false`; `yes` and `no` are errors.

No native agent file carries either key: an explicit `false` is reported as dropped lossiness. The consumer's `[agents.<name>]` overlay can set both; see [mars.toml](mars-toml.md#agentsname-overlay).

```yaml
model-invocable: false
```

---

### `standing-context`

| | |
|---|---|
| Type | boolean |
| Required | no |
| Default | `true` |

Whether the Meridian hosts (the `meridian` CLI and Meridian Flow) give the agent the project's standing orders and instructions and the current work's name, goal and status. With `false`, the agent gets its brief and none of that. Set it to `false` for an agent that must judge something knowing only what its brief says, such as a simulated reader or a cold reader of a draft, where the work's goal would tell it what to find. A value must be `true` or `false`.

`false` does not reach what the harness loads by itself: Claude Code, Codex and the others still read the repository's own `AGENTS.md` or `CLAUDE.md`.

The key stays in the installed profile under `.mars/agents/`, where the Meridian hosts read it. No native agent file or built plugin carries it, and nothing reports it as lost: nothing outside the Meridian hosts adds this context, so those files lose nothing. An `[agents.<name>]` overlay does not set it.

```yaml
standing-context: false
```

---

### `approval`

| | |
|---|---|
| Type | string |
| Required | no |
| Allowed values | `default`, `auto`, `confirm`, `never` |
| Default | none (unset; harness decides) |

Permission approval policy for tool calls.

| Value | Behavior |
|---|---|
| `default` | Explicitly requests harness-default approval behavior |
| `auto` | Auto-approve safe operations (edits, reads); prompt for destructive ops |
| `confirm` | Prompt before every tool call |
| `never` | Never prompt: tool calls run without approval |

Omitting `approval` leaves it unset. `default` is an accepted explicit value, but it is not the same as an omitted field in the parsed profile.

`yolo`, the earlier spelling of `never`, is not a value: it is an error. Write `never`.

```yaml
approval: auto
```

---

### `sandbox`

| | |
|---|---|
| Type | string |
| Required | no |
| Allowed values | `default`, `read-only`, `workspace-write`, `danger-full-access` |
| Default | none (unset; harness decides) |

Filesystem access restriction level. Primarily meaningful for Codex. Other harnesses may drop this field — see [agent-compilation.md](agent-compilation.md).

| Value | Behavior |
|---|---|
| `default` | Explicitly requests harness-default sandbox behavior |
| `read-only` | Read filesystem; no writes |
| `workspace-write` | Write within the project workspace |
| `danger-full-access` | Full filesystem access |

Omitting `sandbox` leaves it unset. `default` is an accepted explicit value, but it is not the same as an omitted field in the parsed profile.

```yaml
sandbox: workspace-write
```

---

### `network`

| | |
|---|---|
| Type | string |
| Required | no |
| Allowed values | `allow`, `deny`, `allowlist` |
| Default | none (unset; Meridian follows the resolved sandbox) |

Controls whether the agent's shell commands may open connections, including the
public internet, host services, and local sockets. It does not control built-in
web tools; grant or deny those with `tools: web`.

| Value | Behavior |
|---|---|
| `allow` | Allow shell commands to open connections |
| `deny` | Deny shell commands from opening connections |
| `allowlist` | Allow only `network-allow` hosts, minus `network-deny` hosts |

Mars carries an omitted mode as `null` in the launch bundle; it does not choose a network
default unless `[settings] default-network` (project, local, or user config) supplies one.
Meridian resolves a remaining unset mode from the sandbox. There is no explicit `default`
value. Harness projection reports enforcement limits.

At launch, the mode resolves through the same chain as `effort`, `sandbox` and `approval`
([Schema v1](schema-v1.md#model-policies)), with `[settings] default-network` and the user
config's default between the settings model policies and the end of the chain.

```yaml
network: allowlist
network-allow: [github.com, "*.github.com", "**.pypi.org"]
network-deny: [uploads.example]
```

`network-allow` and `network-deny` are permission sets. Plain lists add across user,
project, local, profile, overlay, and CLI surfaces. `{replace: [...]}` clears lower entries
([how lists combine](mars-toml.md#adding-to-or-replacing-a-permission-list));
a package profile may replace its allow set but may not replace its deny set. Each entry is
an exact host, an IP address, `*.x` (subdomains only), or `**.x` (apex plus subdomains).
Wildcards require at least two DNS labels. Mars lowercases hosts, removes a trailing dot,
canonicalizes IPv4-mapped IPv6 to IPv4, deduplicates, and sorts them. It rejects URLs, schemes,
ports, paths, numeric or `0x`-style terminal DNS labels, empty strings, and a bare `*`;
internationalized names must use punycode. A malformed value or host is an error
(`field.value`), and the underscore spellings `network_allow` and `network_deny` are retired keys: a `field.retired` warning, and what they listed is not applied. Write `network-allow` and `network-deny`. An empty `allowlist` fails closed to `deny` with a
warning in the launch bundle.

A natively run Codex agent keeps Codex's own network default: Mars reports `network` as dropped
for Codex and as meridian-only for the other harnesses ([agent compilation](agent-compilation.md)).
Do not set `sandbox_workspace_write.network_access` under `harness-overrides.codex` to grant
network: it bypasses the policy the launch bundle carries.

---

### `effort`

| | |
|---|---|
| Type | string |
| Required | no |
| Allowed values | `auto` (or YAML `null`), `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max` (case-insensitive) |
| Default | none (the harness's default, then the model's) |

Reasoning effort. `none` means reasoning off and is different from leaving the key out; `auto` or `null` sends no effort. Mars lowers the level to each harness's own control (`--effort` for Claude, `model_reasoning_effort` for Codex) after moving it to a level the model and harness both take, and warns when it moves: `none` on Claude, which has no off value, becomes `low`. The per-harness levels are in [Schema v1](schema-v1.md#effort). A value other than the original six needs `requires-mars >= 0.35.0`.

```yaml
effort: high
```

---

### `skills`

| | |
|---|---|
| Type | string[] or `{ load: string[], available: string[] }` |
| Required | no |
| Default | empty |

Skills this agent gets. A flat list means every skill is loaded. The mapping form separates:

- `load`: the [launch bundle](../cli/commands.md#mars-build-launch-bundle) carries the skill's full body in `skills.loaded`, and Meridian composes it into the agent's system prompt.
- `available`: the bundle lists the skill in `skills.available` (name, type, description).
  Meridian includes the name and description in its composed available-skill inventory;
  the harness's own skill mechanism performs the eventual load.

A name in both lists counts as loaded. `--skill` on `mars build launch-bundle` adds to `load`. Neither list is filtered by the skill's `model-invocable`. To give a skill to some agents only, set `model-invocable: false` on it and list it here, under `load` or `available`; Mars keeps it loadable in the harness folders where a listing agent needs it. See [`model-invocable`](skill-compilation.md#model-invocable) for a worked example.

A skill can name companions of its own. The ones a loaded skill names join these lists, so list only
what the agent itself needs; `mars agents show` prints the result. See
[`skills` and `subagents` in a skill](skill-compilation.md#skills-and-subagents).

Skill files are read from the `skills/` directory in the agent's resolved package tree. Mars installs the skills an agent names, and the ones those name, during sync.

```yaml
skills: [dev-principles, shared-workspace]
```

```yaml
skills:
  load: [dev-principles, solo-dev]
  available: [diagnose]
```

Harness-native agent compilation preserves this split. Claude puts only `load` in
their native `skills:` preload field; available-only entries become an end-of-body `/name`
instruction.
Codex, OpenCode and Pi have no per-agent preload field, so both channels become body guidance
without inlining skill text. The Agy file holds the full text of each `load` skill the project
supplies, as of the last `mars sync`, and names the `available` ones. Claude also repeats `load` as guidance because `claude --agent`
does not honor the subagent-only `skills:` preload. Body guidance preserves references but is an
approximation because the harness might not act on prose; as the designed target representation,
it does not produce a lossiness warning. See
[Agent Compilation](agent-compilation.md#skill-references-in-native-agents).

---

### `subagents`

| | |
|---|---|
| Type | string[] |
| Required | no |
| Default | empty |

The agents this one is offered when it hands off work. A list also lets a subagent start agents, and one with no list can't start any. It is not a limit on which: an agent that may start agents can start any installed one by name. A consumer can change the list with [`subagents` in an overlay](mars-toml.md#subagents-in-an-overlay). A skill the agent loads can add its own [`subagents`](skill-compilation.md#skills-and-subagents). Mars puts the result in `mars agents show` and the launch bundle, and Meridian decides from it.

No harness's agent file has a field for it, so a harness started by hand doesn't read it.

```yaml
subagents: [explorer, reviewer, coder]
```

---

### `tools`

| | |
|---|---|
| Type | mapping (`tool-name: allow\|load\|defer\|deny\|ask`) |
| Required | no |
| Default | empty (harness default tool set) |

Tool policy for the agent, written as rules: a capability, an optional scope, and an action
(`allow`, `load`, `defer`, `deny` or `ask`). Capability names are Mars's snake_case vocabulary
([the capability table](schema-v1.md#tool-capabilities)); a scope goes in parentheses,
`tool(pattern)`. Mars maps each capability to the harness's real tool names while it builds the
launch bundle and lowers agent files; the author never writes a harness spelling.

`tools` is a map. A rule states a grant or a denial and leaves everything else to the harness.
Add `'*': deny` to make the map an allowlist: only the capabilities it allows remain. A
scoped allow (`bash(rg *)`) only pre-approves the calls it matches and restricts nothing.

**Precedence.** Of the rules that match a call, the strictest wins on every harness: `deny`,
then `ask`, then `defer`, then `load`, then `allow`. How narrow a key is never matters, and neither does the order of
the map. `'*'` is not one of the competing rules: it decides only the calls no other rule
matches. Rules from [`[package.tools]`](mars-toml.md#package-tool-rules-packagetools) and
[`[settings.tools]`](mars-toml.md#project-wide-tool-rules) join the map and follow the same
precedence.

What to write for each case (a scoped deny, an allowlist, a shell limited to some commands, an exception inside a deny) is the table in [Changing an agent for your project](../agent-settings.md#what-to-write).

An `allow`, `load`, `defer` or `ask` that a stricter rule covers stays in the agent's rules, and `mars validate`
names the pair (`tool-rule-covered`), so a rule that can never apply is visible.

A list (`tools: [read, grep]`) and the scalar spellings (`tools: allow`, `tools: Read, Grep`) are
errors in schema 1. `disallowed-tools` is a `field.retired` **warning**: validation passes and the
deny it listed is **not applied**, so the tool stays allowed ([Retired keys](retired-keys.md#agent-deny-lists)). A denial is `tools: {agent: deny}`.
`tools: {replace: [...]}` is an error as well: replacement tables belong to the consumer's
`[agents.<name>.tools]` overlay, and a profile has no lower package policy to replace. See
[Adding to or replacing a permission list](mars-toml.md#adding-to-or-replacing-a-permission-list).

#### When a definition loads: `allow`, `load` and `defer`

All three let the agent use the tool. They differ in whether the tool's definition (its description
and parameters) is sent with every request, or left out until the agent asks for it:

| Action | Definition sent up front | Use it for |
|---|---|---|
| `allow` | the app decides | most tools |
| `load` | yes; if the app hits a size limit it leaves the definition out and says so | a tool the agent uses nearly every time, where asking for it first costs a step |
| `defer` | no | a tool the agent needs now and then, so its definition doesn't take up space in every request |

An agent that files issues all day, and looks things up on the web now and then:

```yaml
tools:
  read: load
  web: defer
  mcp(github): allow                  # the app decides for the rest of the server
  mcp(github/create_issue): load      # this one is always there
  mcp(pubmed): defer                  # a whole server, only when asked for
  agent: deny
```

`defer` is stricter than `load`, so a `load` inside a `defer` on the same server has no effect:
`mcp(github): defer` with `mcp(github/create_issue): load` defers every GitHub tool, and `mars
validate` names the pair. Write `mcp(github): allow` with the `load`, as above.

To defer everything but a few tools, use `'*'`, which applies only to tools no other rule names:

```yaml
tools:
  "*": defer      # everything not listed: available, not sent up front
  read: load
  edit: load
  agent: deny
```

`'*': defer` and `'*': load` are not allowlists: every tool stays available. A definition loads whole, so
`load` and `defer` take a whole tool, an MCP server or an MCP tool; with a pattern
(`bash(git push *): defer`, `skill(review): load`) they are errors.

Only Meridian Flow is given `load` and `defer`. For Claude Code, Codex, OpenCode, Pi and Agy, Mars writes
both as `allow`, so the agent has the same tools there and loads them as that app always does;
`--verbose` lists them. A package that uses `load`, or `defer` on an MCP key, sets `requires-mars` to
`>=0.56.8`; `defer` on any other tool needs `>=0.56.1`. `mars check` says so.

#### `ask`, scopes and tool names

`ask` asks before the call. Native agent files (`.claude/agents/`) have no field for it; Mars
reports it as dropped lossiness, and Meridian enforces it from the launch bundle. An allowlist
whose every entry names no tool on a harness (`tools: NotebookRead` from a Claude plugin, a
retired name) still restricts: the native file gets `tools: []`, which gives the agent no
tools, as the source file did in Claude.

A scope written with the legacy prefix suffix, `bash(git revert:*)`, is normalized to
`bash(git revert *)`, the one spelling every harness reads.

```yaml
tools:                                   # grants and denials
  bash: allow
  "bash(meridian spawn *)": allow
  "bash(git push *)": ask
  agent: deny
  edit: deny
  "bash(git status *)": allow           # scoped pattern
  mcp(context7): allow                   # MCP grants — see below
  mcp(plugin_demo/query-docs): allow
  ls: allow
```

```yaml
tools:                                   # explicit allowlist
  "*": deny
  "bash(rg *)": allow
```

Readable aliases and native spellings (`Bash`, `shell`, `exec_command`, `AskUserQuestion`,
`websearch`) resolve to the same capability. A name Mars does not recognize is kept and
reported as `unknown` in the launch bundle; Mars never guesses a native spelling for it.
`ls` and `work` are capabilities too: `ls` lists one folder (OpenCode, Pi and Meridian Flow have
a tool for it), and `work` is Meridian Flow's work tool.

**MCP grants** — inline `mcp(...)` entries in `tools` gate MCP server/tool access. Names are case-sensitive. `*` is the only wildcard: it matches any characters, or none, anywhere in either name.

| Form | Meaning |
|---|---|
| `mcp(server)` | Whole server (shorthand for `mcp(server/*)`) |
| `mcp(server/tool)` | One specific tool |
| `mcp(server/*)` | All tools on one server |
| `mcp(server/delete_*)` | The tools of one server whose names start with `delete_` |
| `mcp(*/tool)` | A tool name across any server |
| `mcp(*/*)` | All MCP tools |
| `mcp(server/tool(parameter:value))` | That tool's calls with that value: `deny` and `ask` only, [below](#deny-an-mcp-call-by-its-parameter) |

```yaml
tools:
  mcp(context7): allow
  mcp(memory-bank/store): allow
  mcp(github/delete_repo): deny
```

Write a name with `_` for every character that is not a letter, a digit, `_` or `-`, as Claude Code
shows it: the claude.ai connector `claude.ai Gmail` is `mcp(claude_ai_Gmail)`, and the server `context7` of the
Claude plugin `context7` is `mcp(plugin_context7_context7)`. Mars turns the real name into that form too, so
`mcp(claude.ai Gmail)` is the same rule. In a tool's name, write a `/` or a parenthesis as `_` yourself:
the tool `repo/delete` is `mcp(github/repo_delete)`.

To give an agent a server without its destructive tools, allow the server and deny them by name:

```yaml
tools:
  mcp(github): allow
  mcp(github/delete_*): deny      # delete_repo, delete_file, and any the server adds later
  mcp(github/*_secret): ask       # get_secret, create_secret
```

The strictest rule wins, so the deny holds beside the allow, and a tool the server gains later is
covered too. A list of names would miss it.

A pattern doesn't reach every app's own agent file:

- **Claude Code** ignores part of a name in `.claude/agents/`, so Mars leaves the rule out and `mars
  sync` warns. A launch through Meridian passes it as a permission flag, which Claude does apply.
  To restrict the agent file itself, name each tool (`mcp(github/delete_repo): deny`) or deny the
  server.
- **OpenCode** gets the pattern (`github_delete_*`).
- **Codex, Pi and Antigravity** hold no `mcp(...)` rule in their agent files, with or without a `*`.

Name the server in full in an `allow`. Claude and OpenCode don't take `mcp(git*): allow` or
`mcp(git*/search): allow`, and Mars reports them as not carried; a `deny` or `ask` may use `*` in the server name.

A package that denies or asks by part of a name sets `requires-mars` to `>=0.56.11`, because an older
Mars reads the `*` as an ordinary character. One whose `deny` or `ask` has a character Mars turns into `_`
(`mcp(claude.ai Gmail)`) needs `>=0.56.13`; the `_` form works in every version.

#### Deny an MCP call by its parameter

To let an agent use a tool but not on certain values, allow the tool and deny (or `ask` about) the calls
that have them:

```yaml
tools:
  mcp(github): allow
  "mcp(github/create_pull_request(repo:acme-private*))": deny
  "mcp(github/merge_pull_request(repo:acme*))": ask
```

The agent can open a pull request anywhere except in repositories whose name starts with `acme-private`, and
merging into an `acme` repository asks first. Every other call is decided as if the rule weren't there, so a
parameter rule only tightens: it never makes a tool available. Under `"*": deny` with no rule that allows
the tool, an `ask` on its parameter does nothing.

**Before you rely on one:**

- **It matches only when the call gives the parameter.** If the tool falls back to a default repository when
  `repo` is left out, the deny doesn't stop that call. For a hard limit, deny the whole tool.
- **Check the parameter's name against the tool's inputs** (`/mcp` in Claude Code lists them). Mars can't know them,
  so nothing reports a misspelled one: the rule just never matches.
- **Only Meridian Flow and Claude Code 2.1.352 or later launched by Meridian apply it.** Claude Code reading only
  `.claude/agents/`, Codex, OpenCode, Pi and Antigravity do not: `mars sync` warns, and the calls go through. To
  hold it there, deny the whole tool: `mcp(github/create_pull_request): deny`.
- **It guards against mistakes, not against an agent set on getting around it.** Another tool, or `bash` with `gh`, can
  reach the same place.

How a value is compared, the same in both apps:

- `*` matches any characters, line breaks included. Without one the whole value must match. A backslash is an
  ordinary character, and the value may hold `:`, `/` and parentheses.
- Letter case is ignored in the parameter's name and in the value, and so are spaces around the value.
- `(repo:*)` matches any call that gives `repo`, an empty one included. `null` counts as not given.
- For a list, one matching element is enough. An object, or a list that holds one, always matches.
- Numbers are compared as JavaScript writes them: `1.0` is `1`.
- The parameter is a direct field of the call's input, not one inside an object. Its name has only letters, digits,
  `_`, `-` and `.`.

Name one server and one tool in full: `mcp(github/create_*(repo:x))` is an error, because Claude Code accepts such a
rule and never applies it. So is `allow`, `load` or `defer`. One rule holds one parameter: `(a:1, b:2)` is parameter
`a` with the value `1, b:2`, so write two rules to refuse either.

Quote the key. In YAML it also works bare unless it holds `: ` or ` #`; in `mars.toml` a key with parentheses is always
quoted (`"mcp(github/merge_pull_request(repo:acme*))" = "ask"`). A package with such a rule sets `requires-mars` to
`>=0.56.13`.

The earlier `mcp-tools:` / `mcp_tools` frontmatter field was **removed**: write the same
grants as `mcp(server): allow` entries in `tools`. Per-harness projection and lossiness are
documented in [agent-compilation.md](agent-compilation.md#mcp-tool-policy-references).
These entries govern tool permissions, not server registration. Server definitions come
from package `mcp/<name>/mcp.toml` files and are installed by `mars sync`.

---

### `harness-overrides`

Per-harness target-native passthrough table. Mars writes each harness's block into that harness's native file, and passes the block matching the resolved harness to the launch bundle's `execution_policy.native_config`. Nested keys are target-native: Mars validates only that the block is a mapping of serializable values.

Top-level Mars fields remain the semantic controls for routing, prompt assembly, tool policy, skills, and execution policy. A key inside `harness-overrides.<harness>` does not replace a field Mars lowers itself; it is dropped, and [the sync reports it](agent-compilation.md#harness-override-passthrough) when the key can carry a restriction; `mars sync --verbose` shows every dropped key.

```yaml
harness-overrides:
  claude:
    color: red                # written to .claude/agents/<name>.md only
  codex:
    model_reasoning_summary: concise   # a Codex config key, carried as written
  meridian-flow:
    permission: read          # Meridian Flow's own keys; reserved namespace
  meridian-cli:
    resident-rearm-budget: 3  # the Meridian CLI's own keys; reserved namespace
```

The block also reaches the launch bundle as `execution_policy.native_config`; the launcher decides how to apply it. For Meridian, Codex applies it as `-c` overrides.

A Claude plugin's Claude-only keys (`color`, `maxTurns`, `permissionMode`, `memory`, `background`, `isolation`, `initialPrompt`, `hooks`) arrive here: importing the plugin moves them, unchanged and in file order, to `harness-overrides.claude`, so `.claude/` keeps them and no other harness sees them.

Use top-level fields for Mars semantics. Use `harness-overrides` for harness-specific config Mars should carry without interpreting. `meridian-flow` and `meridian-cli` are reserved consumer namespaces, not harnesses: Mars keeps them, never interprets their keys, and routing never selects them. Any other unknown name is a warning, and its block is kept. See [Schema v1](schema-v1.md#harness-overrides-and-the-consumer-namespaces).

---

### `model-policies`

Per-model settings, and, in a profile that has no `models`, declared backups and a per-model guide. Each rule has a `match` (exactly one of `alias`, `model`, `model-glob`), an optional `override` of `effort`, `sandbox`, `approval`, `network`, and `append-instructions` (or `append_instructions`, requiring Mars `>=0.52.0`), an optional `when`, and an optional `no-fallback`. In a profile with `models`, write entries there; `model-policies` keeps glob rules.

```yaml
model-policies:
  - match:
      alias: opus
    override:
      effort: high
      sandbox: workspace-write
    when: Architecture review that crosses module boundaries
  - match:
      model: gpt-5.5
    override:
      effort: medium
  - match:
      model-glob: "gpt-5*"
    no-fallback: true
```

Each setting comes from the highest matching source that sets it: within a layer, the model's `models` entry first, then every matching rule in order, so a bare entry or an earlier rule that leaves a setting unset passes it on. The rule's `override` outranks the profile's top-level `effort`, `sandbox` and `approval`. The full precedence, the consumer overlay and settings layers, and `when` are in [Schema v1](schema-v1.md#model-policies). Any `override` key but `effort`, `sandbox`, `approval`, `network` and `append-instructions` (`append_instructions`) is an error, and the host sets `network-allow` and `network-deny` are not valid there.

**Declared backups.** One function builds the agent's list : the launch bundle, native agent emission, plugin builds, `mars agents` and `mars models prompting` all read it. For an implicit model choice, launch tries the default, then each backup in list order. In the older spelling, the backups are the concrete rules in declaration order. `no-fallback: true` excludes only that entry from the backups; it cannot stop later entries or prevent using the model as default or explicitly. Flagged entries still supply settings when they match the chosen model. Explicit model requests (`-m`) do not use backups.

A glob is never an entry, and an entry repeated in the list is one entry. Distinct aliases are not merged because they resolve to the same model. A rule with no `override` is a candidate-only entry, and a concrete rule whose `override` only sets `append-instructions` is a backup too: give it `no-fallback: true` to add the text without the backup.

These rules describe automatic fallback, not equivalent explicit overrides:
`--model TOKEN` resolves an alias named `TOKEN` before treating it as a model ID. A model ID
takes the settings written for its alias ([Schema v1](schema-v1.md#model-policies)).

**Guide.** `mars models prompting NAME` lists each entry that has a `when`, in list order, ahead of the model alias's own `prompting` text. `mars agents show NAME` lists the whole list with each entry's role (`default`, `backup` or `on-request`), where it would run now and why an entry can't; see [what an agent runs on](../cli/json-output.md#what-an-agent-runs-on).

The list is preserved in `.mars/` but not emitted as a harness-native field. A plugin build (`mars build plugin`) walks the same list to pick each tree's model when the default doesn't run on that harness; see [Fallback models](../publishing.md#fallback-models).

A native copy follows the list. When `every_agent = false` (the default under Meridian), a `mode: primary` agent and an agent in `[settings.meridian.fanout]` get none, and any other agent gets a copy for a harness in `[settings.native_agents].harnesses` only when the model `meridian spawn` would run for it, the first of its list that routes, runs on that harness, and the copy has that model. When `every_agent = true` (the default outside Meridian), Mars writes a file for each selected harness, with the first entry of the list that harness can run. Launch fallback filtering does not otherwise change native emission or reconciliation.

Mars parses the `match`/`override` structure when it reads the profile and reports a malformed
shape as an error; `mars check` also warns when a rule's `alias` is not a defined alias.

---

## Validation

Mars reads every profile with the schema reader and reports diagnostics, each with a code and the key path:

| Condition | Severity |
|---|---|
| A list-form `tools`, an invalid value (`effort: ultra`, `approval: yolo`), malformed `model-policies` or `models`, `model` or a concrete rule beside `models`, a duplicate or `...` entry in `models`, `no-fallback` on its first entry, an unclosed or non-mapping frontmatter, a duplicate key | Error |
| An unknown harness name in `harness:` | Error |
| A `when` on a glob rule; an alias in `models` that pins a harness other than the agent's `harness:` | Warning |
| An unknown top-level field | Info — the field stays in the file but reaches no native file; put harness-specific keys under `harness-overrides.<harness>` |
| An unknown name in `harness-overrides` (other than `meridian-flow` and `meridian-cli`) | Warning — the block is preserved |

Errors fail `mars sync`, `mars check` and `mars validate` for the package that carries them, before any content is written. `mars check` exits 1 when it finds errors; `mars sync` exits 2. A package without `schema = 1` is refused whole. A retired key (`disallowed-tools`, `fanout`, ...) is a warning that links to [Retired keys](retired-keys.md).

---

## Examples

### Minimal profile

```yaml
---
name: planner
---

# Planner

You produce structured plans from requirements.
```

### Universal agent (no harness)

An agent without `harness:` remains routable to any harness. It is always
installed to `.mars/agents/`; native copies depend on emission policy. The
standalone default emits it to every configured target harness, while
Meridian-managed suppression keeps it canonical-only. Meridian selects the
harness at spawn time based on model resolution and project config.

```yaml
---
name: reviewer
description: Adversarial review of designs and code changes
model: gpt-5.4
mode: subagent
skills: [review-principles]
---

# Reviewer

You review designs and code for correctness, regressions, and structural soundness.
Report findings with severity. Read-only — do not edit.
```
