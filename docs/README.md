# Getting started

Mars installs agents and skills from git repositories and local folders into the directories your
harnesses read (`.claude/`, `.codex/`, `.opencode/`). This page takes you from nothing to an
installed agent, and says what to commit.

## Install and set up a project

```bash
uv tool install mars-agents      # or: cargo install mars-agents, npm install -g @meridian-flow/mars-agents
cd my-project                    # a git repository, or any folder
mars add ../team-agents --link claude   # a local folder, or owner/repo for GitHub
```

That one command creates `mars.toml` and `.mars/` when the folder has neither, installs the
package, and links Claude Code. Run against a package with one agent (`reviewer`) and one skill
(`review-notes`), it prints:

```text
  auto-initialized /home/you/my-project with mars.toml
  added dependency `team-agents`
  ✓ linked `.claude`
  + agents/reviewer.md (agent)
  + skills/review-notes (skill)
  + .claude/agents/reviewer.md (native agent)

  installed   2 new items
  emitted     1 native agents
  wrote       1 target file
```

`--link` takes the names `mars link` takes; for several apps, `--link claude,codex`. It only ever
adds: a later `mars add ../team-agents --link codex` keeps Claude and links Codex too.

Without `--link`, the first package you add to a project links the app
folders already in the project (`.claude/`, `.codex/`, `.opencode/`, `.pi/`, `.agy/`). Mars says
so, with the command that undoes it:
``✓ linked `.claude` (found in this folder; `mars unlink .claude` undoes it)``. A brand-new folder has none, so Mars links
nothing and warns that no app has the package yet, with the `mars link` command to run. It
doesn't create an app folder you didn't ask for, because `mars.toml` is shared through git and
your teammates may use other apps. Once the project names its apps (`targets` in `mars.toml`,
even `targets = []`), `mars add` leaves the choice alone. It also links nothing by itself in a
project that already has packages, or in one with `[package]`, whose app folders may be there only
for developing it.

`mars init` creates `mars.toml` and `.mars/` without installing anything, for a project you want
to set up before choosing packages; `mars add` and `mars link` run it for you when there is no
project.

Check the result:

```bash
mars list                 # what is installed
mars why reviewer         # which dependency provides it and who requires it
mars agents show reviewer # the agent as a launch would see it: model, harness, effort, skills
mars doctor               # the files on disk against what Mars installed
```

Mars writes `.mars/.gitignore` (`*`) so git ignores `.mars/` automatically. It leaves your
repository's `.gitignore` alone, so add the other generated files and local overlays yourself (see
the table below for why):

```text
mars.local.toml
mars.curated.local.toml
.claude/
.codex/
.opencode/
.pi/
.agy/
.agents/
.mcp.json
```

## What each file is, and what to commit

