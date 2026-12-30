# Writing and publishing a package

A package is a repository other projects add with `mars add`. This page takes a folder of agents
and skills to a tagged release, then covers the extras: plugin builds for harness marketplaces
and setup instructions for `meridian bootstrap`. To keep agents in one project without
publishing them, use [`.mars-src/`](project-items.md) instead.

## Lay out the package

```text
team-agents/
  mars.toml
  agents/reviewer.md
  skills/review-notes/SKILL.md
  mcp/<name>/mcp.toml          # optional: MCP servers
  hooks/<name>/hook.toml       # optional: hooks
  bootstrap/<doc>/BOOTSTRAP.md # optional: setup instructions
```

```toml
# mars.toml
[package]
name = "team-agents"
version = "0.1.0"
schema = 1
```

`schema = 1` is required: a package without it is refused (`manifest.schema-missing`). The agent
and skill files follow [schema v1](config/schema-v1.md). Mars finds `agents/`, `skills/`, `mcp/`,
`hooks/` and `bootstrap/` folders by convention, a few levels down from the root. A checkout that
declares `[package]` also installs its own agents and skills into its `.mars/` under the source
name `_self`, so `mars sync` then `mars agents show reviewer` shows what a consumer would get
without launching anything. Every `[package]` key (`description`, `license`, `requires-mars`,
`uses-providers`, `primary`, `tools`, `agents`) is in [`[package]`](config/mars-toml.md#package-optional).

An agent's name must be a valid file name on every platform (no `: * ? < > | " / \` and no reserved
Windows device names such as `CON`); Mars skips an agent that isn't, with an error.

### What a skill folder ships

From any skill folder — both nested `skills/<name>/` folders and flat root skills (`SKILL.md` at the package root) — only `.gitignore` and `export-ignore` rules decide what is skipped. Mars evaluates every covering `.gitignore` file (each `.gitignore` from the repository or package root down to the skill folder, plus any `.gitignore` inside the skill folder) with full gitignore semantics (negations, nested files, directory patterns):

- **Tracked and packaged files always ship:** files tracked in git always install and publish even if a `.gitignore` rule matches them — for example, `dist/run.js` added with `git add -f` while `dist/` is ignored. Every file in a clean git commit export also ships.
- **`export-ignore` keeps a file in your repository and out of the package:** mark it in a committed `.gitattributes`, for example `skills/writer/tests/ export-ignore`. Whoever installs the package from git or GitHub doesn't get it. A package installed from a local path still does.
- **Untracked files follow `.gitignore`:** both inside and outside git, untracked files that no covering `.gitignore` matches ship as part of the skill. Untracked paths matched by a covering `.gitignore` are skipped without being walked, so local environments such as `.venv/` or `node_modules/` listed in `.gitignore` never ship and Mars never follows symlinks inside them. A skill folder that is a submodule follows its own repository's `.gitignore` files. Project-local personal items in `.mars-src/` still install even when the project's `.gitignore` ignores their whole folder; covering `.gitignore` rules still filter untracked files inside them.
- **Installed copies follow the same rules:** runtime files created inside an installed skill, hook, or MCP server (such as `__pycache__/*.pyc` from running a Python script) do not mark the install modified or copy into linked targets when matched by a covering `.gitignore`. Any other new file counts as a local edit and Mars warns with the path and the `.gitignore` line that silences it; adding that line takes effect on the next `mars sync`.
- **Always:** `.git` is skipped as VCS metadata. Flat root skills keep `.gitignore` and skip Mars package-root metadata (`.mars`, `mars.toml`, `mars.lock`, and the `mars*.toml` config files).

### Links inside a package

A package can use symlinks to share one file or folder between items: an install writes a copy of
what the link points at, never the link itself.

```bash
ln -s ../../shared/style-guide.md skills/writer/style-guide.md
ln -s ../../shared/templates skills/writer/templates
```

Make each link relative, and keep its target inside the package's folder. It may point through other
links. Commit the target too: an install from GitHub or git copies only what a download of the commit
holds.

Some links can't be copied. An install from GitHub or git leaves such a link out and installs the
rest. An install from a local path reads your folder as it is, so it can differ:

