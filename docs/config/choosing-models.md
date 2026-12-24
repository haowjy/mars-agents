# Choosing and annotating an agent's models

An agent's package says which models it runs on: a default, and backups for when the default can't run. You change that for your own machine or project without editing the package, and the change survives package updates.

You write it in one of three files, lowest first: `~/.mars/config.toml` (every project you open), `mars.toml` (this project, committed), `mars.local.toml` (this project, your machine only). Each layer edits the list the layers below produced. This page works in `mars.toml`; the same lines work in the other two. Every example below was loaded with `mars validate` and read back with `mars agents show`; the `min_mars_version` it carries is the oldest Mars that reads it.

The examples use an agent `reviewer` whose package gives it `models: opus, sonnet, sol` (`sol` with the note "Proving invariants"). Aliases such as `opus` come from the package or from [`[models]`](mars-toml.md#models). This example package defines its own aliases, `sol` among them. A project that defines an alias of its own loses Mars's six built-in aliases (`opus`, `sonnet` and the rest), so [read that rule](#define-an-alias) before you add a `[models.<alias>]` table. Because `models` lines need Mars 0.42.0, each file that has one carries:

```toml
[settings]
min_mars_version = "0.42.0"
```

## Change one agent's default model

```toml
[agents.reviewer]
model = "sonnet"
```

`mars agents show reviewer` then lists `sonnet` as default, followed by `opus` and `sol` as backups. `model = "sonnet"` puts `sonnet` first (and removes it from later in the list) while keeping the previous default as the first backup — the same list as `models = ["sonnet", "..."]` (where [`"..."`](#keep-following-the-package-and-add-to-it) stands for the list from the layer below). Use it when you want one agent on a different default and everything else about its list left alone. To drop `opus` instead of keeping it as a backup, use a [`drop` entry](#drop-a-model-and-keep-following-the-package) or [replace the list](#replace-the-list).

## Run an agent on a different lab from its spawner

For a reviewer or second-opinion agent, you often want a model from another lab than the session that spawned it, without passing `-m` by hand. Set `cross-family` in the agent's profile, in an `[agents.<name>]` overlay, or [for every agent](#turn-it-off-for-every-agent) under `[settings]`:

```toml
[settings]
min_mars_version = "0.46.0"

[agents.reviewer]
cross-family = "lab"       # or cross-family = ["lab"]
```

Mars before 0.46.0 ignores an overlay's `cross-family`, so the file says it needs 0.46.0; without that line `mars sync` warns `min-mars-version-low`.

When a caller launches the agent with `--spawner-model` (and no `-m`), Mars checks the lab of the spawner's model against the default model's lab. If they match, Mars skips to the first runnable backup from another lab (never an on-request `no-fallback` entry). If no other-lab backup can run, or the spawner's model is unknown, the default runs.

Check what a spawner would get with `--spawner-model`:

```bash
mars agents show reviewer --spawner-model claude-opus-5-5
```

### Turn it off for every agent

Some package agents ship with `cross-family: lab`. To stop every agent from switching labs, put an empty list under `[settings]` in `~/.mars/config.toml` (every project on your machine), `mars.toml` (everyone on the project) or `mars.local.toml` (this checkout only):

```toml
[settings]
min_mars_version = "0.46.1"
cross-family = []
```

Mars before 0.46.1 ignores `[settings] cross-family` and keeps each profile's value, so the file says it needs 0.46.1. It replaces every agent's profile value, including agents a package adds later, so you don't need a table per agent. `[settings] cross-family = "lab"` does the opposite and turns it on for every agent. A higher file's `[settings] cross-family` replaces a lower one's (`config.toml` < `mars.toml` < `mars.local.toml`).

An `[agents.<name>]` `cross-family` in any of the three files still wins for that one agent. Keep the reviewer crossing labs while everything else is off:

```toml
[settings]
cross-family = []

[agents.reviewer]
cross-family = "lab"
```

`mars agents show reviewer` prints which file decided, for example `cross-family: off   [settings: /home/you/.mars/config.toml]`; `--json` carries it as `cross-family-decided-by`. Only categories this Mars knows are shown: an unknown one loads with a `cross-family.unknown` warning and is ignored.

## Keep following the package, and add to it

Write `"..."` where the package's list belongs. A line with `"..."` keeps following the package when it changes its list. A line without it replaces the list.

```toml
[settings]
min_mars_version = "0.42.0"

[agents.reviewer]
models = [
  "...",
  { model = "claude-fable-5", no-fallback = true, when = "Rare full step-back review" },
]
```

`agents show reviewer` lists `opus` (default), `sonnet`, `sol` and then `claude-fable-5` as `on-request`. The entry names the model ID directly. An alias such as `fable` would work too, but defining one removes the built-in aliases the package's own list relies on. Two kinds of extra entry:

- A **backup** is a plain name. It is tried when the entries before it can't run. Put it after `"..."` to try it last.
- An **on-request** entry has `no-fallback = true`. It is never the default and never a fallback: it runs only when the caller asks for it. `when` is the note that tells the caller (a person or a lead agent) when asking is worth it.

To put a model in front instead, write it before `"..."`: `models = ["sol", "..."]` makes `sol` the default and `opus` and `sonnet` its backups.

## Drop a model and keep following the package

To take one model out of the package's list without freezing the rest, write a drop entry beside `"..."`:

```toml
[settings]
min_mars_version = "0.45.4"

[agents.reviewer]
models = [{ model = "sonnet", drop = true }, "..."]
```

`agents show reviewer` lists `opus` (default) and `sol`: `"..."` brings in the package's list without `sonnet`, and a model the package adds later still shows up. Deleting `"..."` would drop `sonnet` too, but it would also stop those later additions.

- Where the drop stands in the line doesn't matter, and it takes no other key.
- Dropping the default makes the next model that is not on-request the default.
- A drop of a model the package doesn't list does nothing, so one line in your user config (`--user-config`, or `mars agents show NAME --as-config=user`) works in every project, and still drops the model if a package adds it later.
- A higher file that names the model brings it back: `models = ["...", "sonnet"]` in `mars.toml` over a user-config drop lists `sonnet` again.

`mars validate` and `mars sync` warn when a dropped name is neither an alias nor a model the catalog lists, which is usually a typo. Mars before 0.45.4 doesn't read `drop`: it adds the model instead, as the default when the drop is the line's first entry. `min_mars_version = "0.45.4"` stops it; `mars agents set` and `mars models alias --for` write it for you when the line they write keeps a drop.

## Replace the list

```toml
[settings]
min_mars_version = "0.42.0"

[agents.reviewer]
models = ["sol", "sonnet"]
```

## Append instructions to a model or agent

Some models need extra system instructions on every Meridian launch (for example, to keep working until every case is finished), and sometimes you want to add instructions to a package's model or agent without losing what the package ships. Put `append_instructions` (or `append-instructions`; both spellings work in every place) on any of these places:

```toml
[settings]
min_mars_version = "0.52.0"

# 1. Every launch on this model (with or without an agent).
#    `["...", ...]` keeps the package's text for `terra` and adds yours after it.
[models.terra]
append_instructions = [
  "...",
  "Also record the exact command line for every failed check.",
]

# 2. Every launch of this agent, on any model
[agents.prober]
append_instructions = ["...", "Include exact reproduction commands in every failure note."]
# 3. This agent on one model (or in a `[[agents.prober.model-policies]]` override
#    so you can add text for a model without changing the agent's default model)
models = [
  { model = "terra", append_instructions = ["...", "Run the full table before writing the summary."] },
  "...",
]
```

A package's agent profile takes `append-instructions` on entries of its `models:` list and inside a `model-policies` `override` (not at the top level of the profile — the profile body already holds agent-wide instructions).

- **All matching texts are appended, separated by blank lines, in order:** model aliases resolving to the chosen model, agent (`[agents.<name>]`), then the agent's `models` entry or `model-policies` rule.
- **Within one place, a plain string or a list without `"..."` replaces the lower layer** (`package` < `~/.mars/config.toml` < `mars.toml` < `mars.local.toml`), and `""` or `[]` clears it. Because a plain string replaces silently, `mars agents show` and `mars models resolve` (and `mars models aliases`) print the final pieces, the file each piece came from, and any piece a higher layer replaced.
- **Use a list with `"..."` to add to the lower layer instead of replacing it.** A list item that is exactly `"..."` stands for the text from the layer below (`["...", "mine"]` puts yours after it; `["mine", "..."]` puts yours before it). Items are joined with a blank line. `"..."` with nothing below it adds nothing; `"..."` twice in one list, or in a package agent profile (which has no layer below it), is an error. Only a whole list item counts — `"..."` inside a text string or as a plain string value is literal. For an agent's `models` entry, the layer below is that model's entry in the lower layer, whether or not the `models` list itself contains `"..."`.
- **The text follows the model that runs, not the name typed.** Alias text comes from every alias that currently resolves to the chosen model (however it was chosen, including a full model ID or `--literal-model`), in config order with duplicate texts dropped — not every ID an alias's `match` glob could accept. An agent's `models` entry or `model-policies` rule matches when its name resolves to that model, with an exact-name match ranked first.
- **Where the text goes:** `mars build launch-bundle` returns the ordered list of `{source, name, file, text}` pieces in top-level `append_instructions` (and joins them into `prompt_surface.system_instruction`). Native agent files and plugin builds append it to the agent's body (`developer_instructions` on Codex) for the model the file names, updated when you run `mars sync`; `.agy` files name no model and receive none. Running plain `claude` or `codex` outside Meridian with no agent does not load Mars config and gets none.
- **`prompting` is separate:** `prompting` on `[models.<alias>]` is advice for the *caller* briefing a model (`mars models prompting`); `append_instructions` goes into the run's own system prompt.
- **Older Mars compatibility:** Mars before 0.52.0 ignores `append_instructions` / `append-instructions` on aliases, overlays, and `models` entries as `field.unknown` (and rejects unknown keys in `model-policies` `override`), so files that set it carry `min_mars_version = "0.52.0"` (or `requires-mars = ">=0.52.0"` in a package).

The package's list no longer matters to this agent: it runs on `sol`, backed up by `sonnet`. Choose this when you want to be the only author of the list and not follow what the package adds later. `sol` keeps the package's `when` text for it, because an entry that sets no `when` inherits the lower layer's.

## Start from the list the agent has

To reorder the list, or drop a model from it, start from the list as it stands:

```bash
mars agents show reviewer --as-config
```

```toml
# mars.toml: put this in place of the models line of [agents.reviewer]
[agents.reviewer]
models = [
  "opus",
  "sonnet",
  "sol",
  { model = "claude-fable-5", when = "Rare full step-back review", no-fallback = true },
  "...",  # what the package adds later
]
```

That is the list `mars.toml` leaves (here, the line from [the section above](#keep-following-the-package-and-add-to-it) on the package's list), every entry spelled out, so `"..."` holds only what the package adds later. Pasted unchanged in place of the table's `models` line, nothing changes. Edit it, then paste it:

```toml
[agents.reviewer]
models = [
  "sol",
  "opus",
  { model = "claude-fable-5", when = "Rare full step-back review", no-fallback = true },
  { model = "sonnet", drop = true },
  "...",
]
```

`agents show reviewer` then lists `sol` (default), `opus`, and `claude-fable-5` on request. `sonnet` is gone because of its drop entry: deleting its line alone isn't enough, since `"..."` brings back every model of the list below that the line doesn't name. Keep `"..."` and the agent keeps picking up what the package adds later; [drop](#drop-a-model-and-keep-following-the-package) the models you don't want. The printed line keeps the drops the file already has.

`--as-config=user` prints the line for your user config and `--as-config=local` for `mars.local.toml`; each is the list as that file sees it, with only the settings that file wrote. A bare entry keeps what the package or a lower file says about the model (`sol` keeps its `when`). A model that can't run on this machine keeps its entry, with the reason as a comment, so the line still works on your other machines. The first comment says what to replace: the file's `model` line, its `models` line, both, or add a `models` line when it has neither. `mars agents list --as-config` prints every agent at once.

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

An alias can set a `harness` preference; a list entry cannot name a harness. To prefer Antigravity (`agy`) for a model, set the alias's harness:

```toml
[settings]
min_mars_version = "0.44.0"

[models.gemini]
harness = "agy"
model = "gemini-3-pro"

# Defining `gemini` removes the built-in aliases, so name the ones the agent's list uses again
[models.opus]
match = ["*opus*"]

[models.sonnet]
match = ["*sonnet*"]

[agents.reviewer]
models = ["...", { model = "gemini", no-fallback = true, when = "Second opinion from Gemini" }]
```

Mars can select `agy` without a CLI pin, including for a Meridian launch. With no `targets` key, every harness is permitted; a project that sets `targets` without `.agy` gets `disabled_target`. The default harness order is Claude, Codex, Pi, OpenCode, then agy. Within one model, verified harnesses beat unverified ones: Mars tries harnesses in order, keeping the first unverified route (whose cached model listing failed or is missing, or whose native sign-in check was inconclusive) as a fallback while looking for a verified harness for the same model; if none is verified, that unverified route still runs the model rather than swapping to a backup model. Meridian 0.31 or later is needed to launch agy spawns; earlier Meridian versions still refuse them. Mars's `.agy/agents/` copy does not carry a model: [agy takes it per session](agent-compilation.md#agy-model-and-effort).

## Define an alias

**Defining one alias removes the six built-ins.** A project with no aliases anywhere has `opus`,
`sonnet`, `haiku`, `codex`, `gpt` and `gemini`, each resolving to the newest matching model:

```text
$ mars models aliases
opus    auto-resolve   claude-opus-5-5
sonnet  auto-resolve   claude-sonnet-5-5
haiku   auto-resolve   claude-haiku-5-5
codex   auto-resolve   gpt-5.3-codex
gpt     auto-resolve   gpt-5.6
gemini  auto-resolve   gemini-3-pro-image
```

Add the `[models.fast]` below, or install a package that defines any alias, and the listing is only
`fast` (plus the package's). `haiku` stops resolving, and an agent that names it can't run. If you
want the built-ins as well, define them: `[models.haiku]` with a `match` glob.

An alias is a short name for a model, and `[models.<alias>]` defines one in `mars.toml`:

```toml
[settings]
min_mars_version = "0.42.0"

[models.fast]
model = "claude-haiku-4-5"
harness = "claude"
description = "Cheap and quick"
note = "bulk reads only"
```

`mars models aliases` then lists it:

```text
ALIAS   MODE    RESOLVED          DESCRIPTION [NOTE]
fast    pinned  claude-haiku-4-5  Cheap and quick [bulk reads only]
```

`harness` is optional: without it the alias routes by what the installed harnesses list, as `-m
NAME` does. `note` is one line of rules for this machine (quota, privacy) that shows beside the
alias everywhere it is listed. Leave out `model` and give `match = ["*sonnet*"]` and `exclude =
["*thinking*"]` globs, and Mars picks the best catalog match each time. Every key is in
[`[models]`](mars-toml.md#models). `mars models alias fast claude-haiku-4-5 --harness claude`
writes the same entry and refuses a model no installed harness can run.

A `[models.<alias>]` that sets none of `model`, `harness`, `match`, `exclude` or `provider` (only
`note`, say) adds to the alias below it instead of defining one; that is how you note a package's
alias without copying it.

## Hide models from `mars models list`

`mars models list` shows every model each harness can run, preview and dated duplicates included.
Hide the ones you never want in `mars.curated.toml` (shared) or `mars.curated.local.toml` (this
machine only, keep it out of git):

```toml
[[hide]]
harness = "*"
model = "claude-fable-5-*"
```

```text
$ mars models list --all | grep fable
claude  claude-fable-5    ...  shown
claude  claude-fable-5-1  ...  hidden (project)
claude  claude-fable-5-2  ...  hidden (project)
```

`mars models list` omits the hidden rows; `--all` shows them with the layer that hid them. Hiding
changes the listing only: an agent can still run a hidden model, and `models aliases` and
`models resolve` are unaffected. To hide for every project, put the file at `~/.mars/curated.toml`.
A key Mars doesn't know in a curated file is an error that names the file. The complete format
follows.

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

## Curated model rules: the file format

Mars can load display-only model curation from three TOML files, in increasing
precedence:

1. `~/.mars/curated.toml` in the [user level](../cli/user-level.md#where-its-files-are)'s
   folder (`MARS_HOME` moves it; the Mars 0.40 copy in the platform config folder is read, with
   a warning, while this one is absent);
2. `<project>/mars.curated.toml` (shareable);
3. `<project>/mars.curated.local.toml` (gitignored, machine-local).

**These rules affect only `mars models list` display.** They do not affect
routing, launch bundles, or alias resolution.
No Possible catalog is persisted: Mars derives harness-model rows from the
existing models.dev cache and retained harness listings.

```toml
# Both top-level keys are optional.
inherit = true           # false drops lower tiers
default = "show"         # "show" or "hide" for unmatched rows

[[show]]
harness = "codex"      # claude, codex, pi, opencode, agy, or "*"
model = "gpt-6-*"        # * crosses provider/model slashes
provider = "openai"     # optional; provider variants such as openai-codex match

[[hide]]
harness = "*"
model = "*-preview*"
```

Rules in one file are order-independent. Their specificity is **literal hide >
literal show > glob hide > glob show**. Mars then folds user, project, local
verdicts in that order. A higher-tier hide overrides a lower show. A higher
literal show can override a lower hide; a broad glob show cannot. An
`inherit = false` tier discards all lower rules and defaults.

Literal model IDs compare case-insensitively with `.` and `-` treated alike.
Provider-qualified literals first match the exact harness launch ID; bare
literals can match every provider copy of that model. A literal `[[show]]` for a
concrete harness can declare a row absent from the discovered Possible catalog;
`*` harnesses and glob patterns cannot declare rows. Out-of-scope declarations
are dropped with a deduplicated diagnostic. Uninstalled declarations remain
visible; `mars models list --live` reports their `not_installed` availability.

For native Claude/Codex rules, a matching provider-qualified literal such as
`anthropic/claude-opus-4-6` names the same row as its bare model ID. Its
launch ID remains bare; an incompatible provider qualifier is diagnosed.

For native provider globs, use `provider = "openai"` (or `"anthropic"`) plus
a model glob such as `model = "gpt-*"`; `model = "openai/gpt-*"` is not a
second native-glob dialect.

If no rule matches, the highest explicit `default` wins. Otherwise, project or
local files with any `[[show]]` imply `hide`; a user-only `[[show]]` remains
additive and leaves unrelated models visible. Missing or empty files show every
Possible row. Unknown keys, unknown concrete harnesses, unreadable files, and
malformed TOML are errors naming the file.