| Path | What it is | Commit? |
|---|---|---|
| `mars.toml` | Your dependencies and settings | Yes |
| `.mars-src/` | Agents and skills you wrote for this project ([your own agents](project-items.md)) | Yes |
| `mars.lock` | The exact version of every dependency. A project whose `min_mars_version` is below 0.57.0 also has there what it installed ([share only versions](config/mars-toml.md#share-marslock-between-machines)) | Optional: commit it in a team project so everyone stays on the same versions |
| `mars.curated.toml` | Models you hide or show in `mars models list` ([choosing models](config/choosing-models.md#curated-model-rules-the-file-format)) | Yes: it is shared by the team |
| `.mars/` | Mars's own store: every installed item before it is copied to a target. Rebuilt by `mars sync` | No (Mars ignores it for you via `.mars/.gitignore`) |
| `mars.local.toml`, `mars.curated.local.toml` | Settings that are yours alone on this machine, such as a local path to a package or your own hidden models | No |
| `.claude/`, `.codex/`, `.opencode/`, `.pi/`, `.agy/`, `.agents/` (the **targets**) | Copies of the installed agents and skills, which the harness reads | No, unless you [commit tool configs](#committing-tool-configs) |
| `.mcp.json`, `.opencode/opencode.json` | MCP servers Mars registered for a harness | No, unless you [commit tool configs](#committing-tool-configs) |

Don't commit the generated files by default. A hook or an MCP server that ships its own script is
registered with the absolute path of the folder it was installed into, such as
`/home/you/project/.codex/hooks/no-kill/run.sh`, so a committed copy points a teammate's harness
at your home folder. A teammate runs `mars sync` and gets the same files with their own paths.

### Committing tool configs

Commit them when people or services that don't run Mars should get the project's hooks and MCP
servers from a plain `git clone`. First set the floor in `mars.toml`, then sync:

```toml
[settings]
min_mars_version = "0.57.0"
```

From then on Mars writes these files the same on every machine. The entries find the project when
the harness starts them, from the root, a subfolder or a git worktree:

| Commit | With the folders its entries run |
|---|---|
| `.codex/hooks.json`, `.codex/config.toml` | `.codex/hooks/`, `.codex/mcp/` |
| `.mcp.json` | `.claude/mcp/` |
| `.opencode/opencode.json`, `.opencode/plugins/*.hooks.ts` | `.opencode/mcp/`, `.opencode/hooks/` |
| `.pi/mcp.json`, `.pi/extensions/*.hooks.ts` | `.pi/mcp/`, `.pi/hooks/` |

- **Commit the folders too.** Without them a clone needs a `mars sync` before its first session: a
  hook whose script is missing can block every tool call.
- **Keep `.claude/settings.local.json` and `.agy/` out of git.** They still hold absolute paths.
- **Take out entries that only you have.** Hooks and MCP servers from your [user level](cli/user-level.md)
  or a host program are written into the same files. A teammate who pulls such a hook doesn't have
  its script, and the failing hook can block every tool call. Commit the file without those entries
  (`git add -p`); the next `mars sync` on your machine keeps them there.
- **Everyone who syncs needs Mars 0.57.0.** An older one stops and says so.
- **With Windows on the team, keep all of these out of git.** Mars writes absolute paths there,
  because Windows has no `sh` for a harness to run, so each sync would change the committed files.
- **After the switch, Codex asks to review the hooks again** (`/hooks`), once, since their commands
  changed.

A sync warns once (`hook-machine-path`) about a hook that still puts a path of your machine in these
files, and says what to change in it. An entry with another machine's path that Mars has no record of
is a [leftover](config/mcp-and-hooks.md#entries-left-by-another-machine).

Mars changes only the paths it recorded as its own on this machine, in `.mars/machine.lock`. A target can hold files of your own beside
the installed ones, and Mars leaves them alone.

**The project root** is the nearest folder, going up from where you run `mars`, that holds
`mars.toml`. `--root PATH` starts the search elsewhere. Your home folder is never a project: what
you install for yourself goes in the [user level](cli/user-level.md).

**A dependency** is named by the key in `mars.toml` (`[dependencies.team-agents]`). `mars add`
takes the name from the source (`haowjy/meridian-base` becomes `meridian-base`), and every
later command (`remove`, `upgrade`, `override`, `why`, `list --source`) uses that name, not the
URL.

A source can be a GitHub shorthand (`owner/repo`, `owner/repo@^1.0`), an HTTPS or SSH git URL, or
a local path (`../my-agents`). Every form, filters and version pins are in
[Installing and updating packages](packages.md).

The docs match the installed version and ship with it: `mars -h` ends with the folder they are in and a map from topic to page, and each command's `-h` ends with the page that teaches it ([Help and the docs on disk](cli/commands.md#help-and-the-docs-on-disk)).

## Where to go next

| You want to | Read |
|---|---|
| Install more packages, pin versions, update, run CI with a frozen lock | [Installing and updating packages](packages.md) |
| Write an agent, skill, MCP server or hook of your own | [Your own agents and skills](project-items.md) |
| Change which model an agent runs on | [Choosing models](config/choosing-models.md) |
| Change an agent's effort, sandbox, approval or tools for this project | [Changing an agent for your project](agent-settings.md) |
| Install something for yourself in every project | [Installing for yourself](cli/user-level.md) |
| Use Mars under Meridian | [Using Mars with Meridian](with-meridian.md) |
| Add an MCP server or a hook | [Hooks and MCP servers](config/mcp-and-hooks.md) |
| Find out why something doesn't work | [Fixing problems](troubleshooting.md) |
| Write and publish a package | [Writing and publishing a package](publishing.md) |
| Look up a flag, a key or a file format | [CLI](cli/commands.md), [`mars.toml`](config/mars-toml.md), [agent and skill files](config/schema-v1.md), every [agent field](config/agent-profiles.md) and [skill field](config/skill-compilation.md), [what each harness gets](config/agent-compilation.md), [JSON output](cli/json-output.md) |
| Fix a `field.retired` or deprecation warning | [Retired and deprecated](config/retired-keys.md) |
