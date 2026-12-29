# Changing an agent for your project

A package's agent comes with its own effort, sandbox, approval and tools. To change them in your
project without forking the package, write an overlay: `[agents.<name>]` in `mars.toml`. The
package's file stays as it is, so updates still arrive. (To change which *model* an agent runs on,
see [Choosing models](config/choosing-models.md).)

## Change effort, sandbox and approval

```toml
# mars.toml
[agents.reviewer]
effort = "high"
sandbox = "read-only"
approval = "confirm"
```

```text
$ mars agents show reviewer
...
approval:    confirm
sandbox:     read-only
effort:      high
```

`mars agents show` is the check for these three: it prints the agent as a launch would use it, with
every layer applied. It does not print tool rules (`tool-rules: (none)` even with a deny set); for
those, read the permissions Mars wrote into the agent file (see
[What each harness enforces](#what-each-harness-enforces)). A value Mars doesn't know fails the load at its line:

```text
error: config error: failed to parse mars.toml: TOML parse error at line 10, column 10
10 | effort = "hgh"
`effort` has invalid value `hgh`; allowed: auto, none, minimal, low, medium, high, xhigh, max
```

The overlay is applied when Mars builds a launch bundle and when it writes native agent files into
your targets (`.claude/agents/reviewer.md` gets `effort: high`). `.mars/agents/reviewer.md` keeps
the package's text. Every overlay key (`description`, `harness`, `skills`, `subagents`, `append-instructions`,
`network`, `network-allow`, the `model-invocable` flags) is in
[`[agents.<name>]`](config/mars-toml.md#agentsname-overlay); a package extending a dependency's
agent uses [`[package.agents.<name>]`](config/mars-toml.md#extend-a-dependencys-agent-packageagentsname).

## Let an agent start other agents

Say a package's `prober` works alone, and you want it to hand side checks to `subagent`:

```toml
# mars.toml
[agents.prober]
subagents = ["subagent"]
```

```text
$ mars agents show prober
...
subagents:        subagent
```

The next `prober` Meridian launches is offered `subagent` and may start
agents (any installed one, if it asks by name). To keep an agent's own
list and add to it, write `["...", "subagent"]`; to stop a spawned agent from starting any, write
`[]`. A package can't change this list for another package's agent.
The full rules are in [`subagents` in an overlay](config/mars-toml.md#subagents-in-an-overlay).

## Layers: your machine, your project, one developer

Three files hold the same tables, lowest first:

| File | Applies to | Committed |
|---|---|---|
| `~/.mars/config.toml` | every project you open | no |
| `mars.toml` | this project | yes |
| `mars.local.toml` | this project, this machine | no (add it to `.gitignore`) |

A higher layer sets only what it names. With `sandbox` and `effort` in `mars.toml` and `approval`
in `mars.local.toml`, `mars agents show` reports all three; the local file did not wipe the other
two. Lists replace the list below, except `targets`, network hosts and tool rules, which add or
merge by key; in `models`, `skills` and `subagents`, `"..."` keeps the list below. The exact rules are in [Layering and precedence](config/mars-toml.md#layering-and-precedence).

## Keep a command away from every agent

To make sure no agent in the project can force-push or kill processes:

```toml
# mars.toml
[settings.tools]
"bash(git push *)" = "deny"
"bash(pkill -f *)" = "deny"
```

Each entry is a tool key and `allow`, `load`, `defer`, `ask` or `deny`. A deny joins every agent's own rules, so no
package can loosen it. When a rule applies is *strictest wins*: of the rules that match a call,
`deny` beats `ask` beats `defer` beats `load` beats `allow`, however narrow the pattern is. An `allow`, `load` or
`defer` in `[settings.tools]` never opens a tool that an agent's own allowlist closes: the project can restrict, not widen.

To let one agent through, use the same key under that agent:

```toml
[agents.prober.tools]
"bash(pkill -f *)" = "allow"   # prober alone may run it
```

An entry replaces the exact same key for that agent only. `bash = "allow"` would not do it: it is
a different key and the scoped deny still matches. After any change, `mars validate` lists a rule
that can never apply (`tool-rule-covered`).

### What to write

| To get | Write | Why |
|---|---|---|
| Block some commands, leave the rest to the harness | `"bash(pkill -f *)": deny` | A scoped deny refuses what it matches and nothing else. |
| Only the listed tools | `'*': deny` with an `allow` for each | The allowlist. Every tool the agent needs must be listed. |
| A shell limited to some commands | `'*': deny`, `"bash(rg *)": allow`, and an `allow` for each other tool | `bash: deny` beside `bash(rg *): allow` turns the shell off: the deny matches every command and is stricter. No rule limits one capability and leaves every other tool to the harness. |
| A tool allowed, with a prompt for some calls | `bash: allow`, `"bash(git push *)": ask` | The `ask` is stricter where both match. |
| An exception inside a deny | Narrow the deny: `"bash(git push *)": deny`, not `"bash(git *)": deny` with `"bash(git status *)": allow` | An allow never beats a deny that matches the same call. |
| A tool available, its definition never sent up front | `web: defer` or `mcp(github): defer`, or `'*': defer` with a `load` or `allow` for each tool the agent uses every time | Same permission as `allow`. Only Meridian Flow is given `defer` and `load`; other apps are given `allow`. |
| A tool's definition always sent up front | `read: load`, `mcp(github/create_issue): load` | Same permission as `allow`. See [when a definition loads](config/agent-profiles.md#when-a-definition-loads-allow-load-and-defer). |
| One tool of an MCP server sent up front | `mcp(github): allow` with `mcp(github/create_issue): load` | Beside `mcp(github): defer` the `load` would have no effect: `defer` is stricter. |
| An MCP tool, but not on some values | `mcp(github): allow`, `"mcp(github/create_issue(repo:acme*))": deny` | Only Meridian Flow and Claude Code launched by Meridian apply it, and only when the call gives the parameter. See [deny an MCP call by its parameter](config/agent-profiles.md#deny-an-mcp-call-by-its-parameter). |
| An MCP server without some of its tools | `mcp(github): allow`, `mcp(github/delete_*): deny` | The deny is stricter, and covers tools the server adds later. Claude's own agent file can't hold the pattern; see [MCP grants](config/agent-profiles.md#ask-scopes-and-tool-names). |
| No file changes | `edit: deny` | It covers `write` and `notebook`; a `write: allow` beside it never applies. |
| No web access | `web: deny` | It covers `web_search` and `web_fetch`; a `web_fetch: allow` beside it never applies. |
| One rule in every agent of a package | [`[package.tools]`](config/mars-toml.md#package-tool-rules-packagetools) | A profile's own entry for the same key wins. |
| One rule for every agent in a project | [`[settings.tools]`](config/mars-toml.md#project-wide-tool-rules) | It restricts and never widens an allowlist. |
| One agent exempt from a package or project rule | The same key under `[agents.<name>.tools]` in the project's `mars.toml` | It replaces that exact key for that agent only. |

The table uses the YAML of an agent file's `tools:` map (`key: value`); in `mars.toml` the same
entries are `key = "value"`.

## What each harness enforces

Writing a rule does not mean every harness applies it. Mars writes what the harness's agent file
can hold and reports the rest; Meridian enforces the whole set itself from the launch bundle.

| Rule | `.claude` | `.opencode` | `.codex` | `.pi` |
|---|---|---|---|---|
| Whole-tool deny (`edit: deny`) | in the agent file | in the agent file | not carried | not carried |
| Scoped deny (`bash(git push *)`) | not carried | in the agent file | not carried | not carried |
| `ask` | not carried | in the agent file | not carried | not carried |
| `sandbox`, `approval` | Meridian only | Meridian only | in the agent file | Meridian only |

A sync warns about a restriction an agent file can't carry only when it writes or changes that
file. A new rule the harness can't carry leaves the file as it was, so a plain `mars sync` prints
`already up to date`, and `mars validate` reports clean. After adding a rule, run:

```bash
mars sync --verbose
```

When the sync does write the file, such as the first install, it prints one line for the project:

```text
  warning: project setting `tools.bash(git push *)` loses what it declares across .claude (shell) that the target does not apply; run `mars sync --verbose` for the rules per item and target
```

`mars sync --verbose` lists each item and target:

```text
  warning: project `tools.bash(git push *)`: 1 field dropped for .claude (deny bash(git push *))
```

The merged rules are in the agent file of a target that carries them: with `.opencode` linked,
`.opencode/agents/reviewer.md` has `permission: bash: git push *: deny`. If a rule must hold when someone starts the
harness by hand, pick a harness that carries it, or accept that it holds only under Meridian. The
full per-harness table is in [What each harness gets](config/agent-compilation.md#lossiness-matrix).

## Reference

- [`[agents.<name>]` keys, `[settings.tools]` precedence and exemptions](config/mars-toml.md#project-wide-tool-rules)
- [The `tools` map in an agent file, MCP grants, the capability vocabulary](config/schema-v1.md#tool-capabilities)
- [Network hosts: adding to or replacing a list](config/mars-toml.md#adding-to-or-replacing-a-permission-list)
