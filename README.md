# mars

A package manager for AI agent profiles and skills. Install agents and skills from git sources into Claude Code, Codex, OpenCode, and other agent harness config directories.

## Target Status

Mars materializes harness-native artifacts for multiple targets:

| Target | Status | Notes |
|---|---|---|
| `.claude` | First-class | Claude Code agents, skills, MCP, hooks, and settings surfaces. |
| `.codex` | First-class | Codex project instruction and agent-facing surfaces, MCP servers, and hooks. |
| `.opencode` | First-class | OpenCode agent and permission surfaces, MCP servers, and hooks. |
| `.agy` | New | Antigravity (`agy`): written as an `agy` plugin (skills, agents, hooks, MCP servers) that the project's `.agents/plugins.json` points at. `mars sync` translates portable `[hooks]`; `mars build plugin` leaves them out of the `agy` plugin and ships only native `agy.json` hooks. |
| `.pi` | Future first-class | Receives agents, skills, MCP servers and hooks today. The Meridian-owned Pi flavor and extension surface is under active design/development. |

Mars no longer supports Cursor. A project that still links `.cursor` keeps syncing its other targets, and `mars unlink .cursor` removes what earlier syncs installed there; see [Retired keys](docs/config/retired-keys.md#cursor).

## Plugin Distribution

Packages can commit installable plugin artifacts for Claude, Codex, Grok, OpenCode,
and Antigravity. See [Writing and publishing a package](docs/publishing.md#build-plugins-for-harness-marketplaces) for configuration,
build, verification, and release guidance.

**supported** means the component ships and loads. **impossible** means the harness's
plugin system has no slot for it. Verification is evidence from real binaries except
where a cell explicitly says docs-only.

<!-- BEGIN GENERATED PLUGIN SUPPORT -->
### Component support

| | Claude | Codex | Grok | OpenCode | Antigravity |
|---|---|---|---|---|---|
| Tree | claude | claude | claude | opencode | agy |
| Skills | supported | supported | supported | supported (registered by `index.mjs`) | supported (listed under their bare name) |
| Agents | supported; `hooks`, `mcpServers`, `permissionMode`, `initialPrompt` dropped with warning | **impossible**: Codex plugins don't load agents | supported; `hooks`, `mcpServers`, `permissionMode`, `initialPrompt` dropped with warning (same file as Claude) | supported (registered by `index.mjs` as `<plugin>:<agent>` subagents; preloaded skills become body guidance; `harness-overrides.opencode` keys other than `permission` are dropped with warning) | supported (explicit native `tools`; no `model`, so the session model applies; preloaded skills become body guidance; an agent without `description` is skipped by `agy`, warned) |
| Hooks | supported for `[hooks]` (rendered to what Codex also parses) and hooks with the `claude` native hook; other targets' native hooks dropped with warning | supported for `[hooks]` (rendered to what Codex also parses) and hooks with the `claude` native hook; other targets' native hooks dropped with warning (reads the Claude tree's `hooks/hooks.json`) | supported for `[hooks]` (rendered to what Codex also parses) and hooks with the `claude` native hook; other targets' native hooks dropped with warning | supported for `[hooks]` (generated adapter) and hooks with the `opencode` native hook; other targets' native hooks dropped with warning (each native hook needs a default `{id, setup}` export) | supported for hooks with the `agy` native hook; `[hooks]` left out with a warning (they need `mars` at runtime) and other targets' native hooks dropped with warning |
| MCP | supported | supported (same file as Claude) | supported (same file as Claude) | supported (registered by `index.mjs`) | supported (`mcp_config.json`) |
| Bootstrap docs | impossible | impossible | impossible | impossible | impossible |

### Verification level

| | Claude | Codex | Grok | OpenCode | Antigravity |
|---|---|---|---|---|---|
| Install from catalog | live (local marketplace) | live (local marketplace) | live (local marketplace) | live (`git+file://`) | live (local directory; no catalog) |
| Skills | live (own and dependency skills) | live (own and dependency skills) | live, with `resources/` | live, with `resources/` | live (agent read the skill) |
| Agents | live (subagent preload) | n/a (impossible) | live (subagent with native skill preload) | live (`<plugin>:<agent>` spawned as a subagent; `task: deny` resolved as `subagent` deny) | live (`--agent`; writer wrote a file, read-only agent could not) |
| Hooks | live (`${CLAUDE_PLUGIN_ROOT}`, CommonJS script) | live (built tree, CommonJS script) | live (`CLAUDE_PLUGIN_ROOT`) | live (git install, CommonJS script) | live (workspace plugin, native hook) |
| MCP | live (`env_vars` pass-through) | live (`env_vars` pass-through) | live (`env_vars` pass-through) | live (`<plugin>:<server>`) | live (workspace plugin: relative `command` and `${PLUGIN_ROOT}` args) |
<!-- END GENERATED PLUGIN SUPPORT -->

### Install commands

`<owner>/<repo>` is the package repository; `<name>` and `<marketplace>` come from
`[plugin]`.

| Harness | Command | Source forms verified |
|---|---|---|
| Claude | `claude plugin marketplace add <owner>/<repo>` then `claude plugin install <name>@<marketplace>` | Local directory and local Git checkout. GitHub shorthand is documented, not run pending a pushed plugin release. |
| Codex | `codex plugin marketplace add <owner>/<repo>` then `codex plugin add <name>@<marketplace>` | Local directory; Codex selects the Claude catalog. GitHub shorthand is documented, not run pending a pushed plugin release. |
| Grok | `grok plugin marketplace add <repo-url>` then `grok plugin install <name> --trust` | Local directory and `file://` Git. |
| OpenCode | `opencode plugin add git+https://github.com/<owner>/<repo>.git` | `git+file://` verified. `git+https` is documented, not run pending a pushed plugin release. |
| Antigravity | `agy plugin install https://github.com/<owner>/<repo>/tree/<branch>/<dir>/agy` | Local directory. The GitHub tree URL is documented, not run pending a pushed plugin release. |

## Install

| Method | Command |
|---|---|
| Cargo | `cargo install mars-agents` |
| pip / uv | `uv tool install mars-agents` or `pip install mars-agents` |
| npm | `npm install -g @meridian-flow/mars-agents` |
| Prebuilt binaries | [GitHub Releases](https://github.com/haowjy/mars-agents/releases) |

## Quick Start

```bash
mars add haowjy/meridian-dev-workflow --link claude,codex
```

Your agents and skills are now installed and available in both Claude Code and Codex. The one
command creates `mars.toml` when the folder has none, installs the package, and links the two apps.
Without `--link`, a project that never chose its apps links the app folders already in it
(`.claude/`, `.codex/`, ...); a folder with none gets the `mars link` command to run. Update
packages with `mars upgrade`, check for drift with `mars doctor`.

## Adding Sources

```bash
# From GitHub
mars add haowjy/meridian-base
mars add acme/security-agents --only-agents   # your own org/repo here

# From a local directory
mars add ../my-team-agents

# Pin a version
mars add haowjy/meridian-base@^0.35
```

## Model Aliases

Packages can distribute model routing — short names that resolve to concrete models across harnesses:

```bash
mars models list
mars models resolve opus
```

Define your own alias in `mars.toml`:

```toml
[models.opus]
harness = "claude"
provider = "Anthropic"
match = ["*opus*"]
```

Defining one alias removes the six built-ins (`opus`, `sonnet`, `haiku`, `codex`, `gpt`, `gemini`),
so define each one your agents name. See [Define an alias](docs/config/choosing-models.md#define-an-alias).

## How It Works

```mermaid
flowchart TD
    sources["mars.toml + mars.lock<br/><i>committed</i>"]
    local[".mars-src/<br/><i>your own agents, skills, MCP, hooks</i>"]
    git["git sources<br/><i>resolved from mars.toml</i>"]

    canonical[".mars/<br/><i>canonical store, gitignored</i>"]
    agents["agents/ + skills/"]
    mcp["mcp servers"]
    hooks["lifecycle hooks"]

    claude[".claude/"]
    codex[".codex/"]
    opencode[".opencode/"]
    pi[".pi/"]
    agy[".agy/"]

    sources --> |mars sync| canonical
    local --> canonical
    git --> canonical

    canonical --- agents
    canonical --- mcp
    canonical --- hooks

    canonical --> |mars link| claude
    canonical --> |mars link| codex
    canonical --> |mars link| opencode
    canonical --> |mars link| pi
    canonical --> |mars link| agy
```

Mars resolves the full dependency graph before touching any files. Writes are atomic. The lock file tracks what mars manages so it never touches your files. Each linked target gets harness-native artifacts — agents, skills, MCP servers, and hooks compiled to match what that tool expects. A package declares a hook once, in Claude's shape, and Mars renders it for Claude, Codex, OpenCode, Pi and Antigravity; see [Declaring Hooks in a Package](docs/config/mcp-and-hooks.md#declaring-hooks-in-a-package).

Published packages can declare `requires-mars` and `requires-meridian` under
`[package]`. Mars automatically falls back to the newest compatible package
release; see the [`mars.toml` reference](docs/config/mars-toml.md#package-optional).

Use `mars adopt` to bring an existing unmanaged file into `.mars-src/` in one step.

## Docs

- [Getting started](docs/README.md) — install, init, add, link, what to commit; it links every task page
- [Installing and updating packages](docs/packages.md), [your own agents and skills](docs/project-items.md), [choosing models](docs/config/choosing-models.md), [changing an agent](docs/agent-settings.md)
- [Hooks and MCP servers](docs/config/mcp-and-hooks.md), [using Mars with Meridian](docs/with-meridian.md), [fixing problems](docs/troubleshooting.md), [writing and publishing a package](docs/publishing.md)
- Reference: [CLI](docs/cli/commands.md), [`mars.toml`](docs/config/mars-toml.md), [schema v1](docs/config/schema-v1.md), [agent files](docs/config/agent-profiles.md), [skill files](docs/config/skill-compilation.md), [what each harness gets](docs/config/agent-compilation.md), [JSON output](docs/cli/json-output.md), [retired keys](docs/config/retired-keys.md)
- [Internals](docs/internals/) and [dev](docs/dev/) — for contributors

## License

MIT