| The link | From GitHub or git | From a local path | Fix |
| --- | --- | --- | --- |
| points at something that does not exist (a typo) | left out | left out of a skill; an error in a hook, MCP server or bootstrap doc | point it at a file you commit, or delete it |
| points at an ignored or `export-ignore`d file | left out | copied, while the file is in your folder | commit it (`git add -f` for an ignored file), or remove its `export-ignore` rule |
| leaves the package folder (`../../../shared` from a package in a subfolder) | copied, if the target is in the repository | an error | move the target into the package folder |
| is absolute (`/etc/hosts`, or a path into your own checkout) | left out | copied if the target is inside the package folder, else an error | make it relative |
| points at a folder that contains it, or at a chain of links that never ends | left out | an error | point it somewhere else |

`mars check` judges the files git tracks and the new ones it doesn't ignore, less those marked
`export-ignore`: what a download holds once you commit. It fails with one line for each of these
links, whether or not it is inside an item. If your tests need a broken link, mark their folder
`export-ignore` in `.gitattributes`.

```text
$ mars check
  ✗ [link-left-out] `skills/writer/notes.md`: its link points at something that does not exist
  ✗ [link-left-out] `skills/writer/shared`: its link leaves the package folder
  hint: a link must reach a file or folder inside the package folder, the only one a path install reads; point each one there or delete it
```

A user who installs a release with such a link gets one warning, on the sync that installs it,
naming your package, the item and the link. A link inside an item is missing from that item. A link
that is itself a skill or agent, or the whole `agents` or `skills` folder, means those items are not
installed; the rest of the package is. `mars check` and `mars sync` never follow a link in a folder
`.gitignore` lists, such as `.venv/`. A `.gitignore` that is itself a link is not read for rules, as in git.

## Check it, then release it

```text
$ mars check
  1 agents, 1 skills

  ✗ [package] `requires-mars` is not set, but `schema = 1` needs Mars 0.20.0: write `requires-mars = ">=0.20.0"`

  1 error(s) found
```

`mars check` validates the package as a consumer's sync would, and also checks the floor of
`requires-mars`: the oldest Mars that reads every key the package uses. `mars version` writes the
floor for you, bumps the version, commits, and tags:

```text
$ mars version patch
  [package] `requires-mars` is now ">=0.20.0": `schema = 1` needs Mars 0.20.0
v0.1.1
$ git tag
v0.1.1
$ mars check
  ✓ all checks passed
```

