# Your own agents, skills, MCP servers and hooks

Put what belongs to this repository in `.mars-src/`. Mars installs it beside the packages you
added, copies it into every linked target, and never overwrites it. You don't need a `[package]`
table or a published package.

```text
.mars-src/
  agents/reviewer.md
  skills/commit-style/SKILL.md
  mcp/echo/mcp.toml
  mcp/echo/echo.js
  hooks/no-kill/hook.toml
  hooks/no-kill/run.sh
```

`.mars-src/` is yours and is committed ([what else to commit](README.md#what-each-file-is-and-what-to-commit)). `.mars/` is Mars's store, rebuilt by sync; never edit it,
and don't edit the copies in `.claude/` either: Mars keeps an edited copy, but it stops getting fixes from Mars and the next package update to it replaces your edit.

## Write an agent and a skill

```markdown
<!-- .mars-src/agents/reviewer.md -->
---
name: reviewer
description: Our reviewer
---
Review for our style.
```

```markdown
<!-- .mars-src/skills/commit-style/SKILL.md -->
---
name: commit-style
description: How we write commits
---
Imperative mood.
```

```text
$ mars sync
  warning: local agent `reviewer` shadows dependency `pkg` agent `reviewer`
$ mars list
AGENTS
- reviewer: Our reviewer

SKILLS
- commit-style: How we write commits
- review-notes: How to write review notes
```

Edit the file, run `mars sync`, and every target has the new text. Keep the file name and the
`name:` line the same: the listing, `mars agents show` and the native file use `name:`, while
`mars why` takes the file name. `mars why reviewer` reports `provided by: _self`.

**An item of yours replaces a package item with the same name**, which is how you change a
package's agent without forking it; the warning above is the only notice. If you want to change
only the model, effort or tools, leave the package's file alone and use
[an overlay](agent-settings.md) instead, so you keep getting its updates.

Frontmatter keys for [agents](config/schema-v1.md#agent-keys) and [skills](config/schema-v1.md#skill-keys)
are in the file reference.

## Give an agent skills and subagents

Name in `skills` what the agent should not have to discover for itself. `load` puts a skill in
front of the agent from the start, so use it for rules that apply to every task; `available` only
tells the agent the skill is there, so its text costs nothing until a task needs it. A plain list,
`skills: [commit-style]`, means `load`.

```markdown
<!-- .mars-src/agents/reviewer.md -->
---
name: reviewer
description: Our reviewer
skills:
  load: [commit-style]
  available: [review-notes]
subagents: [explorer]
---
Review for our style.
```

```text
$ mars sync
$ mars agents show reviewer
...
skills.load:        commit-style
skills.available:        review-notes
subagents:        explorer
```

The named skills and agents are items of this project or a dependency. A skill nothing ships is a
`missing-skill` warning from the sync that installs or changes the agent, and from `mars validate`
every time. `subagents` lists the agents this one is
offered when it hands off work, and a spawned agent with no list can't start any;
[Meridian](with-meridian.md) reads it, and a harness run by hand doesn't. To change the list
of an agent you installed, use [`subagents` in an overlay](config/mars-toml.md#subagents-in-an-overlay).

How each harness's file carries the two lists is in
[Skill references in native agents](config/agent-compilation.md#skill-references-in-native-agents).

## Give a skill the skills and subagents it needs

When a skill only works beside another one, or hands work to an agent, say so in the skill. Then every
agent that loads it gets them, and nobody who uses it has to know:

```markdown
<!-- .mars-src/skills/release/SKILL.md -->
---
name: release
description: Cut a release
skills:
  load: [commit-style]
  available: [rollback]
subagents: [release-checker]
---
Write the notes, then have `release-checker` read them.
```

An agent with `skills: [release]` now also has `commit-style` loaded, `rollback` available and
`release-checker` to hand work to:

```text
$ mars sync
$ mars agents show releaser
...
skills.load:        release, commit-style
skills.available:        rollback
subagents:        release-checker
```

Use `load` for a skill this one can't do without: its text costs every agent that loads yours. What each
key does in Meridian and in a harness you start by hand, and how a user drops part of it, is in
[`skills` and `subagents`](config/skill-compilation.md#skills-and-subagents).

## Bring a file you already have under Mars

An agent `.md` file you wrote straight into a target `mars.toml` names (such as
`.claude/agents/mine.md`) is adopted in place on sync: Mars stamps every target agent file it
writes with a `# managed by mars` comment line, and leaves any unstamped file (without a lock
record) where it is, treating it as the project's own agent (`_self`, winning over user-level own, the host, project packages and user-level packages) and copying it to `.mars/` and your other managed targets so every
harness runs the same copy.
If you start your agent from a copy of a file Mars wrote, delete its `# managed by mars` line:
Mars passes over a stamped file it has no record of, so the copy is not installed anywhere else.
If you would rather move the file into `.mars-src/` (or adopt a skill directory such as
`.claude/skills/my-skill`), run `mars adopt`:

```text
$ mars adopt .claude/agents/mine.md
  + .claude/agents/mine.md (native agent)
  + .opencode/agents/mine.md (native agent)
```

`--dry-run` shows the move without doing it. The file must be on the same filesystem as the
project. A skill is adopted the same way, by its directory (`.claude/skills/my-skill`).

## Add an MCP server or a hook of your own

An MCP server is a directory with an `mcp.toml`, and a hook is a directory with a `hook.toml` and
the script it runs. Both go under `.mars-src/`:

```toml
# .mars-src/mcp/echo/mcp.toml
command = "node"
args = ["${MARS_MCP_DIR}/echo.js"]   # Mars copies this folder into each target and fills in its path
```

```toml
# .mars-src/hooks/no-kill/hook.toml
[[hooks.PreToolUse]]
matcher = "Bash"

[[hooks.PreToolUse.hooks]]
type = "command"
command = 'bash "${MARS_HOOK_DIR}/run.sh"'
timeout = 10
```

With `.claude` and `.opencode` linked, the next sync wrote:

```text
  + hooks/claude/no-kill (hook)
  + hooks/opencode/no-kill (hook)
  ~ .claude/settings.local.json (generated hook file)
  ~ .opencode/plugins/mars-no-kill.hooks.ts (generated hook file)
```

and the server is in `.mcp.json` under `mcpServers.echo` (and in `.opencode/opencode.json`). Mars
edits those files in place and removes only the entries it wrote. Env secrets, remote servers,
choosing targets and what each harness supports are in
[Hooks and MCP servers](config/mcp-and-hooks.md).

## Develop a package against a project

To see a package you are writing take effect in a project that consumes it, point the dependency at
your checkout with `mars override`. How is in
[Try it in a project before you release](publishing.md#try-it-in-a-project-before-you-release).

## Reference

- [CLI: adopt, override](cli/commands.md#mars-adopt)
- [Agent keys and skill keys](config/schema-v1.md)
- [`[local-dependencies]`](config/mars-toml.md#local-dependencies): a dependency only this machine uses
