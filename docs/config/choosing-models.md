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

The package's list no longer matters to this agent: it runs on `sol`, backed up by `sonnet`. Choose this when you want to be the only author of the list and not follow what the package adds later. `sol` keeps the package's `when` text for it, because an entry that sets no `when` inherits the lower layer's.

## Append instructions to a model or agent

Attach extra system instructions with `append_instructions` (or `append-instructions`; both spellings work). Where you write it decides which launches get the text:

| The text is about | Write it on | Reaches |
|---|---|---|
| How you work, whatever runs | `[settings]` | Every launch, with or without an agent |
| A habit of one model | `[models.<alias>]` | Every launch on that model |
| One agent's job | `[agents.<name>]` | That agent on every model |
| How one agent should use one model | a rule in `[[agents.<name>.model-policies]]`, or an entry of its `models` | That agent on that model |

A launch appends the texts in the order of the table, most general first, with a blank line between them. All four together, in one file:

```toml
[settings]
min_mars_version = "0.52.0"
append_instructions = "Write commit messages in American English."

[models.terra]
append_instructions = ["...", "Record the exact command line for every failed check."]

[agents.prober]
append_instructions = ["...", "Include reproduction commands in every failure note."]

[[agents.prober.model-policies]]
match = { alias = "terra" }
override = { append-instructions = ["...", "Run the full table before writing the summary."] }
```

`prober` on `terra` gets all four texts. `prober` on another model gets the first and third, another agent on `terra` the first two, and `mars build launch-bundle --model opus` with no agent only the first.