Consumers constrain versions by the `v`-prefixed semver tags this creates
([Installing and updating packages](packages.md#pin-update-and-bump-versions)). With CI that owns
tagging, `mars version patch --push --no-tag` bumps and pushes the branch and leaves the tag to
the pipeline, so a commit that fails checks is never tagged. `mars version minor`, `major` and
`X.Y.Z` work the same way; `--force` skips the check and is for emergencies.

`mars check` needs network to fetch the package's `[dependencies]`. To review a package in a
sandbox without it, run [`mars check --offline`](cli/commands.md#without-network): it passes or
fails on the package's own files and warns that skill, agent and model names from dependencies were
not checked.
`mars version` still runs the full check.

### Check a Claude plugin or marketplace

A Claude plugin needs no `mars.toml`: `mars check` reads it as `mars add` installs it, by its
`.claude-plugin/plugin.json`, and reports what the import changes or drops. A folder with a
`.claude-plugin/marketplace.json` is a marketplace, so `mars check` checks each plugin it lists in
this folder, read with the marketplace entry as `mars add --plugin` reads it. A marketplace that
lists its own folder (`"source": "./"`) checks like the plugin alone:

```text
$ mars check
  0 agents, 1 skills, 1 MCP servers
  source package validates for .mars/ canonical store and native harness targets

  ✓ all checks passed
```

With several plugins, each gets its own heading and verdict. An error in any of them fails the
check. A listed folder that is missing is an error too, as it is for `mars add`. A plugin the
marketplace points at in another repository is named and not fetched; check it in its own
repository:

```text
$ mars check
plugin `writer` (plugins/writer):
  0 agents, 2 skills
  source package validates for .mars/ canonical store and native harness targets

  ✓ all checks passed

plugin `reviewer`:
  ℹ plugin `reviewer` was not checked: it is in https://github.com/acme/reviewer, which `mars check` does not fetch; check it there
```

### What a checkout with `[package]` installs for itself

A checkout that declares `[package]` syncs its own agents and skills into `.mars/` under `_self`,
using Mars-native frontmatter; `.mars-src/` works independently and wins over a matching package
definition. Discovery takes the shallowest folder level that holds any agents or skills, so a nested
distribution such as `cw/` is ignored while shallower items exist, and becomes eligible if they all
disappear. A root `SKILL.md` takes the package's name. Keep generated targets in hidden folders
(`.codex`): a non-hidden target such as `out/native` can itself be discovered as input and
suppress a root `SKILL.md` on later syncs. If an unowned file sits where a self item must be
installed, the sync fails before changing anything, even with `--force`: move the file, then sync.
Don't delete authored sources or the lock to recover.

## Try it in a project before you release

In a project that consumes the package, point the dependency at your checkout instead of
the git source:

```bash
mars override team-agents --path ../team-agents
```

This writes `[overrides.team-agents]` to `mars.local.toml`, so nobody else's project changes. Edit
the package, run `mars sync`, and the project installs what is on disk. To return to the git
source, delete the table and sync.

## Name the agent people start with

If your package has one agent that leads the others, name it. Someone who installs the package
doesn't know which of its agents to open first:

```toml
[package]
name = "team-agents"
version = "0.2.0"
schema = 1
requires-mars = ">=0.56.2"

[package.primary]
agent = "lead"
```

Every `mars sync` works out the project's default agent again, so a teammate's clone gets it, and so
does a project that added the package with plain `mars add`. If a later release names another agent,
users move to it when they upgrade. To see what a project gets:

```bash
mars list --json | jq -c '.primary'
# {"agent":"lead","source":"team-agents"}
```

- The name is the agent's file name: `agents/lead.md` is `lead`, whatever its `name:` says.
- Name an agent your package ships, not one from a dependency. `mars check` fails on any other name,
  so a typo or a deleted agent doesn't reach a release.
- Only the packages a user added count, not the ones those depend on. If several name an agent, the
  first supplies the default: the project's own `[package]`, then the project's packages in
  `mars.toml` order (`[dependencies]`, then `[local-dependencies]`), then the
  [user level](cli/user-level.md)'s. It is the
  [order that decides who installs a name](packages.md#when-two-packages-ship-the-same-name).
- A user who renamed the agent gets it under their name for it. One who replaced it with their own
  agent of the same name, in the project's `.mars-src/` or in `~/.mars/.mars-src/`, starts in their
  copy.
- A package is skipped, and the next one supplies the default, when a filter leaves its agent out or
  another package has the name. An agent the user excluded is skipped even if they have their own of
  that name.
- Mars itself starts nothing. A program that starts agents reads the name from
  [`mars list --json`](cli/json-output.md#the-agent-a-project-starts-with), and the user's own
  setting there comes before any package's.
- Mars before 0.56.2 ignores the table, so its users get no default. `mars version` writes the
  `requires-mars` it needs. The older `primary-agent` key still works and is
  [deprecated](config/retired-keys.md#package-primary-agent).

## Declare that you depend on Meridian's skills

If an agent lists a skill that Meridian itself supplies (named `<skill>__meridian`), declare the
provider so the reference is valid on a machine without Meridian:

```toml
[package]
uses-providers = ["meridian"]
```

The rest of what `uses-providers` does is in
[Provided skills and `uses-providers`](config/mars-toml.md#provided-skills-and-uses-providers).

## Add your skills to a dependency's agents

When your skills belong on an agent another package ships, don't copy the agent. Name it in your
`mars.toml`, and everyone who installs your package gets it extended:

```toml
[package.agents.kb-lead]
append-instructions = ["...", "Record what a chapter establishes with `/story-memory`."]

[package.agents.kb-lead.skills]
load = ["...", "story-memory"]
```

`"..."` keeps what the agent and other packages already have.
[Extend a dependency's agent](config/mars-toml.md#extend-a-dependencys-agent-packageagentsname) has the
rules for names, for several packages extending one agent, and the `requires-mars` it needs.

## Ship a skill with what it needs

Someone can install one skill of your package (`mars add … --skills release`). If it relies on another
skill or on an agent, name them in its frontmatter, and the skills are installed with it:

```yaml
# skills/release/SKILL.md
skills:
  load: [commit-style]
subagents: [release-checker]
```

This needs `requires-mars = ">=0.56.14"`, which `mars version` writes. An agent is only offered, never
installed for a skill, so tell users of a single skill to add it too. What each key does is in
[`skills` and `subagents`](config/skill-compilation.md#skills-and-subagents).

## Rename a dependency's skill for your users

If `base`, which your package depends on, ships a skill `planning` that is likely to share its name
with another package's, only one of the two installs in your users' projects. Rename it once in your
package, so that no user has to:

```toml
[dependencies.base]
url = "https://github.com/acme/base"
version = "^1.0"
rename = { "skills/planning" = "skills/base-planning" }
```

Every project that depends on your package now installs that skill as `base-planning`, and `base`'s
own agents follow. In your agents, write `skills: [base-planning]`, so the name still means `base`'s
skill in a project that also has another `planning`.

- A user's own `rename` of the skill wins over yours, and so does the `rename` of a package nearer
  their project. Your agents follow the name it ends up with.
- If the new name is taken, that is [an ordinary clash](packages.md#when-two-packages-ship-the-same-name):
  one installs, and the user is warned about the other.
- A name that can't install everywhere is ignored, and the next package's `rename` or the skill's own
  name applies. Your users are warned on every sync until you fix it or they rename the item themselves. That is a name your package already gives another skill (the first in
  the file counts), an empty one, a path outside `.mars/`, a name with a character
  Windows refuses (`:`) or longer than 250 bytes, and one that ends in `__` and a lowercase word
  (`x__meridian`), which is kept for the skills of a program that starts Mars.
- Only the name counts. `skills/team/x` installs as `x`, with the same warning that the folder isn't
  used.
- Only your package's agents can bring the skill in by the new name. An agent of another package that
  names `base-planning` finds it if it is installed, but doesn't add it to a project that left it out.
- Mars 0.54.0 and earlier ignore your rename and warn that your agents name a missing skill. Set
  [`requires-mars = ">0.54.0"`](config/mars-toml.md) if your agents need it.

Agents are renamed the same way (`"agents/reviewer.md" = "agents/base-reviewer.md"`). Hooks and MCP
servers can't be renamed.

## Ship model aliases without agents or skills

A package does not need agents or skills if it ships something else a consumer can receive:
exported hooks, MCP servers, bootstrap docs, model aliases (`[models.*]`), or `[dependencies]`
it passes on. Putting shared model aliases in their own package lets teams update model routing
once without bumping or releasing agent profiles alongside it.

```toml
# mars.toml
[package]
name = "team-models"
version = "0.1.0"
schema = 1
requires-mars = ">=0.20.0"

[models.fast]
model = "claude-haiku-4-5"

[models.deep]
match = ["claude-opus-*"]
```

Check and release it the same way:

```text
$ mars check
  0 agents, 0 skills, 2 model aliases
  source package validates for .mars/ canonical store and native harness targets

  ✓ all checks passed
```

When a consumer adds `team-models` directly or through another package's `[dependencies]`,
`mars sync` merges its aliases into the lock's `dependency_model_aliases`, where
`mars models resolve` and agent launches read them:

```text
$ mars add my-org/team-models
$ mars models resolve deep
Alias:    deep
Source:   dependency
Harness:  claude (auto-detected)
Provider: Anthropic
Mode:     auto-resolve
Match:    claude-opus-*
Resolved: claude-opus-5-6
```

Every package alias must declare routing (`model` or `match`); an entry with only a `note` fails
`mars check` and any consumer's `mars sync`. Installing any package that defines aliases removes
the six built-in aliases (`opus`, `sonnet`, `haiku`, `codex`, `gpt`, `gemini`); see
[Define an alias](config/choosing-models.md#define-an-alias).

## Ship setup instructions (bootstrap docs)

Bootstrap docs are read-only markdown that `meridian bootstrap` gives an agent so it can walk a
user through first-time setup. They are prompt context, never executed.

### Two tiers

Bootstrap docs come from two sources, loaded in this order:

1. **Skill-level** — `skills/<name>/resources/BOOTSTRAP.md` in a source package
2. **Package-level** — `bootstrap/<doc-name>/BOOTSTRAP.md` in a source package

#### Skill-level bootstrap docs

Place a `BOOTSTRAP.md` inside a skill's `resources/` directory:

```
skills/my-skill/
  SKILL.md
  resources/
    BOOTSTRAP.md       # setup instructions specific to this skill
    other-resource.md  # other skill resources, unaffected
```

During `mars sync`, skill-level bootstrap docs copy to native harness directories alongside other skill resources:

```
.mars/skills/my-skill/resources/BOOTSTRAP.md       # canonical
.claude/skills/my-skill/resources/BOOTSTRAP.md     # native copy
.codex/skills/my-skill/resources/BOOTSTRAP.md      # native copy
```

This makes skill-level bootstrap docs visible to standalone mars users who read skill directories directly.

#### Package-level bootstrap docs

Place a `BOOTSTRAP.md` inside a named subdirectory of `bootstrap/`:

```
bootstrap/
  image-generation/
    BOOTSTRAP.md       # e.g. instructions to enable image_generation in ~/.codex/config.toml
  workspace-setup/
    BOOTSTRAP.md       # e.g. instructions to configure workspace roots
```

During `mars sync`, package-level bootstrap docs sync to `.mars/bootstrap/`:

```
.mars/bootstrap/image-generation/BOOTSTRAP.md
.mars/bootstrap/workspace-setup/BOOTSTRAP.md
```

Package-level bootstrap docs are **not** copied to native harness directories. They are consumed by Meridian at launch time only.

#### Manifest-declared bootstrap docs

A plugin manifest (JSON, such as `.claude-plugin/plugin.json`) can declare bootstrap docs instead of relying on `bootstrap/<doc-name>/BOOTSTRAP.md` discovery:

```json
{
  "bootstrapDocs": ["./docs/global-auth"],
  "bootstrap_docs": ["./docs/workspace-setup"]
}
```

`mars.toml` has no bootstrap field: `[package.bootstrap]` is not read: an unknown key like any other, which `mars check` and `mars validate` show as `Info`. Top-level `bootstrapDocs` or `bootstrap_docs` keys in `mars.toml` are unknown tables too. Put the doc in `bootstrap/<doc-name>/BOOTSTRAP.md`.

Each path points to either:

- a bootstrap doc directory containing `BOOTSTRAP.md`
- a bootstrap container directory with child doc directories

### Writing a BOOTSTRAP.md

A bootstrap doc is plain markdown. Write it as instructions for an agent to follow when helping a user set up their environment.

Good bootstrap docs:
- Explain what needs to be configured and why
- Include the exact file paths, config keys, and values to check or set
- Note what the agent should verify before making changes (e.g. "check if X is already enabled")
- Give the agent enough context to explain the change to the user

````markdown
# Image Generation Setup

This skill requires `image_generation` to be enabled in your Codex configuration.

## Steps

1. Check `~/.codex/config.toml` for an `[capabilities]` section.
2. If `image_generation` is not set to `true`, prompt the user to enable it.
3. After the user confirms, add or update:
   ```toml
   [capabilities]
   image_generation = true
   ```
4. Confirm the change was saved.
````

## Build plugins for harness marketplaces

Mars can turn a publishable agent package into committed plugin artifacts for Claude, Codex, Grok, OpenCode and Antigravity. The generated files contain the package's published items plus the dependency graph selected by its filters, renames and visibility rules.

### Configure the plugin

A plugin package needs `[package]` and `[plugin]` tables:

```toml
[package]
name = "example-agents"
version = "1.0.0"
description = "Example agents and skills"
authors = ["Example Maintainer <maintainer@example.com>"]
homepage = "https://example.com/agents"
repository = "https://github.com/example/example-agents"
license = "MIT"
schema = 1
requires-mars = ">=0.20.0"

[plugin]
dir = "plugin"
name = "example-agents"
marketplace = "example-agents"
description = "Example agents and skills"
harnesses = ["claude", "codex", "grok", "opencode", "agy"]
```

All `[plugin]` fields are optional. The output directory defaults to `plugin`, identity
and marketplace default to `[package].name`, description defaults to the package
description, and every harness Mars supports is selected by default. A harness added in a later Mars release joins the default, so a package without `harnesses` starts building for it on its next release; list `harnesses` to opt out. See the
[`mars.toml` reference](config/mars-toml.md#plugin-optional) for field and naming rules.

To make Claude marketplace installs serve the release tag instead of whatever `main` holds,
set `marketplace-repository = "owner/repo"` in `[plugin]`. The generated
`.claude-plugin/marketplace.json` then lists the plugin as a `git-subdir` source at
`v<[package].version>`. The ref is read from `mars.toml` at build time, so `mars version`
writes the new tag's ref into the release commit. Install from that catalog fails until the tag
is pushed.

Build the configured output with:

```bash
mars build plugin
```

Mars writes up to three trees under the configured directory:

```text
plugin/
  claude/    # Claude, Codex, Grok
  opencode/  # OpenCode
  agy/       # Antigravity
  .mars-plugin.json
```

Each tree also holds a `.mars-provenance.json` that says
[where its items come from](#trace-an-item-to-its-repository).

A configured build also writes the Claude marketplace catalog and the root
OpenCode `package.json`; Antigravity has no package-root catalog file and installs
directly from `plugin/agy/` or `https://github.com/<owner>/<repo>/tree/<branch>/plugin/agy`
with `agy plugin install`. Mars records ownership and file hashes in the sentinel; it
refuses to replace an unowned non-empty output or conflicting root file.

For CI or inspection, `mars build plugin PATH --out <dir>` writes only the owned nested
tree and sentinel. It does not write package-root catalogs or `package.json`, and it can
build a package without `[plugin]`.

### Trace an item to its repository

Someone who installs the plugin gets one tree and no `mars.lock`, and a skill in it may come from
a dependency instead of your package. Set `[package].repository` so they can find your source: the
build writes it to every plugin manifest, the Claude marketplace entry and both OpenCode
`package.json` files.

For the items inside, each tree carries a `.mars-provenance.json` at its root:

```json
{
  "schema_version": 1,
  "package": "example-agents",
  "packages": {
    "example-agents": {
      "version": "1.0.0",
      "repository": "https://github.com/example/example-agents"
    },
    "meridian-base": {
      "version": "0.29.1",
      "repository": "https://github.com/haowjy/meridian-base",
      "commit": "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    }
  },
  "items": {
    "agents/reviewer": "example-agents",
    "skills/intent-modeling": "meridian-base"
  }
}
```

To find where a misbehaving skill is maintained, look up `skills/<name>` in `items`, then that name
in `packages`:

```bash
jq '.packages[.items["skills/intent-modeling"]]' plugin/claude/.mars-provenance.json
```

- `package` names the package the plugin was built from. A dependency is named by its key in
  `[dependencies]`.
- `items` lists the agents, skills, hooks (`hooks/<name>`) and MCP servers (`mcp/<name>`) in that
  tree under the names they ship with, after any rename. OpenCode agents are listed too, though that
  tree holds them in `index.mjs`.
- A Git dependency's `repository` is the one Mars fetched it from, as an `https://` address without
  credentials, and `commit` is the exact commit.
- A dependency read from a folder (`path = ...`) has no commit, and a `repository` only when its own
  `[package]` sets one. Your package has no `commit` either, because the build runs before the
  release commit exists; use its `version` to find the release tag.
- Anything unknown is left out.

### Skills for some agents only

A skill with `model-invocable: false` is hidden from the model in the built plugin (OpenCode and
Antigravity cannot hide one), unless an agent the plugin ships lists it under `skills.load` or
`skills.available`. Then every tree leaves the restriction out, because a harness could not load a
hidden skill for the agent. The
rule covers the agents and skills of the package and of the dependencies built into the plugin.
`mars build plugin --verbose` names each such skill and the agents that list it. See
[`model-invocable`](config/skill-compilation.md#model-invocable).

### OpenCode agents

The OpenCode tree registers each published agent through the plugin `ctx.agent` API as
`<plugin>:<agent>`, lowered the way `mars sync` lowers `.opencode/agents/<name>.md`. OpenCode's
agent record has no skills field, so both `skills.load` and `skills.available` reach it as
`<plugin>:<skill>`-prefixed body guidance; the plugin's skills are available to it by
OpenCode's default allow, unless the agent's own `permission` denies them. Permission keys are
translated to the plugin API's spellings (`bash` → `shell`, `task` → `subagent`, `write` and
`patch` → `edit`). The agent's `mode` defaults to `all` so the `subagent` tool can spawn it.

An OpenCode agent gets a model only when its `model:` names an alias in the package's own
`[models]` that sets `harness = "opencode"` and a fixed `model` with a provider prefix:

```toml
# mars.toml
[models.oc-sonnet]
harness = "opencode"
model = "anthropic/claude-sonnet-4-5"
```

```yaml
# agents/reviewer.md frontmatter
model: oc-sonnet
```

Any other `model:` (an alias the package doesn't define, an alias with `match` patterns instead
of a fixed `model`, an id without a provider prefix, an alias for another harness) registers
the agent without a model, and OpenCode runs it on the user's default model. The build reports
this as a `plugin-model-default` info diagnostic, not a warning. This is deliberate: the same
model may reach a user through Anthropic, OpenRouter, opencode-go or another provider, and Mars
can't know which one that user has.

### Agent models

A Claude tree takes `model:` when it names a package alias that resolves in one of two ways:

- The alias is `opus`, `sonnet` or `haiku` and targets Claude. The tree writes the name as is.
  Mars's builtin `opus`/`sonnet`/`haiku` aliases count only when
  no `[models]` table exists anywhere in the dependency graph: any package or dependency that
  defines `[models]` replaces the builtins, so define the alias yourself in that case.
- The alias targets Claude and is pinned to a fixed `model`. The tree then writes that id.

Grok shares the Claude tree and loads its `agents/*.md` files. Codex plugins don't load agents
(the build warns `plugin-agents-impossible`), though a Codex-only build still writes
`plugin/claude/agents/*.md` in the shared tree.

#### Fallback models

When the default of an agent's [list of models](config/agent-profiles.md#models) doesn't run on
the tree's harness, the build takes the first backup, in list order, whose model does, using the
same test as above. It writes that model and applies that entry's settings (`effort`, `sandbox`,
`approval`, `network`) with the precedence of
[model policies](config/schema-v1.md#model-policies). An agent with `models: [terra, luna,
sonnet]` (`terra` a GPT alias), where `sonnet` has `effort: medium`, therefore comes out as
`model: sonnet` and `effort: medium` in the Claude tree, and with no model in the OpenCode tree.
The older `model: terra` with the rules `terra`, `luna`, `sonnet` is the same list.

- Entries are tried in the order of the one list that launch uses, model IDs as well as
  aliases, although only an alias that the package defines can run in a tree. An entry with
  `no-fallback: true` is skipped, and so is a `model-glob` rule, which is never an entry. `when`
  is guidance for the caller, so it neither selects nor excludes an entry.
- An agent with no default gets none: fallbacks replace a model that can't run, they don't
  add one.
- The package author's own `[agents.<name>]` overlay applies, `models` included.
- When no rule fits, the agent gets the harness default and the `plugin-model-default`
  info above. When a rule does, the build reports one `plugin-model-fallback` info per tree
  naming each agent and the alias it took; `--verbose` or `--json` shows it.

### MCP server files

A server may ship its own files beside `mcp.toml` and name them with
`${MARS_MCP_DIR}`:

```toml
# mcp/echo/mcp.toml
visibility = "exported"
command = "node"
args    = ["${MARS_MCP_DIR}/server.js"]
```

As with hooks, only an `exported` server reaches consumers, so a plugin build
ships nothing for a `local` one.

Each tree receives the whole `mcp/echo/` directory for a server that names the
token. The Claude/Codex/Grok tree writes
`${CLAUDE_PLUGIN_ROOT}/mcp/echo/server.js`, the Antigravity tree writes
`${PLUGIN_ROOT}/mcp/echo/server.js` in `mcp_config.json`, and the OpenCode tree keeps
`${MARS_MCP_DIR}` in `mcp.json` so its `index.mjs` can resolve the path at
runtime. Entries that do not use the token are written unchanged and ship no
directory.

### Remote MCP servers

A server with `url` (and optional `headers`) instead of `command` ships as a remote
entry: `type: http` in the Claude/Codex/Grok tree, `type: remote` in the OpenCode `mcp.json`, and without `type` in the Antigravity `mcp_config.json`. It has no directory to install.
An env header becomes `prefix${VAR}` (`prefix{env:VAR}` for OpenCode, whose
`index.mjs` resolves it at runtime and drops a header whose variable is unset).
Codex 0.164.0 passes `${VAR}` in the shared Claude tree literally, so the build warns
once per env header when Codex is a target.

### MCP environment variables

The shared Claude tree is consumed by Claude, Codex, and Grok. A same-name pass-through:

```toml
[env]
TOKEN = { from = "env", var = "TOKEN" }
```

becomes `"env_vars": ["TOKEN"]`, which all three verified binaries accept. A renamed
mapping such as `TOKEN = { from = "env", var = "OTHER_TOKEN" }` remains
`"env": {"TOKEN": "${OTHER_TOKEN}"}` for Claude compatibility. Codex 0.164.0 passes
that value literally, so the plugin build warns once for the affected server.

### Hooks in a plugin build

A hook that declares `[hooks]` in its `hook.toml` renders for every tree whose harness supports
hooks:

- The Claude/Codex/Grok tree gets `hooks/hooks.json`, cut down to what Codex can parse, since Codex
  reads that file too.
- The OpenCode tree gets the TypeScript adapter `mars sync` writes to
  `.opencode/plugins/mars-<name>.hooks.ts`, placed in the hook's directory and loaded by `index.mjs`
  next to the hook's `opencode.ts` native hook, if it has one.
- The Antigravity tree gets a keyed `hooks.json` at the plugin root for native Antigravity hooks
  (`[targets.".agy"]`, see [Antigravity hooks](config/mcp-and-hooks.md#antigravity-agy)), which
  `agy` runs directly. Translated `[hooks]` need `mars hook run` at runtime, so they are left out
  of the `agy` plugin tree with a `plugin-agy-translated-hooks` warning; `mars sync` to `.agy`
  still translates them.

For each hook that gets nothing in a tree (no native hook, and `[hooks]` render nothing
there), the build warns `plugin-native-hook-dropped` and names the harnesses that lose it. Inside a plugin build, `${MARS_HOOK_TARGET}` is
`plugin` in the Claude tree, `.opencode` in the OpenCode tree, and `.agy` in the Antigravity tree, in native hooks and generated
adapters alike. A hook file may not be named like the generated adapter (`mars-<name>.hooks.ts`);
the build fails. Events the adapter cannot carry are reported as `hook-event-skipped`.

Native hooks, tokens, and the drop codes are in
[Plugin builds](config/mcp-and-hooks.md#plugin-builds) and
[Declaring Hooks in a Package](config/mcp-and-hooks.md#declaring-hooks-in-a-package).

### Check before release

Run `mars check` before building or releasing. In addition to source validation, it
reports configured plugin output that is missing, stale, hand-edited, skipped, or in
conflict with a package-root generated file. It also warns when:

- `[package].requires-mars` allows a Mars older than the package's floor (0.20.0, the first that
  keeps `[plugin]` in a `schema = 1` package);
  this is an error, and `mars version` raises it;
- plugin-only package or `[plugin]` metadata is invalid, including an unknown harness;
- generated output records a different package version;
- generated output was built by a different Mars version, which may write different files
  for the same inputs.

`mars check` does not rebuild output. Use `mars build plugin`, review the resulting diff,
and run the check again.

### Release

For package repositories, release with:

```bash
mars version patch
# or: mars version minor | major | X.Y.Z
```

When `[plugin]` is configured, `mars version` stages the plugin at the new version,
updates `mars.toml` and `CHANGELOG.md`, publishes the generated directory and root files,
and commits them together. A failed build or release step rolls the touched paths back.
Use `--no-plugins` only as an escape hatch when intentionally releasing without rebuilding
configured plugin output; `mars check` will continue to report stale or skipped output.

To let CI own the tag, run `mars version patch --push --no-tag`. It bumps, rebuilds the
plugin, commits and pushes the branch without a tag; CI runs its checks on that commit and
creates the tag and release only if they pass, so a broken commit is never tagged.

After pushing a plugin-carrying release, install it with each harness's own plugin command from the pushed repository and check that the agents and skills load.
