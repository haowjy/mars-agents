# Installing and updating packages

A package is a git repository or folder that holds agents, skills, MCP servers or hooks. This page
covers adding one, installing only part of it, seeing what you got, pinning and updating versions,
keeping CI exact, removing one, and what happens when two packages ship the same name. Start with [Getting started](README.md) if
`mars init` is new to you.

## Add a package

```bash
mars add haowjy/meridian-base          # GitHub owner/repo
mars add haowjy/meridian-base@^0.35     # with a version constraint
mars add gitlab:group/subgroup/repo           # GitLab, subgroups included
mars add git@example.com:org/repo.git         # any git URL
mars add ../my-team-agents                    # a local folder
mars add ../monorepo --subpath packages/agents
mars add anthropics/skills --plugin document-skills   # one plugin of a Claude marketplace
```

`mars add` writes a `[dependencies.<name>]` entry to `mars.toml` and syncs. The name comes from
the source (`meridian-base`; `<repo>/<plugin>` for a plugin), and every later command uses it. A
`--plugin` or `--subpath` takes exactly one source. Archive and single-file download URLs are not
sources. Every field of the entry is in [`mars.toml`: `[dependencies]`](config/mars-toml.md#dependencies).

A local path is stored as you typed it, relative to `mars.toml`. Use a path for a package you are
editing; use a git source for one you only consume.

## Install only part of a package

Say you want the skills of `team-agents` but not its agents:

```bash
mars add ../team-agents --only-skills
```

```toml
[dependencies.team-agents]
only_skills = true
path = "../team-agents"
```

Run on a package with one agent and one skill, it installs `skills/review-notes` and nothing else.
Run `mars add` again with a different filter and the filter is **replaced**, not added to:

```text
$ mars add ../team-agents --agents reviewer
  dependency `team-agents` already exists — updated
  filters changed: only_skills=true → agents=[reviewer]
```

Or take named skills, or everything but a few items. Here `team-agents` also has a `tester` agent
and a `style-guide` skill:

```text
$ mars add ../team-agents --skills style-guide
  added dependency `team-agents`
  + skills/style-guide (skill)

$ mars add ../team-agents --exclude tester
  dependency `team-agents` already exists — updated
  filters changed: skills=[style-guide] → exclude=[tester]
  + agents/reviewer.md (agent)
  + skills/review-notes (skill)
```

| Flag | Installs |
|---|---|
| `--agents a,b` / `--skills a,b` | Only the named agents and skills, plus the skills those agents declare |
| `--only-agents` | All agents and the skills they declare |
| `--only-skills` | All skills, no agents |
| `--exclude a,b` | Everything except these |

Filters need exactly one source, and `--only-skills` can't be combined with `--agents`. Reasons
and the full rules are in [Filter mode rules](config/mars-toml.md#filter-mode-rules). Filter
because Mars installs a package whole by default, so an unwanted agent shows up in every harness
you link.

## Install from a repository that isn't a Mars package

A repository needs no `mars.toml`: Mars reads the `agents/` and `skills/` folders at its root, and
Claude plugins and marketplaces. When the files sit elsewhere, such as under a hidden folder, which
Mars skips, name the folder with `--subpath`:

```text
$ mars add ../toolbox
  added dependency `toolbox`
  warning: `toolbox` has no agents, skills, hooks or MCP servers at its root, so nothing is installed from it; ...
$ mars remove toolbox
$ mars add ../toolbox --subpath .opencode
  added dependency `toolbox/.opencode`
  + agents/auditor.md (agent)
```

Each harness gives some keys its own meaning, so Mars guesses which one the files were written for
(their **dialect**) and translates them. Check the guess:

```text
$ mars validate
  info[package-translated]: package `toolbox/.opencode` is read as opencode: 1 file translated
```

If it is wrong, name the dialect on the dependency, then run `mars sync`:

```toml
[dependencies."toolbox/.opencode"]
path = "../toolbox"
subpath = ".opencode"
dialect = "opencode"
```

What only one harness can read stays with that harness. An OpenCode agent's `permission` map, for
one, reaches `.opencode` alone; to restrict it elsewhere, [add a tool rule](agent-settings.md) under
`[agents.<name>.tools]`. The accepted dialects and what each translates are in
[Dialect](config/mars-toml.md#dialect).

## See what you installed

```bash
mars list                                        # names and descriptions
mars list --status                               # source, version, and ok / modified / missing
mars list --source team-agents --kind skills     # one package's skills (or --kind agents)
mars why review-notes                            # which package ships it, and who requires it
mars agents list                                 # where each agent runs; --source, --mode
mars skills list --type reference                # skills by metadata.type; --source
```

```text
$ mars list --status
SOURCE       ITEM                 VERSION  STATUS
team-agents  agents/reviewer.md   -        ok
team-agents  skills/review-notes  -        ok

$ mars why review-notes
review-notes (skill)
  provided by: team-agents@-
  installed at: skills/review-notes
  required by:
    agents/reviewer.md
```

A `-` version is a local folder, which has none.

## Pin, update and bump versions

A package that tags releases with `v1.2.3` can be constrained: `^1.0` (any 1.x), `~1.2` (1.2.x),
`>=0.5.0`, `=1.2.3`, or a branch or commit. Without one, Mars locks the newest version at the first
sync and keeps `mars.lock` until you upgrade. `mars sync` never moves a locked version, so a
teammate's sync installs what you tested.

```text
$ mars outdated
SOURCE       LOCKED  CONSTRAINT  UPDATEABLE  LATEST
team-agents  v0.1.0  ^0.1        v0.1.0      v0.2.0
```

`LATEST` is newer than `UPDATEABLE` because `^0.1` excludes 0.2.0, as semver says for 0.x
versions. `mars upgrade` moves only within the constraint; `mars upgrade --bump` also rewrites the
constraint to the newest tag:

```text
$ mars upgrade --bump
  moved      team-agents v0.1.0 → v0.2.0
```

```toml
[dependencies.team-agents]
url = "github.com/you/team-agents"
version = "v0.2.0"      # was "^0.1"
```

`--bump` writes the exact tag, so the constraint stays tight; loosen it by hand to `^0.2` if you
want patch updates later. `mars upgrade team-agents` upgrades one dependency; with no name it
upgrades all. Path sources have no version and are never upgraded. All constraint forms and how
the lock moves are in [Version Constraints](config/mars-toml.md#version-constraints).

To see what a command would change before it writes anything, add `--diff`:

```text
$ mars upgrade --diff
  ~ agents/reviewer.md (agent)
  ~ .claude/agents/reviewer.md (native agent)

  would update  1 items
  would emit   1 native agents
  would move team-agents v0.1.0 → v0.1.1
```

`mars sync --diff` does the same for a sync, such as after you edit `mars.toml`.

### Fail CI when the lock is out of date

In CI, install exactly what the lock says, fail if it would change, and fail on warnings:

```bash
mars sync --frozen
mars validate --strict
```

`--frozen` still installs on a fresh clone with no `.mars/`, because that changes nothing in the
lock. It stops with exit 2 and installs nothing when `mars.lock` no longer matches your config:

- a package would resolve to a version other than the locked one, or has none
- an item (agent, skill, hook or MCP server) would be added, removed, or installed with other content
- `mars.toml` no longer names a target Mars installed in. This includes a hook's or MCP server's
  target you moved to `mars.local.toml`

It does not compare the copies in each target, or the hook and MCP entries in their config files,
because those can differ from one machine to the next. So a target you add to `mars.toml` can pass:
the run installs into it and updates `mars.lock`. Run `mars sync` after you change `targets` and
commit the lock. If the run fails, do the same: see
[Stale lock after dependency changes](troubleshooting.md#stale-lock-after-dependency-changes).

Without `--strict`, [`mars validate`](troubleshooting.md#mars-validate) exits 0 on warnings,
such as an agent naming a skill that nothing ships.

## Remove a package

```text
$ mars remove team-agents
  removed dependency `team-agents`
  - agents/reviewer.md (agent)
  - skills/review-notes (skill)
  - .claude/agents/reviewer.md (native agent)
```

It drops the `[dependencies.team-agents]` entry and deletes what Mars installed from it, leaving
your own files alone. The name is the dependency's key in `mars.toml`, not its URL.

## When two packages ship the same name

If `strict` and `team-agents` both ship an agent `reviewer`, Mars installs one and leaves the other
out. The one that stays comes from, in this order:

1. your own `.mars-src/`,
2. the package nearest your project: one in your `mars.toml` before one that only another package
   depends on,
3. the package listed first in `mars.toml`,
4. the package whose name in Mars (its `[dependencies]` key, or the name `mars list` gives it) sorts
   first.

The first sync that leaves an item out warns, with what to do about it. Later syncs stay quiet unless
the reason changes:

```text
  warning: agent `reviewer` from team-agents is not installed here: `strict` also provides it. Under `[dependencies.team-agents]` in mars.toml, `rename` it to keep both, or `exclude` it to silence this
```

Any agent that names `reviewer`, whichever package it comes from, gets the installed one. So the
packages' own agents also use a skill or agent you put in your `.mars-src/`. If both
packages install the same content, you lose nothing and Mars says nothing. The same file with different
`[package.tools]` rules, or naming a skill one package renamed, is not the same content. `mars list` shows what was
left out under NOT INSTALLED HERE, and `mars why reviewer` gives the reason.

A program that starts Mars, such as Meridian, can ship skills of its own, and its skill beats a
package's skill of the same name. Its skills go only to some targets (`.agy`), so a project that also
links `.claude` gets no copy there, and the sync says so:

```text
  warning: skill `planning` from base is not installed here: meridian provides it, but not to `.claude`, so no copy is installed there. Under `[dependencies.base]` in mars.toml, `rename` it to keep both, or `exclude` it to silence this
```

Rename the package's skill as shown below, and every target gets it under the new name, `.claude`
included.

To install the other one instead, move its entry up in `mars.toml`, or exclude the one you don't
want. To keep both, rename one by its path inside its package:

```toml
[dependencies.team-agents.rename]
"agents/reviewer.md" = "agents/team-reviewer.md"
```

After a sync, `strict` keeps `reviewer` and the other installs as `team-reviewer`.
`team-agents`'s own agents follow the new name; every other agent that names `reviewer`, yours
included, keeps `strict`'s. To use the renamed one in your own agent, write `team-reviewer` there.
Only the name counts: `reviewer = "team-reviewer"` does the same, and another folder
(`"custom/team-reviewer.md"`) isn't used.
To leave out `team-agents`'s copy without the
warning:

```toml
[dependencies.team-agents]
exclude = ["reviewer"]
```

A package can also rename its own dependency's items
([Rename a dependency's skill for your users](publishing.md#rename-a-dependencys-skill-for-your-users)),
so `mars list` can show a name you didn't choose: `base-planning` for `base`'s `planning`. A `rename`
in your own `mars.toml` for the same item wins, and the agents that used the package's name follow
yours. If several packages rename one item, the first in the order above decides. The item installs
once, under one name.

A package that only another package depends on has no entry to write these in. Add it to
`mars.toml` under the name the warning gives, with its `url` or `path`, and put `rename` or
`exclude` there. An entry installs the whole package; to add nothing but the renamed item, pick it
too: `skills = ["planning"]`. Hooks and MCP servers follow the same order but can only be excluded, not renamed;
exclude a server by its path, `exclude = ["mcp/context7"]`.
To use a server of your own instead of either package's, put it in `.mars-src/mcp/`.

To rename an installed item, `mars rename` writes the table and syncs:

```text
$ mars rename agents/tester.md agents/test-writer.md
  renamed agents/tester.md → agents/test-writer.md
  + agents/test-writer.md (agent)
  - agents/tester.md (agent)
```

The new name must be free, and the item must be as the last sync left it; otherwise the command fails
and changes nothing ([`mars rename`](cli/commands.md#mars-rename)).

When nothing else in your project installs under the old name, every agent that names it follows
the rename. Your project's agents follow the renames in your `mars.toml` and in your packages, never
the ones at your [user level](cli/user-level.md), so a teammate gets the same agents.

In a clash, `mars rename agents/reviewer.md agents/strict-reviewer.md` renames the installed
winner (`strict`), so `team-agents`'s copy then installs as `reviewer`. To rename the left-out
copy instead, write `[dependencies.team-agents.rename]` in `mars.toml` as shown above. If config
names a renamed agent (`[agents.reviewer]`, `[settings.meridian.fanout].agents`) and nothing else installs under that
name, each sync warns `config-rename-dangle` with the file and the new names until you update it.
While two packages ship `reviewer`, the name an older Mars gave one side (`reviewer__strict`) gets the
same warning.

Two items of one kind with one name inside a **single** package fail the sync. A file you made yourself at a
path Mars wants is left alone with a warning that names it, and `mars sync --force` takes it over.
Move your own agents to [`.mars-src/`](project-items.md), which is yours.

## Use a git submodule or a checkout you never publish

For a package that lives in your repository or a submodule, use a path and no version:

```toml
[dependencies.base]
path = "./meridian-base"
```

A path source is read again on every sync, has no versions, and never appears in `mars outdated`.
To keep the git URL in `mars.toml` for everyone and use a checkout only yourself, use
`mars override base --path ./meridian-base` ([Try it in a project before you release](publishing.md#try-it-in-a-project-before-you-release)).

## Show a target on this machine only

```bash
mars link .codex --local
```

The target goes into `mars.local.toml` instead of `mars.toml`, so only this machine syncs it and
the committed `mars.lock` doesn't change. Mars writes `min_mars_version = "0.39.0"` there too.
Use it when you use a harness your teammates don't.

## Reference

- [CLI: add, remove, sync, upgrade, outdated, list, why, rename, link](cli/commands.md)
- [`mars.toml`: `[dependencies]`, filters, marketplace plugins, version constraints](config/mars-toml.md#dependencies)
