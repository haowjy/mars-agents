# Using Mars with Meridian

Meridian launches agents; Mars installs them. When Meridian runs Mars it sets
`MERIDIAN_MANAGED=1`, and a few things you see differ from running Mars alone. This page says what
changes and how to get the files you expect.

## Why `.claude/agents/` is empty

Under Meridian, `meridian spawn` reads agents from `.mars/agents/` and picks the harness and model
itself. A copy of the same agent in `.claude/agents/` would compete with that routing, so Mars
doesn't write one:

```text
$ MERIDIAN_MANAGED=1 mars sync
  - .claude/agents/reviewer.md (native agent)

  removed     1 native agents
$ ls .claude/agents            # empty
$ ls .mars/agents
reviewer.md
```

Skills, hooks and MCP servers are still written to every target. Only the agent files are held
back for the harnesses whose agents Meridian delivers (Claude, Codex, OpenCode, Pi).
Antigravity (`agy`) keeps its native agents unless Meridian sets
`MERIDIAN_DELIVERS_AGENTS=agy` ([below](#what-meridian-passes-to-mars)), which it does when
its agy custom-agent setting is off. With custom agents on, Mars writes `.agy/agents/` for
`agy --agent <profile>`. Routing to agy does not change this plugin layout.

Mars can route a launch to agy without `--harness agy`. With no `targets` key, every
harness is permitted, including agy; a project that sets `targets` without `.agy` gets
`disabled_target`. Linking `.agy` installs the plugin files, not routing permission for a
project with no target restriction.

The shipped default order is Claude, Codex, Pi, OpenCode, then agy. Verified candidates
beat unverified ones: when agy and OpenCode both list a model and agy's latest listing
succeeded, agy wins because OpenCode's listing never confirms sign-in. For example, the
same cached listings can route `neon` and `gemini-4-carbon` to agy rather than OpenCode.
An explicit `harness_order` changes the preference order, not that verification rule.
Meridian 0.31 or later runs agy headless for spawns and execs it for `meridian agy`; older
Meridian versions still refuse agy launches.

The setting behind this is `agent_emission`:

| `[settings] agent_emission` | Without Meridian | Under `MERIDIAN_MANAGED=1` |
|---|---|---|
| `"auto"` (default) | native agent files written | withheld for the harnesses whose agents Meridian delivers |
| `"always"` | written | written |
| `"never"` | withheld for the harnesses whose agents Meridian delivers | withheld |

Use `"always"` when you want the files under Meridian too, for example to open the project in
Claude Code directly.

## Get a Claude-native copy of some agents

To have Claude Code's own `Agent()` tool see your leaf agents while Meridian still delegates
through `.mars/agents/`, copy only those:

```toml
[settings]
targets = [".claude"]

[settings.meridian.agent_copy]
harnesses = ["claude"]
```

```text
$ MERIDIAN_MANAGED=1 mars sync
  + .claude/agents/reviewer.md (native agent)

  emitted     1 native agents
```

An agent gets a copy when it pins that harness, when the first model in its list that routes runs
there, or when it names neither a harness nor a model, and the copy names that model. A `mode: primary` agent never gets one, because a lead is
its own session. The next sync removes copies that stop qualifying. `include_fanout` is
deprecated and read as nothing; delete it.

## Keep an agent for `meridian spawn` only

Name agents that only `meridian spawn` should launch under `fanout`:

```toml
[settings.meridian.fanout]
agents = ["reviewer", "prober"]
```

They get no native copy even with `agent_copy`, and `mars agents show` reports them with
`fanout: true`. If a [rename](packages.md#when-two-packages-ship-the-same-name) makes a listed name
point at no agent, sync warns `config-rename-dangle`.

## What Meridian passes to Mars

| Meridian passes | So that |
|---|---|
| `MERIDIAN_MANAGED=1` | agent emission follows the table above |
| `MERIDIAN_DELIVERS_AGENTS=agy` | When custom agents are off, Meridian delivers the `agy` profile itself, so Mars withholds `.agy/agents/` too |
| `--provided-root HOST@VERSION=DIR` on `sync`, and `--provided-root DIR` on lookups | the host's built-in agents are installed to every managed target (beating package agents of the same name by default), its skills count as installed, and `.agy` receives its skills, hooks and MCP servers |
| `mars build launch-bundle --json` | the launch itself: model, harness, effort, tool rules |

You don't pass these by hand. A package that lists a skill named `<skill>__meridian` declares
`uses-providers = ["meridian"]` in `[package]` so the reference is valid without Meridian
installed ([Writing and publishing a package](publishing.md)). The launch bundle's fields are in
[JSON output](cli/json-output.md).

## Bootstrap docs

A package can ship setup instructions that `meridian bootstrap` hands to an agent, which walks you
through them. They install under `.mars/bootstrap/` and are never copied into a target. Authors
write them as described in [Writing and publishing a package](publishing.md#ship-setup-instructions-bootstrap-docs).

## Reference

- [`[settings]`, `agent_copy`, `fanout`](config/mars-toml.md#settings)
- [Emission control and what each harness gets](config/agent-compilation.md)
- [`--provided-root`](cli/commands.md#mars-sync)
