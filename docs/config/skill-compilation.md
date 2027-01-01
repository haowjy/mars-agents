# Skill Compilation

Skills use a universal frontmatter schema that mars compiles to per-harness native field formats during `mars sync`. This separates skill authoring from harness-specific field names — a skill author writes `model-invocable: false` once, and mars emits the right field for Claude, Codex, or any other target. The schema is [schema v1](schema-v1.md#skill-keys).

## Universal Skill Frontmatter

`name` and `description` are required when a skill has frontmatter; every other field is optional. A skill with no frontmatter is a body-only skill: it reads with a `skill.no-frontmatter` warning and has both model and user invocability enabled.

```yaml
---
name: my-skill
description: What this skill does
model-invocable: false
license: MIT
metadata:
  type: reference
  owner: platform-team
---

# My Skill

Skill instructions...
```

### `name`

| | |
|---|---|
| Type | string |
| Required | yes (when frontmatter present) |

Human-readable display name. Used in `mars list` and preserved in compiled artifacts.

---

### `description`

| | |
|---|---|
| Type | string |
| Required | yes (when frontmatter present) |

One-line summary. Shown in `mars list` and passed through to native artifacts.

---

### `model-invocable`

| | |
|---|---|
| Type | boolean |
| Default | `true` |

Controls whether a model can find and load the skill by itself, where the harness supports it.

Set `false` on a skill that only some Agents should have, and name it in those Agents' `skills`:

```yaml
# skills/release-checklist/SKILL.md
---
name: release-checklist
description: Steps to cut a release
model-invocable: false
---
```

```yaml
# agents/release-manager.md
---
name: release-manager
description: Cuts releases
skills:
  available: [release-checklist]   # or `load`, to have the text from the start
---
```

`release-manager` gets the skill. Without the `false`, every Agent in the project could pick it up
too. Where the harness can hide it, an unlisted `false` skill is for the user alone, who runs it
with `/release-checklist`. OpenCode and Antigravity cannot hide it from the model.

**Meridian**, which launches Agents in these harnesses, gives an Agent the skills under its `skills.load` and `skills.available` whatever this
field says. It puts a loaded skill's text in the prompt itself; an available one is loaded by the
harness.

**A harness** has one skill list for every Agent it runs, so a skill hidden there can be loaded by
none of them, not even the Agent that lists it: Claude Code leaves a hidden skill out of an Agent's
`skills:` preload and says nothing. So Mars leaves the restriction out of the copy it writes to a
harness's folder (`.claude/skills/`, `.codex/skills/`, …) while an Agent needs the skill there. The cost is that other
Agents in that harness can then load it too. An Agent needs it there when it, or a skill it
loads, lists the skill under:

- `available`, in every harness: the harness is what loads the skill, even when Meridian launched
  the Agent.
- `load`, in each harness that has a file for the Agent (`.claude/agents/release-manager.md`),
  because the harness can run that Agent without Meridian. Which harnesses get one is set by
  [`[settings.native_agents]`](mars-toml.md#settingsnative_agents).

A skill counts too. One that the user or the model can start by itself keeps every hidden skill that its
[`skills`](#skills-and-subagents) lead to loadable, in every harness.

The Agents and skills that count are the project's own and its packages'. One you installed at the
[user level](../cli/user-level.md) (`~/.mars`) counts only for your user-level skills, so your setup
never changes a project's skill files or its `mars.lock`. In a [built plugin](../publishing.md), the
Agents and skills shipped in it count, with both `load` and `available`.

Before Mars 0.51 a harness hid the skill from the Agents that list it too, so a package whose
Agents list a `false` skill sets `requires-mars = ">=0.51.0"` under `[package]` in its `mars.toml`.

Each sync decides again, so adding or removing the Agent or its `skills` entry changes the skill's
copies on the next `mars sync`. `.mars/skills/` always keeps the value you wrote.
`mars sync --verbose` and `mars validate` say which skills stay loadable, where, and for which Agents and skills,
as does `mars check` for the targets the package's own `mars.toml` names:

```
info: skill `release-checklist` is `model-invocable: false` and stays loadable by the model in `.claude`, `.codex`, because agent `release-manager` needs it and a harness has one skill list for every Agent
```

---

### `user-invocable`

| | |
|---|---|
| Type | boolean |
| Default | `true` |

Controls whether the user can trigger this skill with `/name`.

```yaml
user-invocable: false   # user cannot trigger via /name
```

---

### `skills` and `subagents`

| | |
|---|---|
| Type | `skills`: string[] or `{ load: string[], available: string[] }`; `subagents`: string[] |
| Default | empty |

What this skill needs beside it. Name another skill here when yours can't be followed without it, and an
Agent when yours hands work to one. Then whoever loads your skill gets them, instead of having to find
out and list them too. The keys are written as an [Agent's](agent-profiles.md#skills) are; a plain list means `load`.

```yaml
---
name: release
description: Cut a release
skills:
  load: [commit-style]      # loaded whenever this skill is
  available: [rollback]     # named beside this skill, and loaded only when a task needs it
subagents: [release-checker]
---
```

**An Agent that loads the skill** has its companions added to its own lists: `commit-style` loaded,
`rollback` available, `release-checker` among its `subagents`. A loaded companion adds its own companions
the same way, however long the chain; a skill that is only available adds nothing. So an Agent
with no `subagents` of its own can start agents once it loads a skill that names one. `mars agents show`
prints the result, and launch bundles (with `--skill` too), native Agent files and plugins hold it.

**A harness you start by hand** has no such keys. When a user or the model starts the skill there, the
harness's copy opens with a line that asks for the `load` skills:

```text
Load these skills before starting, unless they are already in your context: /commit-style.
```

The line is only in the harness folders (`.claude/skills/`, …) and plugins, not in `.mars/skills/`. Nothing is added for
`available` or `subagents`, so say in the skill's text when to use them.

**Installing.** The skills it names come with it, whichever [filter](mars-toml.md#filter-fields) picked
the skill, and from the package's own dependencies too. Only `exclude` keeps one out, and the sync then warns
`missing-skill`. Agents don't come with it: where `release-checker` isn't installed, Meridian leaves it out of what it offers.

**What a user can change.** `[agents.<name>]` in a [config file](mars-toml.md#agentsname-overlay) has the last word
for that Agent. A skill dropped there does not come back through a loaded one, and `subagents = []`
takes away the skills' agents too:

```toml
[agents.releaser]
subagents = []

[agents.releaser.skills]
load = ["...", { skill = "commit-style", drop = true }]
```

**Cycles.** Two skills may name each other when one side is `available`. When each `load`s the other, both
load once and nothing breaks, but the lists say less than they seem to: `mars check` fails with
`skill-ref.load-cycle`, and `mars sync` warns.

**Older Mars.** A Mars before 0.56.14 installs the skill without its companions, so a package that uses
either key sets `requires-mars = ">=0.56.14"`. `mars check` says so.

---

### Retired fields

A skill carries no tool policy. Keys Mars no longer reads (`type`, `when_to_use`, the tool-policy keys, the underscore invocability spellings, `invocation`, `disable-model-invocation`, `allow_implicit_invocation`) are `field.retired` warnings that link to [Retired keys](retired-keys.md); a dependency's skill gets the warning as your own does, once, with the sync that installs it. Foreign skills are translated when Mars imports them, whatever their dialect: `disable-model-invocation: true` becomes `model-invocable: false`; a skill's `allowed-tools`, `disallowed-tools` and `disallowedTools` are Claude's own keys and move to `harness-overrides.claude`, so `.claude/` output keeps them and no other harness sees them (a skill's `hooks`, which Claude runs only while the skill is active, and its `disallowed-tools` are reported as lost on every other target, since none has a hook or deny scoped to one skill); the other tool keys are dropped with a warning, because the skill itself carries no tool policy. See [Dialect](mars-toml.md#dialect).

---

### `license`

| | |
|---|---|
| Type | string |
| Default | none |

SPDX license identifier or license text. Preserved in all native artifacts.

```yaml
license: MIT
```

---

### `compatibility`

| | |
|---|---|
| Type | string |
| Default | none |

What the skill needs to run, such as a system package or network access. Mars reads it and keeps it
in `.mars/skills/`, but writes it to no harness folder and no plugin tree, and no `--verbose` or
`mars validate` line says so. A requirement the model must know belongs in the skill's body.

To put the field in one harness's copy, write it under that harness in
[`harness-overrides`](#harness-overrides):

```yaml
---
name: review
description: Review checklist
harness-overrides:
  opencode:
    compatibility: needs git
---
```

`.opencode/skills/review/SKILL.md` then carries `compatibility: needs git`; the other harnesses'
copies don't.

---

### `metadata`

| | |
|---|---|
| Type | YAML mapping |
| Default | none |

Key-value metadata, passed through to all native artifacts. Mars reads one key, `metadata.type`, and leaves the rest to downstream tooling.

```yaml
metadata:
  type: principle
  owner: platform-team
```

**`metadata.type`** is a free-form string that classifies the skill. A value that is not a string is an error. It is **not** a restricted enum — any string is accepted and preserved. Mars uses it for:

1. **Sort priority during prompt assembly.** Loaded skills are ordered by tier so higher-priority guidance lands first:

   | `metadata.type` | Priority |
   |---|---|
   | `principle` | 0 (first) |
   | `guardrail` | 1 |
   | `mode-shift` | 2 |
   | `checkpoint` | 3 |
   | `method` | 4 |
   | `reference`, any other value, or unset | 5 (last) |

2. **Available-skill grouping in launch bundles.** Under `# Available Skills`, skills are listed by type: `principle`, `guardrail`, `mode-shift`, `checkpoint`, and `method` come first, in that order, each with a line saying how to use that type. `reference` and any other value follow, each under a plain heading.

3. **Filtering.** `mars skills list --type <value>` matches `metadata.type` by exact string.

In the launch bundle, a skill with no `metadata.type` has `skill_type` `reference`. Other custom values (such as `workflow`) sort at priority 5 and stay filterable by their exact string.

---

## `harness-overrides`

A skill takes the same `harness-overrides` table as an Agent: a map of harness name to the native keys that harness's `SKILL.md` should carry. Mars writes the block for each harness into that harness's skill file (and plugin tree) and into no other. A key Mars lowers itself (`name`, `description`, `license`, `metadata`, `disable-model-invocation`, `user-invocable`, Antigravity's `disable-slash-command`) keeps Mars's value; the override is dropped, and `mars sync --verbose` names it.

```yaml
---
name: my-skill
description: Does a thing
harness-overrides:
  claude:
    argument-hint: "What should I review?"
---
```

Importing a Claude skill moves Claude's own keys (`argument-hint`, `arguments`, `model`, `effort`, `context`, `agent`, `hooks`, `paths`, `shell`) here, unchanged and in file order, with an info note per file (`skill.claude-keys-moved`, in `Prepared.changes`; `mars sync` prints one line per package with the count of files translated). `.claude/` keeps them; no other harness sees them. `model` and `effort` have schema meaning on Agents only, so a skill's are Claude's.

## Unknown Fields

A skill frontmatter field not listed above is kept in the authored file but written to **no** native file, so a Claude-only key never leaks into a Codex or OpenCode skill. Each one produces a `field.unknown` info note (`mars validate`, `mars check` and `--verbose` print it) saying the key is not read by Mars (a typo, or a key from a newer Mars) and stays in the file. To pass a key to one harness, put it under `harness-overrides.<harness>`.

## Per-Harness Lowering

Mars compiles universal frontmatter fields to each target's native field names during `mars sync`. Skill invocability maps to different native fields per harness.

### Field mapping table

| Field | `.mars/` | Claude | Codex | OpenCode | Pi | Agy |
|---|---|---|---|---|---|---|
| `name` | preserved | `name` | `name` | `name` | `name` | `name` |
| `description` | preserved | `description` | `description` | `description` | `description` | `description` |
| `model-invocable: false`, nothing needs it there³ | preserved | `disable-model-invocation: true` | `agents/openai.yaml`: `policy.allow_implicit_invocation: false`¹ | dropped, and reported² | `disable-model-invocation: true` | dropped, and reported² |
| `model-invocable: false`, something needs it there³ | preserved | (omit) | (omit)¹ | (omit) | (omit) | (omit) |
| `model-invocable: true` | preserved | (omit) | (omit)¹ | (omit) | (omit) | (omit) |
| `user-invocable: false` | preserved | `user-invocable: false` | dropped | dropped | dropped | `disable-slash-command: true` |
| `user-invocable: true` | preserved | (omit) | (omit) | (omit) | (omit) | (omit) |
| `license` | preserved | `license` | `license` | `license` | `license` | `license` |
| [`skills.load`](#skills-and-subagents) | preserved | first line of the body | first line of the body | first line of the body | first line of the body | first line of the body |
| [`skills.available`, `subagents`](#skills-and-subagents) | preserved | not written | not written | not written | not written | not written |
| [`compatibility`](#compatibility) | preserved | not written | not written | not written | not written | not written |
| `metadata` | preserved | `metadata` | `metadata` | `metadata` | `metadata` | `metadata` |
| unknown fields | preserved | dropped | dropped | dropped | dropped | dropped |
| `harness-overrides.<target>` | preserved | extra keys | extra keys | extra keys | extra keys | extra keys |

¹ Codex reads the policy from `agents/openai.yaml` in the skill's folder, never from `SKILL.md`. Mars creates that file only to turn implicit invocation off, because Codex allows it by default. When the skill ships its own `agents/openai.yaml` (for `interface` or `dependencies`), Mars keeps its other keys and sets only `policy.allow_implicit_invocation` to the effective invocation state (including `true` when an Agent or a skill keeps a `model-invocable: false` skill loadable there); a skill that leaves `model-invocable` out keeps its file as shipped. Mars 0.50 and older wrote `openai.yaml` beside `SKILL.md`, which Codex does not read; the next sync removes it.

² `agy` has no switch that keeps a skill away from the model: `description` stays and the model can still pick the skill. A `model-invocable: false` that OpenCode or Antigravity cannot express is a lost restriction, so sync warns about it (an `invocation` loss) when it installs the skill or its copy changes; `mars sync --verbose` lists it every time. While something keeps the skill loadable there³, nothing is lost and there is no warning. `user-invocable: false` is `disable-slash-command: true` on Antigravity: it leaves the slash-command list, and the model still uses the skill, which is what the field means.

³ An Agent or a skill needs the skill in that harness's folder as [`model-invocable`](#model-invocable) describes.

`skill-field-dropped` entries follow the same lossiness metadata model as agent compilation. Apart from that one restriction, a skill loses none, so nothing else prints by default. `--verbose` on `mars sync`, `mars upgrade` or `mars check` lists each dropped field per skill, and `Approximate` entries too. `compatibility` is the exception: it is [never listed](#compatibility).

---

## Skill Variants

A skill can provide harness-specific body overrides in a `variants/` subdirectory. Variants replace only the **instruction body** — the base `SKILL.md` frontmatter is always authoritative for metadata.

### Layout

```
skills/<name>/
  SKILL.md                          # base content (frontmatter + body)
  variants/
    claude/
      SKILL.md                      # body override for Claude harness
      opus/SKILL.md                 # body override for Claude + opus model
    codex/
      SKILL.md                      # body override for Codex harness
      gpt55/SKILL.md                # body override for Codex + gpt55 model
```

Recognized harness keys: `claude`, `codex`, `opencode`, `pi`, `agy`.

Model-level directories (`variants/<harness>/<model>/`) are indexed and validated but never selected: neither sync nor the launch bundle chooses a body by model.

### Compile-time projection (Mars)

When mars projects a skill to a native harness directory, it:

1. Copies the full skill tree, **excluding** the `variants/` subtree.
2. If a harness-level variant exists (`variants/<harness>/SKILL.md`), replaces the projected `SKILL.md` body with the variant's body.
3. Compiles the **base** frontmatter to harness-native fields.

The compiled native `SKILL.md` has: base frontmatter (lowered for target) + variant body (or base body if no variant).

Variant frontmatter is **not** used for metadata — it is ignored. Only the body of a variant file matters.

A variant's frontmatter still follows the YAML rules of a base `SKILL.md`, even though its values aren't used, because Mars has to tell it from the body. It must be a closed block holding a mapping, or nothing, with no duplicate keys, anchors or `...` marker ([file rules](schema-v1.md#file-rules)). A body that opens with a `---` line reads as frontmatter that never closes: put an empty block (`---`, `---`) above it, or start with other text. When a variant breaks these rules, `mars check`, `mars validate` and `mars sync` in the package that holds the variant fail with `skill.variant-invalid`, naming the file. In a package you depend on it is a warning instead, and the harness gets the base skill's body, so a base `model-invocable: false` still holds:

```text
$ mars sync
  warning: skill `planning` (from `base`): `variants/claude/SKILL.md` cannot be read (malformed YAML frontmatter: ...), so claude gets the base skill's text instead. Its author has to fix it, and `mars upgrade base` takes a newer release
```

### Launch-time selection (launch bundle)

`mars build launch-bundle` makes the same choice for each loaded skill: the body of `variants/<harness>/SKILL.md` when it exists and can be read, otherwise the base body (with a warning when the variant is broken). The bundle's `skills.loaded[].body` carries the selected body; `source_path` points at the base `SKILL.md`. Meridian composes that body into the agent's system prompt and does no variant selection of its own.

### Example

Source tree:

```
skills/my-skill/
  SKILL.md          # base: model-invocable: false
  variants/
    claude/
      SKILL.md      # Claude-specific instructions
    codex/
      SKILL.md      # Codex-specific instructions
```

After `mars sync`:

- `.mars/skills/my-skill/` — full fidelity, including `variants/`
- `.claude/skills/my-skill/SKILL.md` — Claude lowering of base frontmatter + claude variant body
- `.codex/skills/my-skill/SKILL.md` — Codex lowering of base frontmatter + codex variant body

A launch bundle for a Claude agent that loads `my-skill` carries the Claude variant body, with `skill_type` (from `metadata.type`) and other metadata from the base frontmatter.

---

## Canonical Store

`.mars/skills/` retains the universal schema — no lowering is applied here. Only native harness surfaces (`.claude/`, `.codex/`, etc.) receive harness-compiled frontmatter.

The launch bundle reads skills from `.mars/skills/`; Meridian gets skill content only through the bundle and never reads `.mars/skills/` itself on the launch path. Which skills an agent loads is decided by the agent profile's `skills:`, `--skill`, and the [`skills`](#skills-and-subagents) of the skills those load. The bundle carries each body as `.mars/skills/` has it, without the line a harness's copy opens with.

---

## Diagnostics

Mars reads every skill with the schema reader and emits diagnostics during `mars sync`, `mars check` and `mars validate`.
Field-loss diagnostics also surface via `mars check` and `mars init`, which run a
lossiness preview
against the project's configured managed targets.

| Code | Severity | Cause |
|---|---|---|
| `field.retired` | warning | A key Mars no longer reads (see [Retired fields](#retired-fields)); it links to what replaced it |
| `field.required` | error | `name` or `description` is missing or empty in a skill with frontmatter |
| `field.type` | error | A field has the wrong type, such as a non-string `metadata.type` or `model-invocable: yes` |
| `field.unknown` | info | An unknown field; it stays in the file and reaches no native file |
| `skill.claude-keys-moved` | info | Import moved Claude-only keys to `harness-overrides.claude` |
| `skill.claude-keys-conflict` | warning | A Claude-only key was dropped because `harness-overrides.claude` already sets it; the override's value wins |
| `skill.claude-keys-unmoved` | warning | Claude-only keys stayed in place because `harness-overrides` or `harness-overrides.claude` is not a mapping |
| `skill.no-frontmatter` | warning | A body-only skill |
| `skill-field-dropped` | warning | A field with no native equivalent was dropped from the native skill |
| `skill-kept-loadable` | info | A `model-invocable: false` skill is written model-invocable in the named targets, because the named Agents and skills need it (see [`model-invocable`](#model-invocable)) |
| `skill-ref.self` | warning | The skill names itself in [`skills`](#skills-and-subagents), which does nothing |
| `skill-ref.load-cycle` | error, warning | Skills load each other in a circle. An error in `mars check`, a warning in `mars sync` and `mars validate` |
| `skill-variant-unknown-harness` | warning | Unknown harness key under `variants/` |
| `skill-variant-missing-skill` | warning | Model variant directory has no `SKILL.md` |
| `skill.variant-invalid` | error, warning | A `variants/<harness>/SKILL.md` has frontmatter that breaks the rules for a base `SKILL.md`, or is not UTF-8. An error in your own package; a warning for a dependency's skill, whose base body is used |

A skill with an error fails `mars sync`, `mars check` and `mars validate` for its package before any content is written. `skill-field-dropped` and `skill-field-approximate` are warnings, not errors.
