# Installing and updating packages

A package is a git repository or folder that holds agents, skills, MCP servers or hooks. This page
covers adding one, installing only part of it, pinning and updating versions, keeping CI exact, and
what happens when two packages ship the same name. Start with [Getting started](README.md) if
`mars init` is new to you.

## Add a package

```bash
mars add meridian-flow/meridian-base          # GitHub owner/repo
mars add meridian-flow/meridian-base@^1.0     # with a version constraint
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

In CI, install exactly what the lock says and fail if it would change:

```bash
mars sync --frozen
```

It still installs on a fresh clone with no `.mars/`, because that changes nothing in the lock.

`mars remove team-agents` deletes the dependency and what it installed.

## When two packages ship the same name

If `strict` and `team-agents` both ship an agent `reviewer`, Mars keeps both and renames each with
its source's name:

```text
  warning: auto-renamed agent `reviewer` from source `strict` → `reviewer__strict`
  warning: auto-renamed agent `reviewer` from source `team-agents` → `reviewer__team-agents`
```

Other agents that name the skill or agent follow the new names. To pick the names yourself, rename
one by its path inside its package:

```toml
[dependencies.strict.rename]
"agents/reviewer.md" = "agents/strict-reviewer.md"
```

After a sync, `team-agents` keeps `reviewer` (no clash is left) and the other installs as
`strict-reviewer`. In a clash, write that table by hand: `mars rename` works only on a name with
no clash, and refuses `agents/reviewer.md` here (`not a managed item`). Don't run it on the
suffixed name (`agents/reviewer__strict.md`) either: it exits 0 and writes an entry that does
nothing, and a later `[dependencies.strict.rename]` table then fails to load with `duplicate key
'rename'`. If you ran it, delete that entry. If config names a
renamed agent (`[agents.reviewer]`, a fanout list), sync warns `config-rename-dangle` and lists the
new names; update the config.

Two items with one name inside a **single** package fail the sync. A file you made yourself at a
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

- [CLI: add, remove, sync, upgrade, outdated, rename, link](cli/commands.md)
- [`mars.toml`: `[dependencies]`, filters, marketplace plugins, version constraints](config/mars-toml.md#dependencies)
- A package with a different layout (a Claude plugin, a `.claude/` folder): `dialect` and
  `subpath` in [Source fields](config/mars-toml.md#source-fields)
