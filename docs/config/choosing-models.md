# Choosing and annotating an agent's models

An agent's package says which models it runs on: a default, and backups for when the default can't run. You change that for your own machine or project without editing the package, and the change survives package updates.

You write it in one of three files, lowest first: `~/.mars/config.toml` (every project you open), `mars.toml` (this project, committed), `mars.local.toml` (this project, your machine only). Each layer edits the list the layers below produced. This page works in `mars.toml`; the same lines work in the other two. Every example below was loaded with `mars validate` and read back with `mars agents show` on Mars 0.42.1.

The examples use an agent `reviewer` whose package gives it `models: opus, sonnet, sol` (`sol` with the note "Proving invariants"). Aliases such as `opus` come from the package or from [`[models]`](mars-toml.md#models). Because `models` lines need Mars 0.42.0, each file that has one carries:

```toml
[settings]
min_mars_version = "0.42.0"
```

## Change one agent's default model

```toml
[agents.reviewer]
model = "sonnet"
```

`mars agents show reviewer` then lists `sonnet` as default and `sol` as a backup. `opus` is gone: `model` replaces the default and does not keep the old one as a backup. Use it when you want one agent on a different model and everything else about its list left alone.

## Keep following the package, and add to it

Write `"..."` where the package's list belongs. A line with `"..."` keeps following the package when it changes its list. A line without it replaces the list.

```toml
[settings]
min_mars_version = "0.42.0"

[models.fable]
harness = "claude"
model = "claude-fable-5"

[agents.reviewer]
models = [
  "...",
  { model = "fable", no-fallback = true, when = "Rare full step-back review" },
]
```

`agents show reviewer` lists `opus` (default), `sonnet`, `sol` and then `fable` as `on-request`. Two kinds of extra entry:

- A **backup** is a plain name. It is tried when the entries before it can't run. Put it after `"..."` to try it last.
- An **on-request** entry has `no-fallback = true`. It is never the default and never a fallback: it runs only when the caller asks for it. `when` is the note that tells the caller (a person or a lead agent) when asking is worth it.

To put a model in front instead, write it before `"..."`: `models = ["sol", "..."]` makes `sol` the default and `opus` and `sonnet` its backups.

## Replace the list

```toml
[settings]
min_mars_version = "0.42.0"

[agents.reviewer]
models = ["sol", "sonnet"]
```

The package's list no longer matters to this agent: it runs on `sol`, backed up by `sonnet`. Choose this when you want to be the only author of the list and not follow what the package adds later. `sol` keeps the package's `when` text for it, because an entry that sets no `when` inherits the lower layer's.

## Note a model for every agent

A note that belongs to the model (a quota, a privacy rule, an effort quirk) goes on the alias, so every agent that lists the model shows it. Write only `note`; the alias keeps its package model and harness.

```toml
[settings]
min_mars_version = "0.42.0"

[models.opus]
note = "Team quota: at most 3 at once"
```

`mars models aliases` prints it next to `opus` (`opus  pinned  claude-opus-4-6  [Team quota: at most 3 at once]`), and `mars agents show` prints it on every entry for `opus`. Use `when` on an agent's entry when the note is about that agent ("use for proofs"), and `note` on the alias when it holds for the model wherever it runs. An alias entry that sets only `note` is valid in your own files and not in a package's manifest.

## Keep a model to one harness

An alias that sets `harness` runs only there. To add a model that only Antigravity (`agy`) runs, pin the alias to it:

```toml
[settings]
min_mars_version = "0.42.0"

[models.gemini]
harness = "agy"
model = "gemini-3-pro"

[agents.reviewer]
models = ["...", { model = "gemini", no-fallback = true, when = "Second opinion from Gemini" }]
```

Meridian never launches `agy`, so for a Meridian spawn the entry is skipped: `agents show` reports ``gemini on-request ... [`agy` is a harness Meridian never launches]`` and the agent runs on the rest of its list. The model is still in the list for you to pick when you start `agy` yourself with `meridian agy -m gemini`. (Mars's `.agy/agents/` copy of the agent does not carry a model: [agy takes it per session](agent-compilation.md#agy-model-and-effort).)

## See the result

| Command | Shows |
|---|---|
| `mars agents show reviewer` | The merged list: default, backups, on-request entries, each with its `when` and note, and why one that can't run on this machine is skipped |
| `mars models aliases` | Every alias, what it resolves to, its description and `note` |
| `meridian spawn subagents reviewer` | What a lead agent sees when it picks a model for this agent: the same list and notes (Meridian's command) |

A model whose harness isn't installed shows its reason (`no installed, permitted harness offers `opus``) instead of vanishing, so an entry that never runs is easy to find.

## The one-command path

Two commands write the same lines for you and keep the file's comments:

```bash
# Default first, then the package's list
mars agents set reviewer --models sonnet,...

# The same for every project you open
mars agents set reviewer --models sol,... --user-config

# A new alias with a note, offered to two agents as on-request
mars models alias qwen qwen3.8-flash --harness opencode --note "bulk reads only" --for reviewer,coder --user-config
```

The first writes `models = ["sonnet", "..."]`. Run both of the first two and the project's line sits above your user config's: `agents show` lists `sonnet`, then `sol`, then `opus`. `agents set` takes plain names, so it can't write a `when` or `no-fallback`: edit the file for those, as in the sections above. `models alias` refuses, and writes nothing, when no installed harness can run the model, so run it on a machine that has the harness. Its flags are in [commands](../cli/commands.md#mars-models-alias).

For the full rules (layer order, what `"..."` removes, duplicate entries, `min_mars_version`) see [`models` in an overlay](mars-toml.md#models-in-an-overlay) and, for aliases, [Merge Precedence](mars-toml.md#merge-precedence).