The levels add up: a text on `[agents.prober]` never replaces the one on `[settings]`. Within one level, your config files layer (`~/.mars/config.toml`, then `mars.toml`, then `mars.local.toml`, over what a package ships; for an agent that includes what packages append with [`[package.agents.<name>]`](mars-toml.md#extend-a-dependencys-agent-packageagentsname)). Use `["...", "your text"]` to add to what a package or lower config file already has instead of replacing it (`""` or `[]` clears it).

A text that is only `...` always stands for the lower layer's text, whether it is a list item or the whole string, and with or without spaces around it. So `append_instructions = "..."` keeps the lower text as it is, and with nothing below it adds nothing. It may appear once in a list. A package profile can't use it, because a profile has no layer below. Inside a longer text, `...` is ordinary punctuation.

### Add instructions to every launch

Put `append_instructions` under `[settings]`: in `~/.mars/config.toml` for all your projects, in `mars.toml` for everyone on the project, or in `mars.local.toml` for this checkout.

```toml
# ~/.mars/config.toml
[settings]
min_mars_version = "0.52.0"
append_instructions = "Write commit messages in American English."
```

To drop your user text in one project, set `append_instructions = ""` under `[settings]` in its `mars.toml` or `mars.local.toml`; to keep it and add the project's, write `["...", "the project's text"]`. Only your own config files count: a package you install can't set it, and its `[settings]` is ignored as a whole.

To add a text for a model on every launch, prefer `[models.<alias>]`. A `[[settings.model-policies]]` rule can hold one too, and is the way to cover a glob of models; that text belongs to the fourth level, under the agent's own rules, so an agent's entry or rule for the model replaces it unless it has `"..."`.

**A `[settings] model-policies` list replaces the whole list of the file below it, permissions included**, even when the new rule only adds text. Say `~/.mars/config.toml` restricts a model, and a project's `mars.toml` adds a rule for the same model that only sets `append_instructions`:

```toml
# ~/.mars/config.toml
[[settings.model-policies]]
match = { model = "gpt-5" }
override = { sandbox = "read-only", approval = "confirm" }
```

```toml
# mars.toml: in this project, gpt-5 is no longer read-only
[[settings.model-policies]]
match = { model = "gpt-5" }
override = { append_instructions = "Record every failed command." }
```

To add only text, write it on `[models.<alias>]`, or on an agent's `models` entry or `[[agents.<name>.model-policies]]` rule: those keep the permissions set below them. If you do want a second `[settings]` list, repeat the lower file's rules in it.

### Add instructions to a model

Put `append_instructions` on `[models.<alias>]` to apply it to every Meridian launch on that model (with or without an agent). A table with only `append_instructions` assumes the alias is already defined below it (for example in a package or user config); otherwise add `model = "..."` or `match = [...]` too:

```toml
[settings]
min_mars_version = "0.52.0"

[models.terra]
append_instructions = [
  "...",
  "Also record the exact command line for every failed check.",
]
```

### Add instructions to an agent

Put `append_instructions` on `[agents.<name>]` to apply it on every model that agent runs:

```toml
[agents.prober]
append_instructions = ["...", "Include exact reproduction commands in every failure note."]
```

### Add instructions to an agent on one model

Use a `[[agents.<name>.model-policies]]` rule when you want to add text for one model without changing the agent's default model:

```toml
[[agents.prober.model-policies]]
match = { alias = "terra" }
override = { append-instructions = ["...", "Run the full table before writing the summary."] }
```

(You can also set `append-instructions` directly on an entry of `models = [...]`, in config or in a package profile, when you are already listing that model there.)

A package profile has no key for text on every model: `append_instructions` at the top of its frontmatter does nothing. Write that text in the profile's body.

**In a package profile, a new rule can also add a backup.** In a profile with no `models`, each `model-policies` rule that names a model by `alias` or `model` puts that model in the agent's list, even when the rule only adds text: the agent can then run on it when its default can't. Add `no-fallback: true` to the rule if you want the text without the backup. A rule in your own config, like the one above, never adds a backup. See [`model-policies`](agent-profiles.md#model-policies).

### If someone still runs Mars 0.51

**Mars 0.51 can't read a file that has `append_instructions` in the `override` of a `model-policies` rule**, under `[agents.<name>]` or `[settings]`: every command stops with `unknown model policy override`. In `~/.mars/config.toml` that stops every project on that machine. `min_mars_version` doesn't help, because 0.51 fails before it reads it.

Until every machine that reads the file has 0.52.0, put the text on the agent's `models` entry instead. Mars 0.51 ignores it there, as it does under `[settings]`, `[models.<alias>]` and `[agents.<name>]`:

```toml
[agents.prober]
models = [{ model = "terra", append_instructions = "Run the full table before writing the summary." }, "..."]
```

An entry also puts its model in the agent's list: here `terra` becomes `prober`'s default. For a model the agent should run only when asked, write it after `"..."` with `no-fallback = true`.

### Check it worked

```bash
mars agents show prober
mars models resolve terra
mars build launch-bundle --agent prober --model terra --json
```

`mars agents show` prints the active `append-instructions` pieces for the default model and any listed backup or on-request model, the file each piece came from, and any piece a higher layer replaced. `mars models resolve` shows what a launch on that model with no agent gets. When a `[[agents.<name>.model-policies]]` rule targets a model that is not in the agent's `models` list (such as `terra` when `prober` lists only `sol`), `mars build launch-bundle --agent prober --model terra --json` shows the exact `append_instructions` array Meridian receives.

- **Several aliases of one model:** each one's text is appended, by alias name, a text two of them share once.
- **Disabled models:** a model that [`disabled-models`](#disable-models-labs-or-providers) covers never runs, so `mars agents show`, `mars models aliases` and native files leave out its text.
- **Full model IDs:** a launch by the model's ID (`--model gpt-6.1-terra`, `--literal-model`, an ID in a `models` list, `default_model`, an inherited model) takes what is written for its alias: the `[models.terra]` text, its [`default_effort`, compaction and `harness`](#set-a-models-effort-compaction-and-prompting-guidance), and a `models` entry or `match = { alias = "terra" }` rule with its `effort`, `approval`, `sandbox` and `network`, looser or stricter. An ID without a provider takes an alias pinned to one too (`model = "opencode-go/deepseek-v4.1-flash"`); [one with a provider](schema-v1.md#model-policies) needs the alias's to match. With several aliases of the model, each one's entries and rules count, and [the usual order](schema-v1.md#model-policies) decides: put the one that should win first. A launch by an alias takes only the entries and rules of that alias, never another's of the same model.
- **Provider prefixes:** a rule for `gpt-6.1-terra` applies wherever the model runs. A rule for `openai/gpt-6.1-terra` applies only when OpenAI is the provider, so not to `azure/gpt-6.1-terra`. See [which models a rule matches](schema-v1.md#model-policies).
- **Repointed aliases:** an alias pointed at another model (`[models.terra] model = "claude-opus-5"`) keeps its own `append_instructions` until you clear or replace them, because the text belongs to the alias.
- **Where it applies:** Meridian launches (via the launch bundle) and synced native files for Claude, Codex, OpenCode, and Pi (updated on `mars sync`), which hold every text the same agent gets from `meridian spawn`, `[settings]` included. A native file in a repository therefore holds text from your own `~/.mars/config.toml`: keep private notes out of it if you commit those files. That text also changes the files' checksums in `mars.lock`, so two people with different `[settings]` text get different locks from the same sources, unless the project [shares only versions](mars-toml.md#share-marslock-between-machines). `mars build plugin` leaves out the `[settings]` text. `.agy` native files name no model and receive none; plain `claude` or `codex` run outside Meridian with no agent gets none. Full rules, splicing across layers, and `prompting` vs `append_instructions` are in [`mars.toml`](mars-toml.md#agentsname-overlay).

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
NAME` does. A launch by the model's ID prefers the same harness. `note` is one line of rules for this machine (quota, privacy) that shows beside the
alias everywhere it is listed. Leave out `model` and give `match = ["*sonnet*"]` and `exclude =
["*thinking*"]` globs, and Mars picks the best catalog match each time. Every key is in
[`[models]`](mars-toml.md#models). `mars models alias fast claude-haiku-4-5 --harness claude`
writes the same entry and refuses a model no installed harness can run.

A `[models.<alias>]` that sets none of `model`, `harness`, `match`, `exclude` or `provider` (only
`note`, say) adds to the alias below it instead of defining one; that is how you note a package's
alias without copying it.

## Set a model's effort, compaction and prompting guidance

Put on the alias what is true of the model whichever agent runs on it, so it follows the model
when you point an agent somewhere else:

```toml
[models.deep]
model = "claude-opus-4-5"
harness = "claude"
default_effort = "high"      # used when no agent, rule or flag sets an effort
autocompact = 150000         # compact at this many tokens
autocompact_pct = 70         # or at this share of the context window
prompting = "Give it the goal and the constraints, not the steps."
```

`prompting` is advice for whoever writes the task, not part of the system prompt. A person or a
lead agent reads it before delegating:

```text
$ mars models prompting deep
Give it the goal and the constraints, not the steps.
```

`mars build launch-bundle --model deep --json` shows what a launch gets from the rest, under
`execution_policy`:

```json
"autocompact": 150000,
"autocompact_pct": 70,
"effort": "high",
```

`default_effort` is also written into the native file of an agent on this model, unless something
above it sets an effort. The two compaction keys reach launches through Meridian only, and an agent
has no keys of its own for them.

A launch by the model's ID gets the same: `--model claude-opus-4-5` runs on `claude` at `high`, as
`--model deep` does. So does an ID in a `models` list, `default_model` and an inherited model. `--harness`,
`--effort`, the agent's own settings and any rule still win.

**Two aliases of one model:** a launch by ID takes each setting from the first alias, by name, that
sets it. Say you keep the model at two efforts:

```toml
[models.deep]
model = "claude-opus-4-5"
default_effort = "high"
autocompact = 150000

[models.quick]
model = "claude-opus-4-5"
default_effort = "low"
harness = "claude"
```

`--model claude-opus-4-5` runs at `high` (`deep` comes before `quick`), compacts at 150000 and prefers
`claude`. To choose instead:

- Launch by the alias. `--model quick` takes only what `quick` sets: `low`, and no compaction setting.
- Or set the effort for the ID, which wins over what any of its aliases sets, also when you launch by the alias: `{ model = "claude-opus-4-5", effort = "low" }`
  in an agent's `models`, or for every agent a rule:

  ```toml
  [[settings.model-policies]]
  match = { model = "claude-opus-4-5" }
  override = { effort = "low" }
  ```

An entry or rule can't set compaction or a harness. For those, launch by the alias, or give the aliases
the same value.

## Disable models, labs, or providers

When you don't want a particular lab, provider, or model family to see your work — even if an agent's package lists it or another host serves it — disable it under `[settings]`:

```toml
[settings]
min_mars_version = "0.52.1"
disabled-models = [
  { model = "neon" },
  { lab = "openai" },
  { provider = "deepinfra" },
  { model-glob = "grok-*" },
]
```

To keep one model off, write `{ model = "..." }` with the name you would pass to `-m`. With an alias, it covers every model the alias can name, not only the one it names today. Say `neon` is this alias, from a package you installed:

```toml
[models.neon]
match = ["*gemini*neon*"]
exclude = ["*image*"]
```

`{ model = "neon" }` then disables `gemini-3-neon` as well as `gemini-4-neon`, on Google and on OpenRouter, and keeps disabling whatever the alias moves on to. `gemini-4-neon-image` still runs.

You can also pick a version for the alias and keep it disabled. With this in `~/.mars/config.toml`, `neon` means `gemini-4-neon` for you, and the entry still disables every version the package's `neon` covers:

```toml
[settings]
disabled-models = [{ model = "neon" }]

[models.neon]
model = "gemini-4-neon"
```

Mars 0.53.3 and older read this the old way: the highest file that redefined the alias decided alone what the entry covered, so here only `gemini-4-neon` was disabled and the other versions ran. If others use the file, set `min_mars_version` to a newer release than that; the `0.52.1` Mars suggests when it is missing is only the oldest that can read the entry.

An entry covers what its alias means in three places: the installed packages (or Mars's built-in alias, unless a package's sets a `model` or `match`), the entry's own file, and the files below it. The order, lowest first, is `~/.mars/config.toml`, `mars.toml`, `mars.local.toml`:

- Pinning or redefining the alias in the entry's own file or a lower one can add to what the entry covers, never take away.
- An entry in `mars.local.toml` covers an alias that `mars.toml` defines.
- A file above the entry's never changes what it covers. If you disable `neon` in `~/.mars/config.toml` and a project's `mars.toml` points `neon` at `gpt-6`, the Gemini models stay off for you there and `gpt-6` runs, as `-m neon` too. To turn it off, disable `gpt-6` itself.

For the same reason, an entry in `~/.mars/config.toml` can't disable an alias that only a project defines. Put that entry in the project's `mars.toml` or `mars.local.toml`, or disable the model by its name.

Each entry names one thing:

- `{ model = "neon" }` takes an alias or a model name. An alias covers its pinned `model` and every model its `match` globs take, minus its `exclude` ones; its `provider` doesn't count, so another host's copy is disabled too. An `exclude` such as `*:*` or `*/*`, which only picks among one model's spellings, leaves the other spellings disabled. Any other value is one model's name, compared as `model-glob` compares names below. If `neon` is no alias in those three places, the entry disables only a model called `neon`, and Mars warns when it knows none.

- `{ lab = "openai" }` disables every model that lab made, whichever provider hosts it as models.dev names it. That is not always the prefix in a model's ID: `qwen/` models are made by `alibaba`, `z-ai/` models by `zhipuai` and `x-ai/` models by `xai`. Mars warns about a lab it doesn't know, and says which name to write when you used the prefix. A model Mars has never heard of counts as made by the lab whose models start with the same word (`grok-99` is `xai`'s); when that says nothing either, the launch goes ahead with a warning that the `lab` entries could not be checked.
- `{ provider = "deepinfra" }` disables every route that connects to that provider. A model another provider also serves still runs, through that one. The provider is who receives the call: `anthropic` for Claude, `openai` for Codex, `google` for everything Antigravity runs, Claude models included, and the part before the first `/` in OpenCode and Pi. `openai` also covers Pi's `openai-codex`. When Pi lists a model under both `openai-codex` (the ChatGPT subscription) and `openai` (the API), Mars runs `openai/gpt-6.1-terra` through the subscription; `{ provider = "openai-codex" }` keeps it on the API and leaves Codex itself alone.
- `{ model-glob = "grok-*" }` matches the model's name after its last `/`, with `*` as the only wildcard; without a `*`, it disables that one model. Hosts spell names differently, so case and `.` against `-` don't count, and `grok-4` also covers `grok-4:free`. A dated name such as `gpt-4o-2024-08-06` is another name: write `gpt-4o*` to cover it.

Two names get past an alias. A bare name can't match a pattern that needs the lab prefix: `qwen/*coder*` covers `-m qwen/qwen3-coder` but not `-m qwen3-coder`, so write `*qwen*coder*` to cover both. A host that puts a prefix in the name itself (`anthropic.claude-opus-5-5`, `databricks-claude-opus-5-5`) makes another name, which `claude*opus*` doesn't take, so add `{ model-glob = "*claude-opus*" }` for those.

With `{ model-glob = "gemini-4-neon*" }` in `~/.mars/config.toml`, an agent whose list is `neon, opus, sol` runs on `opus`, and `mars agents show` says why:

```text
runs on:     opus (claude-opus-5-6) · claude · medium   [profile: .../.mars/agents/solo-dev.md]
             replaces default `neon`: model `gemini-4-neon` is disabled by { model-glob = "gemini-4-neon*" } in /home/you/.mars/config.toml
  opus         backup     claude    medium  Careful, with strong taste
  sol          backup     codex     medium  Long, hard technical work
```

A disabled model that isn't the default gets a line under the list instead: ``left out `neon`: model `gemini-4-neon` is disabled by ...``.

How disabling behaves:

- **Files add up.** Entries in `~/.mars/config.toml`, `mars.toml`, and `mars.local.toml` combine. There is no order and no exception entry: a project cannot re-enable a lab you disabled in your user config. A dependency package's `[settings]` is ignored and cannot disable models for the project that installs it.
- **Agent lists skip disabled models.** When an agent's default model is disabled, Mars moves to the next enabled backup in its `models` list. If every model in the list is disabled, the launch fails and names the file that disabled each one; it never falls back to the harness's default.
- **Names resolve before disabling.** An auto-resolving alias such as `opus` resolves to the newest matching version first and never slides back to an older version because the newest is disabled.
- **Asking for a disabled model fails.** Passing `-m <model>` or running `mars models resolve <model>` on a disabled model fails and names the config file that disabled it.
- **An agent with no model runs its harness's default.** Mars skips a harness whose provider or lab is disabled. It can't see which model another harness, or a `model` or `model-glob` entry, would meet there, so the launch warns instead.
- **Synced agent files never name a disabled model.** `mars sync` writes the first enabled model of the list, or no model when the harness runs none of them, in which case the agent uses the session's model. A harness whose provider or lab is disabled gets no agent files, and the sync says so.
- **`harness-overrides` isn't checked.** Mars passes those keys to the harness as written, so a model named there can still run.
- **Listings leave disabled models out**, so nobody picks one. `mars agents list` and `mars agents show` print, below the models an agent can run, which model was left out and the entry and file that did it. `mars models list` ends with a count of the rows it left out; `mars models list --all` shows them, marked `disabled` with the entry and file. A model with a route through another provider stays listed.
- **`mars models aliases` still lists a disabled alias.** It shows what each alias names, not what runs; `mars models resolve` says whether one is disabled.
- **Errors are never silent.** An unreadable `disabled-models` entry fails the file load, and a mistake in another `[settings]` key cannot drop `disabled-models`. Mars before 0.52.0 ignores `disabled-models`, so set `min_mars_version = "0.52.0"`; a file with a `model` entry needs `"0.52.1"`, and Mars 0.52.0 refuses to read it.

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

A model whose harness isn't installed shows its reason (`no installed, permitted harness offers `opus``) instead of vanishing, so an entry that never runs is easy to find. A model you [disabled](#disable-models-labs-or-providers) has no row, only a `left out` line.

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

The first writes `models = ["sonnet", "..."]`. Run both of the first two and the project's line sits above your user config's: `agents show` lists `sonnet`, then `sol`, then `opus`. `agents set` takes plain names, so it can't write a `when` or `no-fallback`: edit the file for those, as in the sections above.

A model that already has an entry in the file's line keeps that entry's settings, `approval` and `sandbox` included, and the command prints what it kept. To remove a setting, edit the file. A model marked `no-fallback`, in this file or below it, stays on request unless you put it first, and the command says so.

`models alias` refuses, and writes nothing, when no installed harness can run the model, so run it on a machine that has the harness. Its flags are in [commands](../cli/commands.md#mars-models-alias).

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
