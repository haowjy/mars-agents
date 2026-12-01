# Mars Documentation

Mars is a package manager for AI agent profiles. Install agents and skills from git and local sources into Claude Code, Codex, OpenCode — any tool that reads from a config directory.

Mars installs into a `.mars/` canonical store, tracks ownership in `mars.lock`, and copies managed content from `.mars/` into the tool directories you link (`.claude/`, `.codex/`, and so on). With nothing linked it writes only to `.mars/`; `.agents` is a target older versions created and Mars now only warns about.

## Core Concepts

**Sources** are git repositories or local directories that contain agents, skills, MCP servers, and hooks. Each source may expose many installable units. Mars resolves versions and **transitive skill dependencies** (skills referenced by installed agents that must also be installed) across sources before installing anything.

**Project root** is the directory containing `mars.toml` and `mars.lock` (typically your repo root).

**Canonical store** (`.mars/`) is where Mars installs resolved content. Gitignored. Rebuilt by `mars sync` from sources + lock.

**Targets** (`[settings] targets`) are the tool directories Mars copies managed content into from `.mars/`, such as `.claude/` or `.codex/`. `mars link` adds one, and Mars creates none by default. A target may contain non-mars content — Mars only mutates paths it tracks in the lock for that target. `.agents` is a deprecated one. `.cursor` is retired: a sync warns (`retired-target`) while it is a target and writes nothing there; `mars unlink .cursor`, or taking `.cursor` out of `targets`, removes what earlier syncs installed.

**`--root`** sets where Mars starts looking for the project root, the nearest directory holding `mars.toml`. Your home directory is never one.

**The user level** is your own root for what you install for yourself: a manifest, lock and store in `~/.mars/`, and no targets. `--user` selects it, and commands that only read use it when no project is around. See [cli/user-level.md](cli/user-level.md).

**Lock file** (`mars.lock`) records every managed item with its source, version,
and per-output lifecycle. Lock v3 tracks installed and pending-deletion outputs
per `(target_root, dest_path)` — ownership in `.claude` is independent from the
same path under `.mars/`. Dependency model-alias winners are also persisted in
committed lock state (`dependency_model_aliases`). See
[internals/lock-file.md](internals/lock-file.md) for format details.

**Schema v1** is the file format of agent definitions, skills and the `[package]` table. Mars reads every package against it before it writes anything, the `mars-schema` crate and the `@meridian-flow/mars-schema` npm package read it the same way. See [config/schema-v1.md](config/schema-v1.md).

**Filters** control which items from a source get installed: include specific agents/skills, exclude items, or restrict to agents-only or skills-only. See [config/mars-toml.md](config/mars-toml.md).

## Dependency Names vs Source Specifiers

- In `mars.toml`, the key under `[dependencies.<NAME>]` is the dependency name.
- `mars add` derives that name from the source specifier by default (for example, `meridian-flow/meridian-base` becomes `meridian-base`).
- Commands like `mars remove`, `mars override`, `mars upgrade`, and `mars why` operate on dependency names, not source URLs.
- `mars list --status` shows a `SOURCE` column; combine with `--source <name>` to filter to one dependency.

## Quick Start

```bash
# Initialize a mars project and link to Claude
mars init --link .claude

# Add sources
mars add meridian-flow/meridian-base
mars add meridian-flow/meridian-dev-workflow

# See what's installed
mars list

# Explain why an item is present
mars why reviewer
```

## Managed Layout

```
project/
  mars.toml              # Dependency config (committed)
  mars.lock              # Ownership registry (committed)
  mars.local.toml        # Dev overrides (gitignored)
  .mars/                 # Canonical store (gitignored)
    agents/              # Resolved agent profiles
    skills/              # Resolved skills
  .claude/               # Linked target — content copied from .mars/ (committed)
    agents/
    skills/
```

## Source Inputs

Mars accepts several source forms:

| Form | Example |
|---|---|
| GitHub shorthand | `owner/repo` or `owner/repo@^1.0` |
| HTTPS URL | `https://github.com/owner/repo` |
| SSH URL | `git@github.com:owner/repo.git` |
| Local path | `../my-agents` or `/absolute/path` |

## Documentation

The pages that teach a task (guides, config, CLI) ship inside the `mars` binary: `mars -h` writes them once per version to `~/.mars/docs/<version>/` (`$MARS_HOME/docs/<version>/`) and ends with that path and a map from topic to page, and each command's `-h` ends with its page. The Internals and Dev pages below are in the repository only.

### Guides

| Document | Contents |
|---|---|
| [plugin-authoring.md](plugin-authoring.md) | Configure, build, check, release, and install multi-harness plugins |

### Config

| Document | Contents |
|---|---|
| [config/schema-v1.md](config/schema-v1.md) | The schema v1 contract: agent, skill and manifest keys, effort, model-policy precedence, tool capabilities, fixtures |
| [config/retired-keys.md](config/retired-keys.md) | Keys Mars stopped reading, what each became, the deprecated `mars resolve`, and a package with no `schema` |
| [config/choosing-models.md](config/choosing-models.md) | Change an agent's default model, add a backup or on-request model, note a model, keep one to a harness, and see the result |
| [config/mars-toml.md](config/mars-toml.md) | `mars.toml` reference: dependencies (marketplace plugins, dialect), settings, overlays, model aliases |
| [config/mars-curated.md](config/mars-curated.md) | `mars.curated.toml`: the display-only model rules `mars models list` layers and merges |
| [config/agent-profiles.md](config/agent-profiles.md) | Agent profile format: every field, allowed values, tools, harness-overrides, model-policies, examples |
| [config/agent-compilation.md](config/agent-compilation.md) | How agents compile to native harness formats: field mapping, lossiness, emission control |
| [config/skill-compilation.md](config/skill-compilation.md) | Skill frontmatter schema, per-harness lowering, skill variants layout and projection |
| [config/bootstrap-docs.md](config/bootstrap-docs.md) | Bootstrap doc two-tier layout, BOOTSTRAP.md authoring, and `meridian bootstrap` |
| [config/mcp-and-hooks.md](config/mcp-and-hooks.md) | MCP servers, and hooks declared once for four harnesses: native hooks, `skip-targets`, tokens, collision resolution, stale cleanup, Windows |

### CLI

| Document | Contents |
|---|---|
| [cli/commands.md](cli/commands.md) | Full CLI reference: every subcommand with flags and examples |

### Internals

| Document | Contents |
|---|---|
| [internals/sync-pipeline.md](internals/sync-pipeline.md) | How sync works: resolve and prepare → gate → target → diff → apply → sync targets → finalize |
| [internals/lock-file.md](internals/lock-file.md) | Lock file format and semantics |
| [internals/conflicts.md](internals/conflicts.md) | Collision handling: naming, unmanaged files, merge, resolution |

### Dev

| Document | Contents |
|---|---|
| [dev/local-development.md](dev/local-development.md) | Dev workflows: overrides, local paths, submodules |
| [dev/troubleshooting.md](dev/troubleshooting.md) | `mars doctor`, `mars repair`, common problems |
| [dev/smoke-testing-posix.md](dev/smoke-testing-posix.md) | Manual smoke checks (POSIX) |
| [dev/smoke-testing-windows.md](dev/smoke-testing-windows.md) | Manual smoke checks (Windows) |

## Design Constraints

- **Resolve first, then act.** If resolution fails, nothing is mutated.
- **Atomic writes.** Config, lock, and installed files use tmp+rename.
- **Lock is authority.** `mars.lock` defines what Mars manages.
- **Explicit intent.** User intent comes from flags and arguments, not heuristics.
