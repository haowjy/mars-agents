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
harness is permitted, including agy; once `settings.targets` is set, `.agy` must be listed
in `targets` for agy to be permitted (otherwise agy is refused with `disabled_target`).
Adding `.agy` to `targets` also installs the plugin files.

The shipped default order is Claude, Codex, Pi, OpenCode, then agy. Within one model,
verified harnesses beat unverified ones: a harness whose cached model listing succeeded or
whose native sign-in check passed beats one whose listing failed or is missing (for example,
with `harness_order = ["opencode", "pi"]`, a healthy Pi listing still beats an OpenCode
listing whose last refresh failed; if no harness is verified, the first unverified harness
still runs that model with a note). An explicit `harness_order` changes the preference
order, not that verification rule. Meridian 0.31 or later runs agy headless for spawns and
launches it in the foreground for `meridian agy`; older Meridian versions still refuse agy
launches.

The setting behind this is `[settings.native_agents]`:

| Field | Without Meridian | Under `MERIDIAN_MANAGED=1` |
|---|---|---|
| `harnesses` | Every configured harness in `settings.targets` | `[]` |
| `every_agent` | `true` | `false` |

Each default is independent of the other field: setting `every_agent = true` alone under Meridian writes nothing until `harnesses` names where. Setting `harnesses` explicitly applies outside Meridian too — a plain `mars sync` writes native agents only to the harnesses you list (plus any plugin-hosted harness Meridian does not deliver, such as `agy`).

## Get native agent files under Meridian

To have Claude Code's own `Agent()` tool see your leaf agents while Meridian still delegates through `.mars/agents/`, name `claude` in `harnesses`:

```toml
[settings]
targets = [".claude"]

[settings.native_agents]
harnesses = ["claude"]
```

```text
$ MERIDIAN_MANAGED=1 mars sync
  + .claude/agents/reviewer.md (native agent)

  emitted     1 native agents
```

With `every_agent` unset (defaulting to `false` under Meridian), an agent gets a copy when it pins that harness, when the first model in its list that routes runs there, or when it names neither a harness nor a model, and the copy names that model. A `mode: primary` agent and an agent in `[settings.meridian.fanout]` never get one, because a lead is its own session and a fan-out agent runs through `meridian spawn`. The next sync removes copies that stop qualifying. If you later drop Meridian and run a plain `mars sync`, `every_agent` defaults to `true` so `.claude/agents/` gets every agent.

To write every agent (including `mode: primary` leads for `claude --agent <lead>`, fan-out agents, and agents whose default model routes elsewhere) to Claude under Meridian too, add `every_agent = true`:

```toml
[settings]
targets = [".claude", ".codex"]

[settings.native_agents]
harnesses = ["claude"]
every_agent = true
```

## Keep an agent for `meridian spawn` only

Name agents that only `meridian spawn` should launch under `fanout`:

```toml
[settings.meridian.fanout]
agents = ["reviewer", "prober"]
```

They get no native copy when `every_agent = false`, and `mars agents show` reports them with
`fanout: true` (and keeps `native-harnesses` empty even when `every_agent = true` wrote their files). If a [rename](packages.md#when-two-packages-ship-the-same-name) makes a listed name
point at no agent, each sync warns `config-rename-dangle` until you write the new name.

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

- [`[settings]`, `native_agents`, `fanout`](config/mars-toml.md#settings)
- [Emission control and what each harness gets](config/agent-compilation.md)
- [`--provided-root`](cli/commands.md#mars-sync)
