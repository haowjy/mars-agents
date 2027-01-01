# Changelog

Caveman style. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versioning: [SemVer](https://semver.org/).

Entries are rendered by CI from the merged PR bodies' `## Changelog` sections. Do not edit this
file in a PR; `## [Unreleased]` is an empty anchor.

## [Unreleased]

## [0.57.4] - 2027-01-01

### Added
- Recognize `metadata.type: method` as a first-class skill type in launch bundles and `# Available Skills` with subtitle `"Working method to follow while loaded; principles override it."`, sorted after `principle`, `guardrail`, `mode-shift`, and `checkpoint` and before `reference`.

### Changed
- Loaded `mode-shift` and `checkpoint` skills now come before `reference` skills.

## [0.57.3] - 2026-12-30

### Fixed
- `mars remove` and `mars unlink` no longer delete a config file you had before Mars wrote to it, such as a committed `.mcp.json` holding `{}`: it stays, empty. Mars deletes only a config file it created, which `.mars/machine.lock` now records. One that an earlier Mars created has no such record, so it stays too when emptied; delete it by hand if you don't want it.

## [0.57.2] - 2026-12-30

### Fixed
- `mars check` passes a Claude plugin that `mars add` installs when its repository also has a `.claude-plugin/marketplace.json` listing it. In a marketplace, it now checks each plugin listed in that folder, as `mars add` would install it. A missing plugin folder or an empty list is an error; a plugin in another repository is named and not fetched. `--json` adds `plugins`, and `plugin` on each finding. See [Check a Claude plugin or marketplace](https://github.com/haowjy/mars-agents/blob/main/docs/publishing.md#check-a-claude-plugin-or-marketplace).

## [0.57.1] - 2026-12-30

### Added
- `mars add <package> --link claude,codex` installs a package and links the apps in one command, with no `mars init` or `mars link` first. Run it again with another app to add that one too.
- Without `--link`, the first package you add to a project links the app folders already in it (`.claude/`, `.codex/`, `.opencode/`, `.pi/`, `.agy/`) and says so.

### Fixed
- `mars add` in a project that links no app now warns that no app has the package, and prints the `mars link` command to run. Before, it reported the items as installed and no app got them.
- Adding a package again updates it to the newest release its version allows. Before, it said "updated" and kept the version in `mars.lock`.

## [0.57.0] - 2026-12-29

### Upgrade notes
- Nothing changes in a project until you write `min_mars_version = "0.57.0"` in `mars.toml`. Before you do, everyone who syncs it updates to Mars 0.57.0, Meridian's own Mars included, and anyone who last synced with a Mars older than 0.56.12 runs `mars sync` once. See [sharing mars.lock](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#share-marslock-between-machines).
- After the switch, Codex asks everyone to review the project's hooks once (`/hooks`). See [committing tool configs](https://github.com/haowjy/mars-agents/blob/main/docs/README.md#committing-tool-configs).

### Added
- `mars.lock` can hold only package versions, so it is the same on every machine and changes only when a dependency does. Set `min_mars_version = "0.57.0"` in `mars.toml` and run `mars sync`. New projects start this way.
- In such a project, the hook and MCP server entries Mars writes for Codex, OpenCode and Pi, and in `.mcp.json`, are the same on every machine too, so a team can commit them.
- `mars sync` warns once about a hook or MCP server entry left by another machine, or one whose folder isn't in the project.
- `mars upgrade` says how to switch a project that hasn't.

### Changed
- In a switched project, an override, a package that needs a newer Mars or a missing commit no longer changes `mars.lock`. Mars warns `lock-behind` when the file needs an update it couldn't make.
- In a switched project, `mars sync --frozen` fails when a dependency's row would be added, changed or removed, when a source it needs can't be read, or when a package you don't override can't be installed from its row.
- `mars sync --force` saves a shared config file in `.mars/conflicts/` before it replaces an entry in it.

## [0.56.14] - 2026-12-29

### Added
- **A skill can name the skills and agents it needs.** Write `skills` (`load`, `available`, or a plain list) and `subagents` in a `SKILL.md`, as in an agent. Every agent that loads the skill, and every launch with `--skill`, then gets them too, and installing the skill installs the skills it names. In a harness you start by hand, the skill's copy opens with a line that asks for the ones it loads. Your `[agents.<name>]` still has the last word: `subagents = []` and a dropped skill hold. A package that uses either key needs `requires-mars = ">=0.56.14"`. See [`skills` and `subagents`](https://github.com/haowjy/mars-agents/blob/main/docs/config/skill-compilation.md#skills-and-subagents).
- **`mars check` checks what skills name:** a skill no package ships (`skill-ref.missing`) and skills that load each other in a circle (`skill-ref.load-cycle`) are errors, and a skill that names itself (`skill-ref.self`) is a warning. `mars sync` and `mars validate` warn about all three.
- **`mars skills show`** prints the skill's `skills` and `subagents`, and `mars why` lists the skills that name a skill.
- **`@meridian-flow/mars-schema`:** a skill's fields have `skills` and `subagents`, and a missing skill has `requesterKind` (`agent` or `skill`).

### Changed
- An unknown key inside `skills:` is now a `field.unknown` note.
- A skill that your `exclude` leaves out is reported as that, not as one its author has to ship.

## [0.56.13] - 2026-12-29

### Added
- `mcp(server/tool(parameter:value))` with `deny` or `ask` blocks, or asks about, only the calls of an MCP tool that have that value: `"mcp(github/create_pull_request(repo:acme-private*))": deny`. Claude Code 2.1.352 or later launched by Meridian applies it. Meridian Flow gets it through the package below. No other app can, and `mars sync` says so. It doesn't match a call that leaves the parameter out. Needs Mars 0.56.13. See [Deny an MCP call by its parameter](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-profiles.md#deny-an-mcp-call-by-its-parameter).
- `@meridian-flow/mars-schema`: `project()` returns `deny_calls` and `ask_calls` for `meridian-flow`, and `matchMcpCall(rule, "server/tool", input)` says whether a call matches one. It throws on input it can't read; refuse the call then.

### Changed
- MCP names have one form, with `_` for every character except letters, digits, `_` and `-`, as Claude Code writes them. `mcp(claude.ai Gmail)` and `mcp(claude_ai_Gmail)` are the same rule. A package that denies or asks by a name with such a character needs `requires-mars = ">=0.56.13"`; the `_` form works in every version.
- `.agy`: an MCP server with such a character in its name is installed under the `_` form (`dot.srv` as `dot_srv`), so rules find it. The next sync moves the old entry. One package that ships both names can't install on `.agy`, and the sync says so.

### Fixed
- A rule on an MCP server or tool with a dot, colon or space in its name reaches Claude Code and OpenCode under the name they use. A deny of `mcp(claude.ai Gmail)` did nothing. The next sync rewrites those agent files.
- The warning about two packages with the same MCP server says that `exclude` removes the server from every app, not only the one named.

## [0.56.12] - 2026-12-29

### Fixed
- After you pull a teammate's `mars.lock`, `mars sync` installs the versions it names. Before, it took your installed files for local edits, kept the old version with a `diverged from the mars.lock checksum` warning on every sync, and could register a hook twice. ([#705](https://github.com/haowjy/mars-agents/issues/705))
- `mars sync --frozen` installs an upgrade you pulled instead of leaving the old files in place.
- In a project that commits its target folders or MCP files, a pulled upgrade ends with one entry per hook and MCP server, pointing at your own paths.
- `mars repair` rebuilds a corrupt `.mars/machine.lock` and keeps the versions in `mars.lock`. ([#701](https://github.com/haowjy/mars-agents/issues/701))
- A lock file written by a newer Mars now says to update Mars. Before, the error suggested `mars repair`, which would have thrown away what the newer Mars recorded; `mars repair` now refuses such a file.
- `mars unlink` no longer deletes a git-ignored file you keep in a skill that came with a `git pull`, and `mars doctor` and `mars unlink` no longer take such a skill for an edited one when its package added a file.
- Mars no longer deletes a git-ignored file you have in an installed hook or MCP server directory. An update keeps it in place, or saves it in `.mars/conflicts/` when the new version ships something at that path or no longer ignores it. When the hook or server is removed, or you unlink the target, Mars moves the whole directory to `.mars/conflicts/` and says where. ([#711](https://github.com/haowjy/mars-agents/issues/711))
- An update of a hook or MCP server no longer deletes a directory of yours beside it that is named `.<name>.old`; it moves it to `.mars/conflicts/`.
- A skill with a file named like a Windows device, such as `aux.md`, no longer makes every command fail on Linux and macOS.
- `mars resolve` after a pull no longer rewrites your teammate's record in `mars.lock`.
- The warning that Mars forgot records from an old lock file now names the file.

## [0.56.11] - 2026-12-29

### Added
- `*` works inside an MCP name: `mcp(github): allow` with `mcp(github/delete_*): deny` gives an agent the server without its `delete_` tools. It reaches Meridian Flow, OpenCode's agent files, and Claude Code through the launch bundle. A Claude agent file can't hold it, and `mars sync` says so. A `deny` or `ask` like this needs Mars 0.56.11. See [scopes and tool names](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-profiles.md#ask-scopes-and-tool-names).
- `@meridian-flow/mars-schema`: `matchToolPattern("mcp", "github/delete_*", "github/delete_repo")` returns `true`, and `project()` gives such a rule the status `known` on `meridian-flow`.

### Changed
- The first sync rewrites agent files that use `mcp__...` names: OpenCode gets `github_x` or `github_*`, and Claude gets `mcp__github__*` for `mcp__github`. Agents that use only `mcp(server)` or `mcp(server/tool)` don't change.
- An MCP name with parentheses, such as `mcp(github/delete_*(repo:x))`, is an error. It was accepted and never applied as written.
- `toolCatalog("opencode").mcp.support.singleToolAcrossServers` is `false`: it now says whether an `allow` can name one tool on every server.

### Fixed
- `mcp__server__tool` rules reach OpenCode under the name it uses, `server_tool`. They matched nothing.
- `mcp(*/*): allow` on Claude, and `mcp(*/tool): allow` and `mcp(git*): allow` on OpenCode, are reported as not carried. Claude ignored the first; the other two could also allow tools the rule doesn't name.
- Importing a Claude agent with `mcp__github__delete_repo(repo:x)` in `disallowedTools` removes the whole tool, as Claude does. It was left open.

## [0.56.10] - 2026-12-29

### Fixed
- `mars sync` and model refreshes no longer start OpenCode's background service. That service resumed any OpenCode session that had been cut off mid-turn, so a killed agent could start working again on its own.

## [0.56.9] - 2026-12-29

### Fixed
- After losing the lock, `mars sync` takes over identical hook groups already in Claude or Codex settings instead of adding another copy. It cleans up extra copies, and removing the package removes the hook.

## [0.56.8] - 2026-12-29

### Added
- `load` in an agent's `tools`, `[package.tools]`, `[settings.tools]` and `[agents.<name>.tools]`: the agent may use the tool, and its definition is sent up front. `allow` leaves that to the app; `defer` never sends it up front. Meridian Flow is given `load` and `defer`; Claude Code, Codex, OpenCode, Pi and Agy are given `allow`. A file that uses `load` needs Mars 0.56.8. See [when a definition loads](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-profiles.md#when-a-definition-loads-allow-load-and-defer).
- `load` and `defer` take MCP servers and tools: `mcp(github): defer`, `mcp(github/create_issue): load`. `defer` on an MCP key needs Mars 0.56.8.
- `@meridian-flow/mars-schema`: `project()` returns a `load` list, and `default` can be `"load"`. A name in `load` or `defer` is a grant although it is not in `allow`, and `mcp(...)` names can now be in both. See [how to apply them](https://github.com/haowjy/mars-agents/blob/main/npm/@meridian-flow/mars-schema/README.md#project).

### Fixed
- `defer` in `[settings.tools]` on one tool reaches an agent whose rules say `"*": defer`.

## [0.56.7] - 2026-12-29

### Fixed
- The first `mars sync`, `mars add` or `mars models list` on a machine is more than a second faster when OpenCode, Pi and Antigravity are installed. Mars asks them for their models at the same time instead of one after another, so one that doesn't answer no longer delays the others.

## [0.56.6] - 2026-12-29

### Changed
- `@meridian-flow/mars-schema`: `project(rules, "meridian-flow")` keeps the scope of `mcp(...)` rules. `mcp(github): deny` gives `deny: ["mcp(github/*)"]`; it gave `["mcp_describe", "mcp_call", "mcp_run"]`, which denied every MCP server. `mcp(*/*): allow` under `"*": deny` gives `allow: ["mcp(*/*)"]`; it gave nothing. Update your code to apply the `mcp(...)` names when you take this version, or it ignores MCP denies. See [how to apply them](https://github.com/haowjy/mars-agents/blob/main/npm/@meridian-flow/mars-schema/README.md#project).
- `@meridian-flow/mars-schema`: `toolCatalog("meridian-flow").mcp.support` is `per-reference`; the `connection-tools` kind is gone.

### Fixed
- `matchToolPattern("mcp", "github/*", "github/repo/delete")` returns `true`. For a tool whose own name contains `/`, the function returned `undefined` whatever the pattern.

## [0.56.5] - 2026-12-29

### Fixed
- Mars no longer hangs on a git server that accepts the connection and never answers. After 60 seconds of silence over HTTP, HTTPS or SSH, the command fails and names the source. Slow downloads that keep moving, and time you take at a password or passphrase prompt, don't count. While it waits, the terminal shows which source it is waiting for. See [A package source stops answering](https://github.com/haowjy/mars-agents/blob/main/docs/troubleshooting.md#a-package-source-stops-answering).

## [0.56.4] - 2026-12-29

### Changed
- `mars sync --diff` with nothing to do prints `already up to date`, as a sync does. It lists stale config entries it would remove as a `--verbose` note, not a warning.
- `has_changes` is also true when a sync recreates a native agent file, deletes a generated hook file, repairs an executable bit, or rewrites only `.mars/native-agents.json`, `.mars/ignore-rules.json`, `.mars/.gitignore` or its lines in git's `info/exclude`. The summary names the file when nothing else changed.
- A sync with nothing to do is faster in projects with several targets.

### Fixed
- `mars sync --diff` and `mars upgrade --diff` report what the real run would write, replace and remove in every target. A file deleted from `.claude/`, a new target and a changed `[settings.native_agents]` no longer read as no changes.
- `--diff` no longer reports changes on every run in a synced project with hooks and an `.agy` target, or with a hook folder you edited.
- `--diff` warns about Codex hooks you will need to trust, as the sync does.
- Several Mars projects in one git repository no longer remove each other's lines from `info/exclude`, which left machine-local files showing in `git status`. Update Mars everywhere you sync that repository: an older version still removes them.
- Machine-local files in a target written as `../shared`, or as `./tools` in a project below the repository root, no longer show in `git status`.
- A sync keeps your own lines in `info/exclude` where they are, and no longer deletes what follows a Mars block that lost its closing marker.
- A project folder whose name has a line break no longer adds a stray line to `info/exclude` on every sync. Mars warns `exclude-unlisted` instead.
- Messages that suggest a command say `meridian mars ...` when you run Mars through Meridian.

## [0.56.3] - 2026-12-29

### Upgrade notes
- Mars fetches every package again once after this update. If a package has links whose files were missing before, `mars sync --frozen` fails until you run `mars sync` and commit `mars.lock`.
- For package authors: `mars check` now fails on a link that is broken, absolute, loops, or points at a file git ignores or `.gitattributes` marks `export-ignore`, so a package's CI can start failing. It lists each link. A link that leaves the package's folder already failed. See [Links inside a package](https://github.com/haowjy/mars-agents/blob/main/docs/publishing.md#links-inside-a-package).

### Fixed
- A package's symlinks install as copies of the files and folders they point at, whether Mars downloads the package from GitHub or fetches it with git. A GitHub install used to leave linked files out and say nothing, and a git install failed on a link that left the package's folder, even in a folder Mars doesn't install.
- A link Mars can't copy is left out with a warning that names the package, the item, the link and the reason. A broken link used to be dropped without a word, in your own `.mars-src` skills and in `mars build plugin` too.

## [0.56.2] - 2026-12-29

### Added
- A package names the agent people should start in with `[package.primary]` and `agent = "lead"`. Every sync works out the project's default again, so a clone, a plain `mars add` and a later release that names another agent all get it. The first package in your `mars.toml` that names an installed agent supplies it. If you replace that agent with your own of the same name, you start in yours. `mars list --json` reports it as `primary`. See [Name the agent people start with](https://github.com/haowjy/mars-agents/blob/main/docs/publishing.md#name-the-agent-people-start-with).

### Deprecated
- `primary-agent` under `[package]` still works and warns. Write `[package.primary]` instead; setting both to different agents is an error.
- `declared_primary_agent` in `mars add --json` still works. Read `primary` from `mars list --json` instead.

## [0.56.1] - 2026-12-28

### Added
- `defer` in an agent's `tools`, `[package.tools]`, `[settings.tools]` and `[agents.<name>.tools]`: the agent may use the tool, but its definition is not loaded until it asks. Meridian Flow defers it; Claude Code, Codex, OpenCode, Pi and Agy are given `allow`. It takes a whole tool, so `bash(git *): defer` and `mcp(server): defer` are errors. A file that uses it needs Mars 0.56.1.
- `@meridian-flow/mars-schema`: `project()` returns a `defer` list, and `default` can be `"defer"`.

## [0.56.0] - 2026-12-28

### Upgrade notes
- A script that links a directory of its own has to write the dot: `mars link .mytool`, not `mars link mytool`. Directories a project already links keep working. See [`mars link`](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-link).

### Breaking
- `mars link` refuses a name without a dot that it doesn't know, such as `mars link cluade`, lists the names it does know, and writes nothing. It used to create a `.cluade/` folder.
- `mars link mars` is refused like `mars link .mars`; it made Mars's own store a target.
- A comma separates names in `mars link`, `mars unlink` and `mars init --link`, so a directory with a comma in its name can't be linked.
- `mars init --link --json` prints one JSON document instead of one per link, and its `links` holds directories (`.claude`) however you typed them.

### Added
- `mars link claude codex pi` (or `mars link claude,codex,pi`) links several harnesses in one sync. `mars unlink` and `mars init --link` take several the same way.
- `mars link --json` lists the directories it linked in `links`. `target` is there only when you name one.

### Fixed
- `mars init --link` exits 3 when a file could not be written; it exited 0.
- `mars init claude` creates and links `.claude/`; it left an empty `claude/` behind. A bad target name no longer leaves a new project behind.

## [0.55.17] - 2026-12-28

### Added
- A package can keep files, such as a skill's tests, in its repository and out of what people install: mark them `export-ignore` in a committed `.gitattributes`. See [what a skill folder ships](https://github.com/haowjy/mars-agents/blob/main/docs/publishing.md#what-a-skill-folder-ships).

### Fixed
- A release reaches npm, PyPI, crates.io and GitHub only after every build has succeeded, so a build lost on GitHub's side no longer leaves a version on some channels and missing from others.
- A package fetched with git now leaves out the files its `.gitattributes` marks `export-ignore`, as the GitHub download already did. Mars fetches every package again once after this update. If a package's files change, `mars sync --frozen` fails until you run `mars sync` and commit the lock.
- Your git `core.autocrlf` setting no longer changes the line endings of a package fetched with git.

## [0.55.16] - 2026-12-28

### Fixed
- `mars check` no longer warns that a dependency's model aliases don't exist when the package has no `mars.lock`, or an old one. It reads them from the `[dependencies]` it fetches and ignores `mars.lock`, so a fresh clone, CI and a synced checkout give the same answer. An alias that only a `[local-dependencies]` package defines is now reported as unknown, because people who install the package don't get it. (#688)
- When `mars check` doesn't read the dependencies (`--offline`, a failed fetch, or a `mars.toml` with no `[package]`), it no longer warns about each model name they might define. With `--offline`, or for a source that has agents but no `[package]`, one `dependencies-unchecked` warning says model names were not checked.

## [0.55.15] - 2026-12-28

### Changed
- An Antigravity (`agy`) agent file now holds the full text of the skills its profile loads (`skills.load`), so the agent has them from the start and keeps them when `agy` compacts a long conversation. Before, the file only told the model to load them. Each skill names its folder, so its links still work. Run `mars sync` to update your files, and again after you edit a skill. `mars build plugin` does the same. A project agent's file never holds the text of a skill from your `~/.mars`: it names that skill for the model to load. See [loaded skills in an `agy` agent file](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-compilation.md#loaded-skills-in-an-agy-agent-file).

## [0.55.14] - 2026-12-28

### Added
- `mars check --offline` checks a package's own files without fetching its `[dependencies]`, so a reviewer in a sandbox gets a real pass or fail. It warns `dependencies-unchecked`, in text and `--json`, that names from dependencies were not checked. `mars version` still runs the full check. See [Without network](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#without-network).

### Changed
- When `mars check` can't fetch a dependency, the hint names `mars check --offline`.

## [0.55.13] - 2026-12-28

### Added
- A package can name the agent people should start in, with `primary-agent = "lead"` under `[package]`. `mars add --json` reports it as `declared_primary_agent`, under the name it was installed as, so `meridian init --add` can make it the project's default. `mars check` fails if the package doesn't ship that agent.
- `mars link grok` no longer warns that `.grok` is unknown: Grok reads the skills in `.grok/skills/`.

### Fixed
- `mars link --json` now carries the warning about a directory Mars doesn't know, such as a mistyped `mars link codx`, and the warning says how to undo it.

## [0.55.12] - 2026-12-28

### Added
- `[agents.<name>] subagents` in `~/.mars/config.toml`, `mars.toml` or `mars.local.toml` sets which agents an agent is offered, and so whether a subagent may start any. `"..."` keeps the list below, `{ subagent = "x", drop = true }` removes one, and `[]` clears it. A package can't set it for another package's agent.

### Changed
- Launch bundles are now version 5 and carry `subagents`. A Meridian that reads only version 4 refuses them and says so.

### Fixed
- Spaces around a name in an agent's `skills` or `subagents` no longer stop a config drop or a package `rename` from matching it.

## [0.55.11] - 2026-12-28

### Added
- Agent profiles take `standing-context` (boolean, default `true`). With `standing-context: false`, the Meridian hosts (the `meridian` CLI and Meridian Flow) do not give the agent the project's standing orders and instructions or the current work's name, goal and status. Mars validates the key, keeps it in the installed `.mars/agents/` profile, exposes it in the `@meridian-flow/mars-schema` reading (`fields["standing-context"]`) and the field catalog, and writes it to no native agent file or plugin. See [`standing-context`](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-profiles.md#standing-context).

## [0.55.10] - 2026-12-27

### Added
- `@meridian-flow/mars-schema` exports `composeAgent(base, overlays)`: an Agent with its packages' `[package.agents.<name>]` and config files' `[agents.<name>]` applied — ordered models (each an object, with `has-default` and `lost-default`), effort, skills, `append-instructions`, description, invocability, and tool rules — computed by the same code `mars sync` and launches use. See [the package README](https://github.com/haowjy/mars-agents/blob/main/npm/@meridian-flow/mars-schema/README.md).

## [0.55.9] - 2026-12-27

### Added
- A package can add or drop `load` and `available` skills and append instructions on its own or a dependency's agents using `[package.agents.<name>]` in `mars.toml`, propagating through `mars sync`, `mars build plugin`, `mars build launch-bundle`, and `mars-schema`. Both `[package.agents.<name>]` and consumer `[agents.<name>.skills]` use `"..."` inheritance and `{ skill = "x", drop = true }` drops across `~/.mars/config.toml`, `mars.toml`, and `mars.local.toml`. See [mars.toml](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md) and [Schema v1](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md). (#674)

### Fixed
- `mars why <skill>` now counts skills added to an agent by a package's `[package.agents.<name>.skills]` or a consumer's `[agents.<name>.skills]`. (#674)

## [0.55.8] - 2026-12-27

### Changed
- A launch by a model's full ID now also gets what `[models.<alias>]` sets for that model: `default_effort`, `autocompact`, `autocompact_pct` and `harness`. **It can therefore run on another harness than before, and be billed to another provider:** with `[models.terra] harness = "opencode"`, `--model gpt-6.1-terra` now prefers OpenCode, as `--model terra` does. `--harness`, `--effort`, the agent's own settings and rules still win. With several aliases of one model, each setting comes from the first alias, by name, that sets it. See [how to choose between two aliases](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#set-a-models-effort-compaction-and-prompting-guidance).
- The next `mars sync` can update the installed file of an agent that names its model by ID: it gains the effort, and with `every_agent = false` it can move to the alias's harness, for example from `.codex/` to `.opencode/`.
- `mars models resolve <model-id>` shows these settings and the model's `append_instructions`.

### Fixed
- `mars models resolve <model-id>` no longer answers with a longer-named model that one of your aliases also matches (`gpt-6.1-terra` gave `gpt-6.1-terra-healthcare`), and no longer applies the provider of an alias for another model.

## [0.55.7] - 2026-12-27

### Fixed
- Scripts in a package installed from GitHub can be run directly again: Mars keeps the executable bit their author set. Existing installs are corrected by the next `mars sync`, which downloads each package once more.

## [0.55.6] - 2026-12-27

### Changed
- A sync that could not write or remove a file now fails: it exits 3 and `--json` says `"ok": false`. It used to warn and report success. Other targets are still written, and the next sync tries again. The same goes for `add`, `remove`, `rename`, `upgrade`, `repair`, `link`, `unlink`, `override` and `adopt`. If a script runs one of these, check that it handles exit 3.
- These failures are errors that name the path. Codes that changed: `tombstone-remove`, `native-agent-remove` and `config-entry-remove` (for hook files) are now `output-remove-failed`; `dual-surface-mkdir` and `dual-surface-write` are now `native-agent-write`; `skill-schema-error` is now `skill.variant-invalid`; `hook-not-installed` and `mcp-not-installed` are gone, because the line about the file that blocked them (`target-unmanaged-collision`, `target-divergent`, `target-sync-error` or `target-sync-failed`) already says why.
- A `variants/<harness>/SKILL.md` must follow the same frontmatter rules as a base `SKILL.md`. If one in your own project doesn't, for example because of an unquoted colon (`description: Use when: planning`), `sync` stops with exit 2, and `check` and `validate` fail. In a dependency it is a warning, and the base skill's text is used.
- File errors read `could not write <path>: <cause>`, and name the destination instead of a temporary file.
- `add`, `remove`, `rename`, `link`, `override`, `unlink` and `upgrade --bump` say what they changed in `mars.toml` or `mars.local.toml` when they fail partway, since that change stays.

### Fixed
- A skill variant with broken frontmatter is no longer installed as it is, which dropped the skill's `model-invocable: false`. The harness gets the skill's base text and settings.
- `mars adopt` names both paths when it can't move an item, instead of `<unknown>`.
- A valid skill variant no longer warns `skill.nested-skill-md` on every sync.

## [0.55.5] - 2026-12-27

### Changed
- An agent's settings for a model now apply when you launch by the model's full ID, not only by its alias: its `models` entries and `match = { alias = ... }` rules. An ID without a provider takes every alias of the model, including one pinned to a provider (`model = "opencode-go/..."`); an ID with a provider takes only the aliases that fit it. **This can change an agent's permissions, in either direction:** if an entry gives more access than the agent itself, a launch by full ID now gets that access too. With several aliases of one model, the usual order decides, so a looser entry for an alias can win over a stricter one for the ID that comes after it. See [which models a rule matches](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md#model-policies).
- A rule that names a provider (`openai/gpt-6.1-terra`, `openai/*`) applies to the model at that provider, however you name the model. A rule without a provider applies at any provider. `openai` also covers `openai-codex`.
- A `model-glob` without a `/` reads only the model's own name: write `openai/*`, not `openai*`.
- On Pi, an alias with `model = "openai/..."` now runs through `openai-codex`, your ChatGPT subscription, when Pi lists the model under both, as `--model openai/...` already did. Those launches are billed to the subscription instead of your API key. To stay on the API, add `{ provider = "openai-codex" }` to `disabled-models`.

### Fixed
- An alias whose `model` has a provider prefix sends the harness the same model name as `--model` does: Codex and Claude no longer get `openai/...` or `anthropic/...`.
- `--model openrouter/qwen/...` keeps `openrouter/` when Mars has no model list from OpenCode or Pi yet. It used to send `qwen/...`, which names another provider.

## [0.55.4] - 2026-12-27

### Added
- `mars-schema`: `launch_bundle` holds the types of the JSON that `mars build launch-bundle` prints, and `launch_bundle::read` reads one. It refuses a bundle whose `version` it does not support, naming the version found and the one supported. The printed JSON is unchanged.

## [0.55.3] - 2026-12-26

### Upgrade notes
- Projects synced under Meridian (`MERIDIAN_MANAGED=1`) should upgrade the `meridian` binary on `PATH` before syncing `.agy/` hooks so `meridian mars hook run` recognizes `agy 1.6.4`'s `write_file`, `edit_file`, and `Edits` payloads. See [MCP and hooks](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md).

### Added
- Canonical `generate_image` (alias `image_generation`, mapped on Codex and Agy), `generate_speech`, and `generate_music` tool capabilities.

### Changed
- Native agent bodies now place `skills.available` in its own passive paragraph separated by a blank line from `skills.load`, so models check skill descriptions when relevant instead of treating optional skills as startup instructions.

### Fixed
- `agy`: unrestricted Mars-lowered agents now expose all 16 canonical built-in `agy 1.6.4` tools (including `generate_image`, `generate_speech`, `generate_music`, `ask_question`, `define_subagent`, `manage_subagents`, `send_message`, `run_workflow`, `schedule`, and `update_steps`) using `write_file` and `edit_file` instead of deprecated aliases and silent no-ops (`find_by_name`, `grep_search`, `list_dir`, `multi_replace_file_content`).
- `agy`: translated `PreToolUse` / `PostToolUse` hooks and `mars hook run` now match and translate `agy 1.6.4`'s `write_file`, `edit_file`, and `read_file` tool names and `Path`, `Content`, `Target`, and `Replacement` arguments while keeping 1.5.x compatibility.
- `agy`: a translated `Edit` hook now sees every edit of a multi-edit `edit_file` call (`tool_input.edits`, plus `old_string`/`new_string` joining all hunks) so guards can block bad edits, and rewrites of `edits` go back as `agy`'s `Edits`.
- `agy`: a hook matcher naming `Glob` or `Grep` now warns that `agy 1.6.4` has no such tool (it searches through `run_command`), so the matcher fires only on older 1.5.x releases.
- `agy`: hook `updatedInput` rewrites on untranslated tools (such as MCP tools) now preserve the tool's original argument names and array shapes instead of renaming colliding keys like `content`.

## [0.55.2] - 2026-12-26

### Fixed
- A sync killed while installing a renamed skill no longer blocks every later sync, or reports the skill as your own edit (#654).

## [0.55.1] - 2026-12-26

### Added
- `@meridian-flow/mars-schema`: `selectItems` returns `renames`, every name a `rename` gives an item and the package that wrote it. Use it to point an Agent that names a skill or another Agent at the name it was installed under. It is absent when nothing is renamed.

## [0.55.0] - 2026-12-26

### Upgrade notes
- If a package you use has a `rename` for one of its own dependencies, it now takes effect, so items can change name. Run `mars sync` once before `mars sync --frozen`, and upgrade everyone on the project together: 0.54 and 0.55 write different `mars.lock` files. See [when two packages ship the same name](https://github.com/haowjy/mars-agents/blob/main/docs/packages.md#when-two-packages-ship-the-same-name).
- If your own `rename` puts something in another folder (`custom/rev.md`), the next sync moves it to its normal place under the same name. A skill's path that ends in `.md` loses that ending in its name: update any `skills:` list that has it. If the sync says an item was left out until the next one, run `mars sync` again.
- A project with no `rename`, in its own `mars.toml` or in its packages, needs no change.

### Changed
- A `rename` in a package's own `mars.toml` now applies in the projects that install it. It was ignored without a message. Your project's own `rename` wins, then the nearest package's, and agents follow the final name. A name that can't be used on every machine, or that the package already gave another item, is ignored, and each sync says so until it is fixed or your project renames the item itself. If a package you use already has such a `rename`, run `mars sync` once before `mars sync --frozen`, and upgrade everyone on the project together: 0.54.0 and this version write different locks.
- `@meridian-flow/mars-schema`: `selectItems` returns `name` when a `rename` gives an item another name. Find the item by `slug` and install it under `name ?? slug`. `requests` now accepts `rename`. `missing_skills` no longer lists a skill that is installed under the name a `rename` gave it.

### Fixed
- A `rename` to any folder, such as `custom/rev.md`, now installs the item under its name in its normal place. It used to land where no harness found it. Each sync says that the folder isn't used and gives the line to write. An item already in such a folder moves on the next sync; if its folder was inside another skill's new one, a second sync finishes the move, and the first says so. (#653)
- A skill renamed to a path in another folder that ends in `.md`, such as `custom/y.md`, is now named `y`; 0.54.0 named it `y.md`. Update any `skills:` list that names it; `mars validate` shows them.
- When a host such as Meridian provides a skill that a package also ships, and a linked target such as `.claude` takes no host skills, `mars sync` warns that the target has no copy and says how to get one. (#644)
- Two agents or two skills with one name no longer both install when a `rename` puts one at its own path, which left `mars.lock` incomplete. One installs. If a sync then reports a file as unmanaged, copy aside any edits you made to it, then run `mars sync --force` to take it over.
- `mars rename` accepts a plain name, refuses one that is taken, and prints the entry to add when the package isn't in your `mars.toml`.
- A `rename` in your `mars.toml` with no usable name, such as an empty or too long one, is an error that names the entry.

## [0.54.0] - 2026-12-26

### Upgrade notes
- Copies Mars renamed to `<name>__<package>` are removed on the next sync, and one is installed as `<name>`. Names you chose with `rename` stay. Update anything that names the old copies, and run `mars sync` once before `mars sync --frozen`. See [when two packages ship the same name](https://github.com/haowjy/mars-agents/blob/main/docs/packages.md#when-two-packages-ship-the-same-name).
- Before your first 0.54 sync, look for `[agents.*]`, `[skills.*]` and `fanout` names that contain `__` (names an older Mars made up) or that use an agent's `name:` where its filename differs. Write the plain name or the filename, or those settings stop applying. If you also add a `rename` to keep both copies, correct these names in the same edit: `mars sync` and `mars validate` warn about them only while the clash is there. See [`name`](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-profiles.md#name).
- An agent goes by its filename everywhere. If its `name:` differs, the next sync renames its Claude, Codex and other native files, and keeps any you edited. Upgrade everyone on a project together, because 0.53 and 0.54 name these files differently.
- `settings.agent_emission` and `settings.meridian.agent_copy` are no longer read. A project that sets one still syncs, and the warning gives the `native_agents` line to write instead. See [agent_emission and agent_copy](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#agent_emission-and-agent_copy).

### Added
- `exclude` can leave out a dependency's MCP server, by its path: `exclude = ["mcp/<directory>"]`. The warning about two packages shipping one server gives the entry to write. A bare name never matches a server, so existing `exclude` lists behave as before.
- Sync warns when an `[agents.*]`, `[skills.*]` or `fanout` name is another agent's `name:`, or is the name an older Mars gave one side of a clash your packages still have (`reviewer__base`).

### Changed
- When two packages ship an agent, skill or hook with the same name, Mars installs one and warns about the other, instead of renaming both (or, for hooks, failing). Your own `.mars-src` copy wins, then a package in your `mars.toml` over one that only another package depends on, then the one listed first. To keep both agents or skills, `rename` one. MCP servers already followed this order.
- When several packages ship an agent or skill that is also in your `.mars-src`, their agents now use your copy.
- An agent's name is its filename in every harness and command. `name:` in its frontmatter no longer renames it.

### Removed
- The `agent_renamed` and `skill_renamed` error codes, and the `auto-rename-collision` and `config-entry-collision` warning codes. An item left out is reported as `provided-shadowed`.
- `settings.agent_emission` and `settings.meridian.agent_copy`, deprecated in 0.50. Use `[settings.native_agents]`.

### Fixed
- `mars rename` works on an item that was already renamed.
- A warning that a user-level item was not installed appears once, instead of on every sync in some projects.
- A package in your `mars.toml` keeps its own place in the order when an earlier package also depends on it.
- After you `rename` one of two same-named skills or agents to keep both, your own agents keep using the one with the plain name. Only the renamed package's agents follow the new name. When nothing else in your project has the old name, every agent in it follows the rename.
- What you have at the user level no longer changes how a project's agents are written, so `mars sync --frozen` passes for teammates.
- After you delete `.mars/` and a target folder, the next `mars sync` writes a host's or the user level's agents again, instead of warning about local changes to missing files.
- Two agents with the same `name:` no longer overwrite each other's Claude or Codex file on every sync.
- `mars rename` renames only the item the last sync installed at that path, and only to a name nothing else has. Otherwise it leaves `mars.toml` unchanged and says why.

## [0.53.7] - 2026-12-25

### Changed
- `mars sync` and `mars upgrade` are faster when little or nothing has changed: about a third less local time on a project with several packages. Mars no longer resolves the same folders again and again, or starts `git` for packages that are in no repository.

## [0.53.6] - 2026-12-25

### Changed
- `mars upgrade`, `mars outdated` and `mars sync` look up public GitHub packages with one direct request per repository instead of `git ls-remote`, which makes a check for updates about 0.1 s faster. Private repositories, SSH URLs, URLs with a token and other hosts still go through git.
- Downloads from GitHub follow your git config: a URL that `insteadOf` rewrites, or that git sends through `http.proxy`, is fetched with git. If you rewrite GitHub to SSH, the first download of a package is slower. See [GitHub times out, or your network needs a proxy](https://github.com/haowjy/mars-agents/blob/main/docs/troubleshooting.md#github-times-out-or-your-network-needs-a-proxy).

### Fixed
- A GitHub connection that never answers no longer hangs the lookup of a public package: Mars tries three times, then stops with an error.
- `version = "main"` picks the branch `main`, not another branch whose name ends in `/main`, such as `changeset-release/main`. If your lock holds the wrong commit, `mars sync` keeps it; `mars outdated` shows the move and `mars upgrade` makes it.
- Public GitHub packages download behind a company certificate that git trusts.
- Mars uses the same proxy variables as git for GitHub: `HTTPS_PROXY` before `ALL_PROXY`, and never `HTTP_PROXY`.
- When GitHub keeps answering "too many requests" (HTTP 429), Mars tries git, which may have your login, instead of stopping.

## [0.53.5] - 2026-12-25

### Fixed
- A GitHub package download that stalls, loses its connection or gets a server error (HTTP 5xx) is tried up to three times, so one bad download no longer fails the whole `mars sync` or `mars upgrade`.

## [0.53.4] - 2026-12-25

### Changed
- Pinning or narrowing an alias no longer lets some of its models past a `{ model = "..." }` entry in `disabled-models`. An entry covers what its alias means in the installed packages (or Mars's built-in alias), in its own file, and in the files below it (lowest first: `~/.mars/config.toml`, `mars.toml`, `mars.local.toml`). **Newly disabled:** if you disabled `opus` and any config file also sets `[models.opus]` to a `model`, a smaller `match` or a wider `exclude`, every Opus version is now off, not only the ones that table names. To keep some running, replace the entry with a `{ model-glob = "..." }` for just the versions you want off. See [Disable models, labs, or providers](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#disable-models-labs-or-providers).
- **Newly disabled:** `{ model = "opus" }` turns Opus off even when your packages or config files define other aliases but not `opus`. It used to disable nothing and warn. The same goes for the other built-in aliases: `sonnet`, `haiku`, `codex`, `gpt` and `gemini`.
- **No longer disabled:** a higher file's `[models]` doesn't change what a lower file's entry covers. If you disable `opus` in `~/.mars/config.toml` and a project's `mars.toml` points `opus` at a GPT model, that GPT model now runs there, as `-m opus` too, and every Opus version is off. An entry for an alias that only a higher file defines disables nothing: put it in that file, or disable the model by name.

### Fixed
- `disabled-models = [{ model = "opus" }]` keeps every Opus version off when you also pin `[models.opus]` to one version. The pin used to shrink the entry to that version, so the others ran.
- For `@meridian-flow/mars-schema`: `resolveAppendInstructions` judges `disabled-models` the same way, with `layers` lowest first. `matchDisabledModels` is unchanged, but call it once per table of aliases that applies and add up the results, instead of merging the tables. It doesn't add Mars's built-in aliases.

## [0.53.3] - 2026-12-25

### Added
- `mars upgrade --diff --json` marks each entry of `dependencies_moved` with `optional`: `true` when `mars sync` would keep the locked version, so a script can offer the upgrade and take no for an answer. See [mars upgrade](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-upgrade). (#627)
- The `--json` report of every command that syncs has `has_changes`: whether the run changed anything or, with `--diff`, would. Read it instead of adding up the counts. See [mars sync](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-sync). (#627)

### Changed
- `mars upgrade` and `mars outdated` take less than half the time on a project whose packages depend on other packages: they look up the sources in `mars.lock` together instead of one level at a time. A project with 8 or more direct dependencies gains less, because its own dependencies fill the 8 lookups Mars makes at once.
- `mars sync` is faster when the packages are already downloaded, and `--diff` compares the target folders in parallel.
- A sync that changes only `mars.lock` says `updated mars.lock`, and `mars upgrade --bump` that changes only a version in `mars.toml` no longer says "already up to date".

### Fixed
- `mars sync --diff` no longer lists a generated hook file as a pending write when the sync would leave it alone, because you edited it or Mars didn't install it. It gives the sync's warning instead.

## [0.53.2] - 2026-12-25

### Changed
- A link from a package's hook, MCP server or bootstrap folder to a file elsewhere in the same repository, but outside the package's `subpath`, now stops the sync, as it already did for skills. The same goes for links out of a project's own `.mars-src/`. Replace the link with a copy of the file. See [links inside a package](https://github.com/haowjy/mars-agents/blob/main/docs/publishing.md#links-inside-a-package).
- A `.gitignore` that is itself a symlink is no longer read for ignore rules, as in git.

### Fixed
- `mars check` reports every package that a consumer's `mars sync` would refuse to copy, such as one with a link that leaves it.
- A link to a folder inside the package now installs from hook, MCP server and bootstrap folders; it used to fail the sync with an I/O error.

### Security
- `mars sync` refuses a package whose symlink points outside the package's own folder, wherever the link sits, and names the package and the link. Before, some of those links were followed and the file they pointed at was copied into the project. Update Mars if you install packages from people you don't know.

## [0.53.1] - 2026-12-25

### Changed
- Cached positive `claude auth status` checks for 60 seconds (`MARS_PROBE_CACHE_TTL_SECS`) through the shared probe cache (`availability/claude-auth.json`), keyed by a SHA-256 hash of auth-affecting environment variables so config directory or account changes re-check immediately and negative or unknown results are never cached.

## [0.53.0] - 2026-12-25

### Changed
- Mars now follows every covering `.gitignore` in a package's source tree (each `.gitignore` from the repository or package root down to the item, plus any `.gitignore` inside the item) using real gitignore semantics (negations, nested files, directory patterns, literal braces) and removes all built-in default skip lists from discovery, packaging, and hashing. Files shipped by a package (tracked in git or present in a clean commit export) always install and publish regardless of `.gitignore` rules.
- `@meridian-flow/mars-schema` (WASM) adds `matchIgnored` so JavaScript callers share the same `.gitignore` matcher.

### Fixed
- Running scripts inside an installed skill, hook, or MCP server (such as Python generating `__pycache__/*.pyc`) no longer marks the item locally modified or emits target-divergence warnings when covered by a `.gitignore`. When an unignored file appears in an installed item, Mars emits a single warning naming the path and the `.gitignore` line that silences it, and adding that line takes effect on the next `mars sync` without `--force`.

## [0.52.3] - 2026-12-25

### Added
- `[package].repository` in `mars.toml`: `mars build plugin` writes it to Claude and Antigravity `plugin.json`, OpenCode `package.json`, and the Claude marketplace entry.
- Each built plugin tree (`plugin/claude/`, `plugin/agy/`, `plugin/opencode/`) now carries `.mars-provenance.json`, naming the package, version, repository, and commit every shipped agent, skill, hook, and MCP server came from. See [Trace an item to its repository](https://github.com/haowjy/mars-agents/blob/main/docs/publishing.md#trace-an-item-to-its-repository).

### Fixed
- `mars build plugin` no longer records an empty version for a folder dependency whose `[package]` has none.

## [0.52.2] - 2026-12-25

### Changed
- `mars -h` lists the agent field, skill field, harness output and JSON output pages, and `-h` for `list`, `why`, `remove` and `validate` points at the page that teaches the command.

### Fixed
- User docs: corrected statements about restriction warnings, hand-edited files, `agy` plugin hooks, model aliases and `mars outdated`, and added missing flags, fields and examples.
- `mars check` accepts a package without agents or skills when it ships something else a consumer receives: exported hooks, MCP servers, bootstrap docs, `[models.*]` aliases, or `[dependencies]`. See [how to ship model aliases on their own](https://github.com/haowjy/mars-agents/blob/main/docs/publishing.md#ship-model-aliases-without-agents-or-skills).
- `mars check` reports a broken `mcp.toml`, and bootstrap docs that are missing or share a name. For a package with agents or skills, `mars version` now refuses broken bootstrap docs and an alias that has only a `note`; a consumer's `mars sync` already failed on such a package.
- `mars sync` no longer warns that nothing is installed from a package that ships only MCP servers.

## [0.52.1] - 2026-12-24

### Added
- `[settings] disabled-models` accepts `{ model = "..." }`. An alias such as `neon` disables every model its `match` takes (minus `exclude`) plus its pinned `model`, older versions and other hosts included; any other value disables the model of that name. A file with one needs `min_mars_version = "0.52.1"`; Mars 0.52.0 refuses it. See [Disable models, labs, or providers](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#disable-models-labs-or-providers).
- `@meridian-flow/mars-schema`: `matchDisabledModels` takes the aliases as a third argument, and throws for a `{ model }` entry without them (`{}` for none).

### Fixed
- 0.52.0 is installable from PyPI: the release job no longer fails while packing the source archive.

## [0.52.0] - 2026-12-24

### Added
- `[settings] disabled-models` accepts `{ lab = "..." }`, `{ provider = "..." }`, and `{ model-glob = "..." }` entries, which add up across `~/.mars/config.toml`, `mars.toml`, and `mars.local.toml`. Agent model lists skip disabled models, a disabled provider leaves a model its other routes, asking for a disabled model (`--model` / `mars models resolve`) fails naming the file that disabled it, `mars sync` never writes a disabled model into an agent file, and `mars agents list`, `mars agents show` and `mars models list` leave disabled models out, saying what was left out and which file did it (`mars models list --all` still shows them). Mars 0.51 ignores this setting without saying so: set `min_mars_version = "0.52.0"` where it matters. See [Disable models, labs, or providers](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#disable-models-labs-or-providers).
- `@meridian-flow/mars-schema` now reads `config.toml` and `mars.local.toml` through `read`, reads `[settings] disabled-models` independently of other `[settings]` errors, and exports `matchModelGlob`, `modelLab`, `modelLabs`, `matchDisabledModels`, and `editToml`, which adds or removes one array entry and keeps the file's comments, layout and line endings.
- `append_instructions` (also `append-instructions`) adds text to the system prompt. Set it under `[settings]` for every launch, on `[models.<alias>]` for a model, on `[agents.<name>]` for an agent, or on an agent's `models` entry or a `model-policies` rule for an agent on one model. Texts are added in that order. It takes a string or a list. A higher config file replaces the lower one's text; a text that is only `...`, as a list item or the whole string, stands for the layer below; `""` or `[]` clears it. A package's `[settings]` text is ignored. Mars 0.51 can't read a file that has it in a rule's `override`. See [Append instructions to a model or agent](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#append-instructions-to-a-model-or-agent).
- The launch bundle lists each text in `append_instructions` (`{source, name, file, text}`) and includes it in `prompt_surface.system_instruction`. Synced native agent files carry it too, except `.agy`. Plugin builds leave out the `[settings]` text. `mars agents show`, `mars models resolve` and `mars models aliases` show it.
- `@meridian-flow/mars-schema`: `resolveAppendInstructions(rows, launch)` returns the same texts in the same order as the launch bundle, and the types include the key wherever it is allowed.

### Changed
- `mars agents set --models` keeps the settings (`when`, `no-fallback`, `effort`, `approval`, `sandbox`, `network`, `append_instructions`) that a model it names already has in the file. 0.51 replaced them with plain names. The command prints each setting it kept and its value, and says when a model stays on request; `--json` has them in `kept_settings` and `on_request`. To remove a setting, edit the file. See [the one-command path](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#the-one-command-path).
- `cross-family: lab` now works for models that models.dev names no lab for, when it knows the lab of models named like them (`grok-4` is xAI's, `openai/chatgpt-4o-latest` is OpenAI's). 0.51 treated them as unknown: the agent stayed on its default, or skipped such a backup. An agent can now run on a different model in its list, with that model's `approval` and `sandbox`.
- `settings.agent_emission` and `[settings.meridian.agent_copy]` keep working in 0.52, with their deprecation warning. They are removed in 0.53, not 0.52.

## [0.51.1] - 2026-12-22

### Fixed
- `meridian-flow` tool projection: `agent` now maps only to `spawn` and `thread_message`, instead of also denying read-only conversation inspection tools (`thread_ls`, `thread_history`, `thread_report`). Read-only leaf subagents such as `session-miner` can now deny `agent` without losing access to chat history in Meridian Flow.

## [0.51.0] - 2026-12-22

### Added
- `mars sync` and `mars validate` warn when a project's agent uses a skill that only your user level (`~/.mars`) supplies. It works for you, and anyone else runs the agent without the skill. See [Skills only you have](https://github.com/haowjy/mars-agents/blob/main/docs/cli/user-level.md#skills-only-you-have).

### Changed
- A skill with `model-invocable: false` stays loadable in a harness's folder, and in a built plugin, while an Agent there lists it. Before, the harness hid it from that Agent too. A `false` skill no Agent lists is still for the user only, where the harness can hide it (OpenCode and Antigravity can't). A package whose Agents rely on this sets `requires-mars = ">=0.51.0"`. See [`model-invocable`](https://github.com/haowjy/mars-agents/blob/main/docs/config/skill-compilation.md#model-invocable).
- `settings.agent_emission` and `[settings.meridian.agent_copy]` keep working in 0.51, with their deprecation warning. They are removed in 0.52, not 0.51.

### Fixed
- `model-invocable: false` now works on Codex. Mars wrote the setting to `openai.yaml`, which Codex does not read; it now writes `agents/openai.yaml`, keeps the other keys of a package's own file, and removes the old one.
- `mars.lock` records the right checksum for a project item that a user-level item replaces, when a rename or `[package.tools]` applies to it, so teammates' locks no longer differ over it.

## [0.50.9] - 2026-12-22

### Fixed
- A project no longer changes the version of your user-level packages (`~/.mars`). When both used the same package and the project needed an older version, the project's sync moved your copy to it too.
- A project's agent no longer pulls a skill out of a user-level package you filtered to leave it out. The sync reports the skill as missing instead. In the same way, a user-level agent no longer pulls in a skill the project left out.
- `mars --user override` on a package that another of your packages depends on no longer makes project syncs fail.
- A dependency list in a `mars.toml` inside `~/.mars/.mars-src` or a host's bundle is ignored in project syncs, as `mars --user sync` already did. Declare user-level packages in `~/.mars/mars.toml`.
- An error about a user-level package says so and names the command to run, `mars --user sync`.

## [0.50.8] - 2026-12-22

### Upgrade notes
- A project that uses `exclude` on a dependency may gain items on its next `mars sync`: the ones that package takes from its own dependencies. To take only some items of a package, list them with `agents` or `skills`. See [filter mode rules](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#filter-mode-rules).

### Fixed
- `exclude` on a dependency leaves out only the items it names. It also used to drop every agent and skill the package takes from its own dependencies.

## [0.50.7] - 2026-12-22

### Fixed
- `mars sync` no longer warns that a user-level package's item is not installed when the project's packages install an identical copy. `mars sync --verbose` still lists it, and copies that differ still warn.

## [0.50.6] - 2026-12-21

### Upgrade notes
- The next `mars sync` may add agents and skills that a package you install whole lists from its own dependencies. A package entry that uses `exclude`, and any entry of a user-level package with no filter, also brings that dependency's exported hooks, which run commands; an `agents` or `skills` list never brings hooks. If an added name matches one another package already installs, Mars renames both and warns, as it does for any collision; if two packages ship a bootstrap document of the same name, the sync stops and names both. To leave items out, filter your entry for the package that lists them. See [filter mode rules](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#filter-mode-rules).

### Fixed
- Installing a package whole now also installs the agents and skills it lists from its own dependencies. Before, a dependency entry with a filter installed nothing, so a project that installed `creative-writing-skills` never got the `cold-reader` and `kb-lead` agents it lists. Picking items from a package still brings in none of its dependency entries.
- A user-level package's own dependencies now reach your projects, and no longer mix with a project dependency of the same name or enter the project's `mars.lock`.
- Mars warns when a package you install lists an agent or skill that its dependency no longer ships.

## [0.50.5] - 2026-12-21

### Fixed
- Terminated timed-out model/auth probe and synchronous hook subprocess trees on Windows using Job Objects (`CREATE_NO_WINDOW`) and bounded pipe drains so `mars models list`, `mars link`, and synchronous hooks no longer hang when a harness shim or shell spawns lingering grandchildren (such as `opencode.cmd`).

## [0.50.4] - 2026-12-21

### Changed
- Model catalog refresh now deduplicates background workers and serializes foreground refreshes with a single OS `FileLock` (`.models-cache.lock`), removing the 120-second `.models-cache.refresh-claim` JSON lease and claim-token machinery so crashed refreshes release immediately.

## [0.50.3] - 2026-12-21

### Fixed
- `mars version --force` now clears the `Checking package...` TTY progress line before printing forced-check warnings.
- `mars outdated` deduplicates identical transitive version constraints while preserving first-seen order.
- Moved all Architecture Atlas Mermaid diagrams out of `::: tabs` blocks so they render as interactive SVGs, updated shifted source anchors (`package.rs:824`, `archive.rs:190`) and `v0.50.2` stamp, and added a regression check in `tests/atlas_check.rs`.

## [0.50.2] - 2026-12-21

### Added
- `mars upgrade --diff` dry-run preview showing what an upgrade would change without modifying disk.
- Single-line TTY-only `stderr` progress updates during dependency resolution, package fetching, foreground model-catalog refreshes, target syncing, and `mars version` releases (silent in `--json` and non-TTY pipes, Windows-safe space-padded clear).

### Changed
- Dependency resolution now drives `mars_schema::resolve`'s `Outcome::Needs` frontier in parallel (up to 8 concurrent workers) and reuses a shared `ureq::Agent` connection pool for GitHub tarball downloads.
- `mars outdated` now resolves through the same `Mode::Upgrade` frontier engine as `mars upgrade` (covering transitive dependencies, marketplace plugins, and commit advances on `ref:`-pinned dependencies).
- `mars sync` no longer runs synchronous network upgrade-hint checks on every run, keeping locked syncs offline and fast (`--no-upgrade-hint` remains accepted as a deprecated no-op flag; `upgrades_available` and `upgrades` stay in JSON output as `0` and `[]`).
- `mars sync` now stages normalized package trees in an ephemeral `TempDir` instead of publishing `.mars/staging`, and automatically cleans up any legacy `.mars/staging`, `.mars/.staging.pending`, or `.mars/.staging.old` directories.

### Fixed
- Fixed host-wide git cache lock collision where `cache_path.with_extension("lock")` collapsed all `github.com_*` entries to `github.lock`, and skipped warm-cache `git fetch --tags` when the requested commit is already present locally.
- Fixed private HTTPS GitHub repositories failing with `CommitUnreachable` on unauthenticated tarball HTTP 401/403/404 by falling back to `git_cli` (which uses git credentials), and replaced `archives/<key>.lock` with lock-free unique `.tmp-*` staging directories shared by archive downloads and git commit exports.
- Eliminated ~30+ redundant `git ls-files` spawns during bootstrap discovery and wasted `prepare()` normalization in `recheck()`.

## [0.50.1] - 2026-12-18

### Fixed
- Treat OpenCode's model listing (`opencode models`) as credential-gated so models listed by OpenCode route as `eligible` instead of `unverified` (`auth_unchecked`), stopping agents from falling back past working OpenCode routes.
- Keep harness verification ranking within one model instead of swapping to a backup model on inconclusive auth or passthrough listings.
- Replace `"on linked harnesses"` in fallback and exhaustion messages with the skipped model's actual reason.
- Stop treating Pi probe timeouts and startup failures as `incompatible_harness`; only missing `--help` flags mark Pi incompatible.
- Serve recent cold probe failures from disk within the probe cache TTL instead of re-probing synchronously on every command (`--refresh-models` still retries immediately).
- Cap probe timeout wall time by signalling the child process group on Unix and detaching stdout/stderr reader threads on timeout.

## [0.50.0] - 2026-12-17

### Upgrade notes
- `mars provide`, `--fallback-root` and opening `--root ~` as a project are removed (deprecated since 0.41). A project that used `mars provide` is cleaned up on its next `mars sync`: the skill copies `.mars/provided.lock` records, the lock and `.mars/provided/` are removed. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#mars-provide).
- `settings.agent_emission` and `[settings.meridian.agent_copy]` are replaced by `[settings.native_agents]` (`harnesses`, `every_agent`). The old keys still work in 0.50, with a warning that prints the exact replacement, and are removed in 0.51. An explicit `harnesses` list now applies outside Meridian too. See [Emission Control](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-compilation.md#emission-control).
- Every item kind now follows one layer order: the project's own items, then the user level's own items (`~/.mars/.mars-src`), then a host's bundle (Meridian's built-ins), then project packages, then user-level packages. Skills, hooks and MCP servers used to put packages ahead of the host. While a host is present, an item named `*__<host>` (such as `*__meridian`) is refused if it is the project's own and skipped with a warning if a package or the user level ships it. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-sync).
- Mars stamps every target agent file it writes with a `# managed by mars` comment (inside Markdown frontmatter, or line 1 of Codex TOML). Files an older Mars wrote are stamped on the next sync. See [project items](https://github.com/haowjy/mars-agents/blob/main/docs/project-items.md#bring-a-file-you-already-have-under-mars).
- On a machine with a host bundle, `mars.lock` records a package item the host displaces with its canonical `.mars` output only, for every kind. A machine without the host writes the package's full outputs, so `mars.lock` differs between the two. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-sync).
- Teams that commit target folders such as `.claude/agents/`: `mars sync` now writes user-level and host built-in content into those files whether or not git tracks them, so they can appear in `git status`. Files Mars creates that git does not track stay in Mars's `.git/info/exclude` block. See [committing target folders](https://github.com/haowjy/mars-agents/blob/main/docs/cli/user-level.md#committing-target-folders).

### Added
- `[settings.native_agents]`: `harnesses` lists the harnesses that get native agent files (default: every configured target outside Meridian, none under it) and `every_agent = true` writes every agent regardless of routing. Plugin-hosted harnesses whose agents Meridian does not deliver (`.agy`) always get them.

### Changed
- An agent file in a target `mars.toml` names that has no `# managed by mars` stamp and no lock record (a hand-written `.claude/agents/explorer.md`) is adopted in place as the project's own agent: `.mars/`, the other targets, `mars agents show` and `mars build launch-bundle` all serve it, and the file is never moved or rewritten. Claude and Meridian now run the same copy (#572).
- Launch lookups (`mars build launch-bundle`, `mars agents`, `mars skills`) serve the winner `mars sync` recorded instead of ranking layers again. A host's winning item is read from `--provided-root` in place, so a host upgrade takes effect without a sync; the bundle is the fallback only for names no sync recorded.
- Native agent files for every harness pick their model through the same router `mars build launch-bundle` uses.
- An updated native agent file prints `~` in sync output instead of `+`.
- `mars sync` no longer asks git which files it tracks or ignores: a host's or the user level's winning content is written to every target copy and shared config file (`.mcp.json`, `.codex/config.toml`, hook settings), tracked or not. A user-level or host remote MCP server whose `headers` hold a literal value is skipped with a warning so credentials stay out of project config files (use `{ from = "env", var = "VAR" }` instead).
- Mars writes `.mars/.gitignore` (`*`) when creating or opening a project store so git ignores `.mars/` automatically (and `mars doctor` no longer warns `mars-not-gitignored`). Mars's `.git/info/exclude` block lists only the target files and shared config files it writes for this machine, written once from the lock after a sync, and no longer warns when another work tree's block hides a file you commit.

### Deprecated
- `settings.agent_emission` and `[settings.meridian.agent_copy]`, removed in 0.51.

### Removed
- `mars provide`, `.mars/provided.lock` and `.mars/provided/` staging.
- `--fallback-root` on `mars agents`, `mars skills` and `mars build launch-bundle`.
- `--root ~` opening a legacy home project.
- `[settings.meridian.agent_copy] include_fanout` (deprecated in 0.49).

### Fixed
- A committed agent file Mars wrote (with its `# managed by mars` line) in one target no longer removes a host's agent of that name from `.mars/` and every other target.
- `mars.lock` no longer records a checksum for a file Mars did not write.
- Outside a project, a user-level package no longer outranks a host's agent in lookups.
- Upgrading from 0.49 after deleting `.mars/` no longer adopts the agent files 0.49 wrote for a host or the user level as the project's own: files listed in Mars's `.git/info/exclude` block are Mars's.
- A target agent file Mars wrote whose record was lost (`.mars/` deleted) is saved to `.mars/conflicts/`, with a warning, before it is replaced when it differs from what Mars would write.
- `mars agents show`, `mars skills show` and `mars build launch-bundle` say to run `mars sync` when the item the last sync installed from the host is now excluded, instead of "not found".

## [0.49.5] - 2026-12-17

### Fixed
- Preserve `skill(name): deny` when projecting an Agent's tool rules to Meridian Flow.
- Stop warning that a named skill allow grants nothing on Meridian Flow when the skill tool is already granted.

## [0.49.4] - 2026-12-16

### Added
- Give every enum option in `fieldCatalog(kind)` a one-line summary. Add `toolCatalog(host)` and `effortOptions(host)` so editors can offer tool keys and reasoning levels from Mars instead of maintaining their own lists.

## [0.49.3] - 2026-12-16

### Added
- Add `fieldCatalog(kind)` to `@meridian-flow/mars-schema`: every Agent or skill frontmatter field Mars reads, with its value shape, default, status and summary.

## [0.49.2] - 2026-12-16

### Changed
- Use `matchToolPattern(capability, pattern, subject)` instead of `matchBashPattern` to match shell commands, literal skill names, and concrete MCP tools. The matcher distinguishes a non-match from a scope with no defined meaning.

## [0.49.1] - 2026-12-16

### Added
- Export `matchBashPattern` from the Mars schema package so Flow can enforce scoped shell restrictions with Mars's pattern meaning.

### Fixed
- Project shell command scopes and the web tools onto Meridian Flow instead of marking those tools absent.

## [0.49.0] - 2026-12-16

### Changed
- A host bundle's **agents** (`--provided-root`; Meridian's built-in `explorer`, `session-miner`, `web-researcher`, `inbox-router`) now outrank installed project packages and the user level, in `mars sync` and in lookups (`mars agents`, `mars build launch-bundle`). The project's own `.mars-src` items and files it committed in a target still win. Skills, hooks and MCP servers keep packages and the user level ahead of the host. Pass `--exclude-provided <name>` to keep a package's or user-level agent of the same name.
- `mars sync --provided-root` installs a host's agents into every managed target (such as `.claude/agents/`), not only plugin-hosted targets like `.agy`, and loads the host whenever one is given. Host skills, hooks and MCP servers still go only to `.agy`.
- `mars.lock` stays the same with and without a host: a displaced package agent's record is kept in `mars.lock` by every command that writes the lock (`sync`, `unlink`, `rename`, `repair`, `upgrade`, …), and `.mars/machine.lock` overrides it on read.
- `mars rename` on an agent a host shadows renames the package's copy; renaming a host-only or user-level item fails with a message naming where it comes from.

### Fixed
- `mars sync --force --provided-root` no longer overwrites a committed target agent file (such as a tracked `.claude/agents/<name>.md`) with the host's copy, and lookup serves the committed copy too.
- A user-level agent renamed in a collision (`<name>___user-<pkg>`) no longer escapes the project's claim on its original name.

## [0.48.1] - 2026-12-15

### Fixed
- `mars sync` now warns when a dependency's `agents`, `skills` or `exclude` names an item the package doesn't have (`selection.item-missing`), as the docs already said it did; before, the name was dropped without a word. `selectItems` in `@meridian-flow/mars-schema` returns the same warning in `diagnostics`. (#565)
- `@meridian-flow/mars-schema` now loads in Cloudflare Workers. A `workerd` export condition instantiates the WebAssembly on import, so a Worker uses `import { inspect } from "@meridian-flow/mars-schema"` with no `init`, typed like the Node build. `./web` and `./mars_schema_bg.wasm` are also exported, for a bundler that sets `workerd` but cannot import a `.wasm` file as a `WebAssembly.Module`. (#564)

## [0.48.0] - 2026-12-15

### Added
- `mars build plugin` now also builds an Antigravity plugin at `<dir>/agy/`, which installs with `agy plugin install <dir>/agy` or `agy plugin install https://github.com/<owner>/<repo>/tree/<branch>/<dir>/agy`. Agents get an explicit `tools` list in Antigravity's tool names and no `model` (an Antigravity agent file only accepts the tiers `pro`/`flash`/`flash_lite`, which `agy` maps to fixed models rather than the ones `agy models` lists; with no `model`, an agent runs on its session's model), and skills keep their bare names, as Antigravity lists plugin skills unprefixed.
- Translated `[hooks]` are left out of the Antigravity plugin tree with a `plugin-agy-translated-hooks` warning because they need `mars` at runtime; add a native Antigravity hook (`[targets.".agy"]`) to ship a hook in the plugin (translated hooks still install on `mars sync` to `.agy`).

### Fixed
- Antigravity agents that may delegate now get Antigravity's subagent tool (`invoke_subagent`) in their `tools` list, in both `mars sync` to `.agy` and the new plugin tree, so an orchestrating agent started with `agy --agent <name>` can hand work to other agents; agents with `agent: deny` still can't.
- A skill folder now ships only what git doesn't ignore, so a package with a Python venv or `node_modules` inside `skills/<name>/` no longer fails `mars sync` and `mars build plugin` with `authored package entry escapes package root`. Nested `skills/<name>/` folders and flat root skills follow the same rule in sync, plugin builds and `mars check`; outside git, `.venv`, `node_modules`, `__pycache__`, `.direnv`, `build`, `dist` and `target` inside a skill folder are skipped. A path dependency that had ignored files in a skill updates cleanly on the next sync; a plugin built by an older Mars reports that it needs a rebuild.

## [0.47.7] - 2026-12-12

### Added
- `mars build launch-bundle` now accepts `--inherited-rank <below-profile|above-profile>` (default `below-profile`), letting callers rank `--inherited-*` settings above the agent's profile and `[agents.<name>]` overlay for same-agent `--from` launches while keeping inherited models and harnesses skippable with a warning when unrunnable.

## [0.47.6] - 2026-12-12

### Added
- `mars build launch-bundle` now accepts `--inherited-model`, `--inherited-harness`, `--inherited-effort`, `--inherited-approval`, and `--inherited-sandbox` to carry source-session defaults below an agent's profile and `[agents.<name>]` overlay and above `[settings]` config defaults, reporting provenance `inherited`.

## [0.47.5] - 2026-12-10

### Changed
- Setting `model = "x"` in an `[agents.<name>]` overlay (`~/.mars/config.toml`, `mars.toml`, or `mars.local.toml`) now puts `x` first and keeps the previous default as the first backup (matching `models = ["x", "..."]`), instead of dropping the previous default. To drop the old default explicitly, use `models = [{ model = "old", drop = true }, "..."]` or a `models` list without `"..."`. See [Change one agent's default model](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#change-one-agents-default-model).
- `mars agents show/list --as-config` now instructs replacing a table's `model` line with the printed `models` list instead of keeping `model` beside it, since `models` already includes the previous default and `"..."` no longer brings back anything `model` hid.

## [0.47.4] - 2026-12-09

### Fixed
- Before `mars sync` replaces a file you edited (its package changed it, or you ran `--force` or `mars repair`), or removes a `.mars/` copy you edited because its package dropped it, it now saves your version in `.mars/conflicts/<YYYYMMDDTHHMMSSZ>/<target>/<path>` (`~/.mars/conflicts/` at the user level). The `conflict-overwrite` warning names that folder, and a removal warns `conflict-removed`. This covers `.mars/` and linked targets: skills, native agent files and plain copies. Before, the edit was lost, and a dropped item's edited `.mars/` copy was deleted without a word. Mars keeps the newest 10 folders. If the save fails, your copy stays where it is (`conflict-save-failed` in a target; a `.mars/` save failure stops the sync before it writes anything). `--force` no longer silences `conflict-overwrite`: it saves each edited copy it replaces and warns, as an update does. See [Getting an edit back](https://github.com/haowjy/mars-agents/blob/main/docs/troubleshooting.md#getting-an-edit-back).

## [0.47.3] - 2026-12-09

### Fixed
- A file you add inside an installed skill's directory in a linked target (such as `.claude/skills/planning/notes.md`) now stays there through package updates, a skill the package drops, and `mars unlink`, and no sync warns about it. Mars writes and removes only the files the package ships. See [Content Conflicts](https://github.com/haowjy/mars-agents/blob/main/docs/internals/conflicts.md#content-conflicts).
- `mars sync` now warns `conflict-overwrite` when a package update replaces an installed file you edited in a linked target, naming the target and path. Before, only the `.mars/` copy warned and the target copy was replaced without a word. `--force` silences it, as it does for `.mars/`.
- An edited skill in a harness target (`.claude/skills/<skill>/`) or an edited native agent file (`.claude/agents/<agent>.md`, `.codex/agents/<agent>.toml`) is now kept when the package didn't change it, with a `target-divergent` warning saying it gets no rendering fixes from Mars and that a package update replaces it. Before, every sync rewrote it (`target-native-projection-repaired`, `native-agent-projection-repaired`). A copy Mars rendered with an older version is still rewritten, now without a warning. See [Content Conflicts](https://github.com/haowjy/mars-agents/blob/main/docs/internals/conflicts.md#content-conflicts).
- A sync killed or interrupted while writing or removing a skill in a linked target (a crash, a permission error, a file held open on Windows) is now finished by the next sync without a warning. Before, the half-written skill read as your edit: it was kept with `target-divergent`, replaced with a false `conflict-overwrite`, or a removed skill left a package file behind with `output-kept`. Mars records the write in `.mars/pending-targets.json` until `mars.lock` covers it. See [Interrupted target writes](https://github.com/haowjy/mars-agents/blob/main/docs/internals/conflicts.md#interrupted-target-writes).
- `mars sync --diff` now gives the same target warnings as `mars sync`, including `target-divergent` for an edited copied agent (`.agents/agents/<agent>.md`) and `conflict-overwrite` for a file you added that the new version starts shipping.

## [0.47.2] - 2026-12-08

### Fixed
- An interrupted `mars sync` no longer blocks the project when `mars.lock` changes afterwards. Before, a sync killed between writing files under `.mars/` and writing `mars.lock` left `.mars/pending-canonical.json`, and any later change to `mars.lock` (a `git pull`, a merge, a corrupt file) made every sync, and `mars repair` too, refuse with "mars.lock changed since the pending write". Now a plain `mars sync` recovers after a pull or merge, and `mars repair` rebuilds a corrupt lock. Recovery still claims a pending output only when its bytes match what the interrupted sync recorded, and still refuses an output you edited since or one that is a symlink. See [interrupted canonical installs](https://github.com/haowjy/mars-agents/blob/main/docs/internals/lock-file.md#interrupted-canonical-installs).

## [0.47.1] - 2026-12-08

### Fixed
- An agent whose tool allowlist names only tools a harness doesn't have (such as `tools: NotebookRead`, retired in Claude) no longer gets every tool in its `.claude` or `.agy` agent file. The file now gets `tools: []`, which both harnesses read as no tool, matching what Claude does with the source file. Sync stops reporting that allowlist as lost for those targets.

## [0.47.0] - 2026-12-08

### Added
- `--exclude-provided NAME` leaves an item of a host's `--provided-root` bundle out, by name (`explorer`) or by path in the bundle (`agents/explorer.md`, `skills/<name>`); repeatable. On a sync it removes what Mars had installed of those items and records the list on the bundle's row in `.mars/machine.lock`, so a later plain `mars sync` keeps them out; `--provided-root` without it installs them again. On `mars agents`, `mars skills` and `mars build launch-bundle` it hides the same items from lookups. A package's, the user level's or the project's own item of the same name is not affected. On Windows a path may be written with `\`. See [`mars sync`](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-sync).

### Fixed
- When a sync leaves out a host's skill that an agent references, because of `--exclude-provided` or a host release that no longer ships it, that sync now warns `missing-skill` once. Before, the warning showed only under `--verbose` and in `mars validate`.

## [0.46.1] - 2026-12-08

### Added
- `[settings] cross-family` sets `cross-family` for every agent from `~/.mars/config.toml`, `mars.toml` or `mars.local.toml`: `cross-family = []` turns it off everywhere, including agents a package adds later, and `"lab"` turns it on. It replaces each profile's value; an `[agents.<name>]` `cross-family` still wins for that agent. `mars agents show` names the layer and file that set it (`cross-family-decided-by` in `--json`), and `build launch-bundle` adds `provenance.cross_family_source` and `provenance.cross_family_file`. The key needs Mars 0.46.1: a file that sets it without `min_mars_version = "0.46.1"` gets a `min-mars-version-low` warning.
- An `[agents.<name>]` `cross-family` now counts toward the file's version floor (0.46.0), so a file that sets one without `min_mars_version = "0.46.0"` gets a `min-mars-version-low` warning.

### Fixed
- `mars agents show` (text and `--json` `cross-family`) lists only the `cross-family` categories this Mars knows; an unknown one, which already warned that it was ignored, is left out.
- `mars sync --verbose` lists `cross-family` among a native agent's Meridian-only fields from the agent's effective value (overlay, `[settings]`, profile), not from the profile alone. See [Turn it off for every agent](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#turn-it-off-for-every-agent).

## [0.46.0] - 2026-12-06

### Added
- Agent profiles and `[agents.<name>]` overlays now accept `cross-family: lab` / `cross-family: [lab]` (`cross-family = "lab"` / `cross-family = ["lab"]` in TOML, also accepting `cross_family`; `cross-family = []` turns it off). When a caller passes `--spawner-model` without `--model`, an agent with `lab` skips its default model if it comes from the same lab as the spawner's model and runs the first eligible backup from another lab instead, keeping the default when no other-lab backup can run.
- `mars sync --verbose` lists `cross-family` among the fields a native agent copy can't carry.
- `--spawner-model <MODEL>` flag on `mars build launch-bundle`, `mars agents list`, and `mars agents show`.
- `selected.fell_back_reason` (`no_route` or `cross_family_lab`), `provenance.model_fallback_reason`, and top-level `cross-family` (always a list) on `mars agents show --json`.
- `canonical_model_id` stored on `CachedModel` entries in `models-catalog-v2.json` (backwards-compatible with existing v2 snapshots) to identify a model's lab across providers.

## [0.45.4] - 2026-12-06

### Added
- `mars agents show NAME --as-config[=user|project|local]` prints the agent's model list as the `[agents.NAME]` `models` line for that config file, and `mars agents list --as-config` does it for every agent. Paste it in place of the file's line and edit it to reorder or drop models; models that can't run on this machine keep their entry, with the reason as a comment. See [Start from the list the agent has](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#start-from-the-list-the-agent-has).
- A config file's `models` line can drop a model: `models = [{ model = "neon", drop = true }, "..."]` removes `neon` from the package's list and keeps every model the package adds later. A drop of a model the list lacks does nothing, so one user-config line works in every project; a higher file that names the model adds it back. `mars validate` and `mars sync` warn about a dropped name that is neither an alias nor a catalog model. Needs `min_mars_version = "0.45.4"`: an older Mars ignores `drop` and adds the model. `mars agents set` keeps a line's drops while the new line has `...` (`kept_drops` in `--json`), and `mars models alias --for X` removes a drop of `X`. See [Drop a model and keep following the package](https://github.com/haowjy/mars-agents/blob/main/docs/config/choosing-models.md#drop-a-model-and-keep-following-the-package).

### Fixed
- The alias examples in `docs/config/choosing-models.md` and `docs/config/mars-toml.md` used `match = ["opus"]`, which matches no model because a `match` glob must match the whole model ID; they now use `*opus*`, `*sonnet*` and `*thinking*`.

## [0.45.3] - 2026-12-05

### Added
- `mars agents list --json` gives each agent a `models` array: every model in its list (default, backups, on-request) with the same fields as `mars agents show NAME --json`, including each alias's `description` and `note`. A caller now gets every agent's backups in one call instead of running `show` once per agent. [See the fields](https://github.com/haowjy/mars-agents/blob/main/docs/cli/json-output.md#what-an-agent-runs-on).

### Fixed
- `mars agents show --json` (and the new `list --json` rows) no longer treat an on-request model listed ahead of the default as a launch candidate: `selected` stops reporting `fell_back_from` equal to the default, names the default rather than the on-request model when nothing can run, and its `error` matches `build launch-bundle`'s.

## [0.45.2] - 2026-12-03

### Fixed
- In `@meridian-flow/mars-schema`'s JS/WASM `resolve()`, replaying a locked Claude marketplace plugin (`plugin = "..."`, not in `refresh`) now requests only its recorded `LockedDependency.content` tree instead of the full marketplace repository root (`path: null`).

## [0.45.1] - 2026-12-02

### Changed
- When a package or user-level item wins over a host-provided default, Mars reports `provided-shadowed` as info instead of a warning. Use `mars validate` or `mars sync --verbose` to see the note.

## [0.45.0] - 2026-12-02

### Added
- Set `eager_tools` in a package's `mcp.toml` to put selected MCP tools directly in the Antigravity CLI's tool list. [See the setup example](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#make-a-tool-visible-up-front-in-antigravity).

## [0.44.0] - 2026-12-01

### Added
- Route to Antigravity (`agy`) without a CLI harness pin. The shipped order remains `claude, codex, pi, opencode, agy`, but verified candidates beat unverified ones: agy can beat OpenCode for a model both list. No `targets` key permits every harness; configured targets without `.agy` reject it. See [using Mars with Meridian](https://github.com/haowjy/mars-agents/blob/main/docs/with-meridian.md).

### Changed
- `agy` listed in `harness_order` or `default_harness` now takes part in routing; before, it loaded without a warning and routing skipped it. A config that listed agy ahead of other harnesses now routes models agy serves there.

### Removed
- Remove the `not_launched_by_meridian` route reason. Target restrictions and caller exclusions still apply. See [route reasons](https://github.com/haowjy/mars-agents/blob/main/docs/cli/json-output.md#what-an-agent-runs-on).

## [0.43.2] - 2026-12-01

### Fixed
- Pi models no longer show "reading pi's model listing failed" in a shell that can run pi after a shell without `node` on PATH failed to start it.

## [0.43.1] - 2026-12-01

### Fixed
- `mars agents set -h`, `mars agents show -h`, `mars models alias -h` and `mars models aliases -h` now point at `config/choosing-models.md`, the page that teaches choosing and annotating an agent's models. Before, they pointed at the command reference.

## [0.43.0] - 2026-12-01

### Added
- `mars -h` and each command's `-h` now end with where the user docs are on disk and the page and section that teach the command. The docs ship as files with the install: `docs/` beside `mars` in each npm platform package, `<prefix>/share/mars-agents/docs/` in the wheel. `mars -h` adds a topic → page map. A `cargo install` has no docs, and `-h` prints without the footer. See [the CLI reference](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#help-and-the-docs-on-disk).

### Changed
- `field.retired` and the other warnings that point at `retired-keys.md` name the installed page and section, as `<path> (section "<heading>")`, or `config/retired-keys.md (section "<heading>")` when there are no docs on disk, instead of a GitHub URL.

## [0.42.1] - 2026-11-30

### Fixed
- `mars agents show NAME` for an agent that isn't found now reports the warnings that explain it, such as an agent file skipped for bad frontmatter: a top-level `warnings` array beside `error` under `--json`, and warning lines before the error in text output.
- `Meridian does not launch agy; skipping it` no longer prints as a warning on every launch when `harness_order` names `agy` on purpose; it stays in the route trace's `diagnostics`.

## [0.42.0] - 2026-11-30

### Upgrade notes
- An override of a `[models.<alias>]` entry now inherits the lower entry's `default_effort` when it sets none, so an agent using that alias can launch at a different effort than under 0.41. Set `default_effort` on the override to keep the old value.
- `~/.mars/config.toml` is read by every Mars on the machine. Mars 0.41 ignores `models` and `note` with an `info` line, and fails to load a `[models.<alias>]` entry that sets only `note`. Upgrade the Mars every project uses (including the one pinned by Meridian) before writing these keys there; `mars models alias --user-config` writes them.
- When your config sets `model = "x"` for an agent, the profile's own default is no longer kept as a backup, even with packages that still use `model:` and `model-policies:`. With the 0.41 packages and a typical user config this shortens the backup list of agents such as `coder`, `reviewer` and `design-lead`. A launch whose `x` can't run now fails (`model fallback candidates exhausted`) where 0.41 fell back to the old default. To keep the old default as a backup, write `models = ["x", "..."]` instead of `model = "x"`.
- A project's `[agents.<name>]` block no longer drops what the user's block set for that agent: blocks merge field by field, so a project that sets only `sandbox` keeps the user's `model` and `effort`. Fields a higher block used to wipe now apply. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#agentsname-overlay).
- In an overlay, an entry or `model-policies` rule for the chosen model now beats the overlay's own top-level `effort`, `sandbox`, `approval` and `network`. A config that set both used to get the top-level value and now gets the rule's. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md#model-policies).
- A native copy under `[settings.meridian.agent_copy]` exists for a harness only when the model `meridian spawn` would run for the agent runs on that harness, and it names that model. `include_fanout` no longer widens the candidates. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-compilation.md).
- `models` is no longer a retired agent key: it is the agent's list of models. A profile that used the old retired `models:` spelling now reads it as the new list. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-profiles.md#models).
- `[settings] default_model` is now the agent's default entry when no profile or layer sets one, so a native copy names the model `meridian spawn` tries first. An overlay's `model-policies` rules now merge across layers by what they match, instead of a higher block's list replacing the lower one. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#agentsname-overlay).
- A project with `[settings.meridian.agent_copy]` loses the native copies of its `mode: primary` agents and of the agents in `[settings.meridian.fanout]` on the next `mars sync`; start a lead with `meridian -a <name>`, not `claude --agent`, when `agent_emission = "never"`. Delete `include_fanout` from `agent_copy`. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md).
- `mars models alias NAME ID` without `--harness` no longer writes `harness = "claude"`: the alias has no harness and routes by what the harnesses list, as `-m ID` does. An alias that needs one harness gets `--harness`. The command now prints the route a launch would take (naming a higher config file that defines the same alias and wins) and fails, writing nothing, when no harness can run the model. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-models-alias).

### Added
- `[models.<alias>] note`: one line of plain text, printed next to the description in `mars models aliases`, `resolve` and `prompting` and in their JSON.
- In `~/.mars/config.toml`, `mars.toml` or `mars.local.toml`, a `[models.<alias>]` entry may set no routing field (only `note`, `description`, ...) to add to the alias below it, built-in aliases included. A package may not ship one; `mars check` refuses it, and sync warns `model-alias-unrouted` when nothing below defines the alias. `note` and such entries need Mars 0.42.0.
- `models` in an agent profile: an ordered list of models. The first entry is the default; later entries are backups, or on-request choices with `no-fallback`. An entry is a model name or a table with `model`, `when`, `no-fallback`, `effort`, `sandbox`, `approval` and `network`. The older `model` plus concrete `model-policies` rules read as the same list.
- `models` in an `[agents.<name>]` config block, with `"..."` for the list from the layer below (minus any model the same line names). `model = "x"` replaces the default entry and keeps the rest, applied before any `models` line; the two may share one table. A `models` line that replaces the list still takes the lower layer's `when` and settings for a model it names again.
- `mars check` reports `model` or a concrete rule beside `models`, a repeated model, `no-fallback` on the first entry and `...` in a profile as errors, and warns about a `when` on a glob rule and about an agent that pins `harness:` and lists an alias that pins another one. A package that uses `models` needs `requires-mars >= 0.42.0`.
- `mars agents show NAME --json` reports `models`: each entry with its role (`default`, `backup`, `on-request`) and `when`. `model` there is now the default of the list with your config applied.
- `mars agents list --json` gives each agent a `default`: the alias, model ID, harness, effort and the config or profile file that decided it, from cached data with no harness probe or network. `mars agents show NAME` adds `selected` (what a spawn started now would get), the alias `note` and `prompting` of the model it names, and, for every entry of the agent's list, its harness, effort, alias `description`, `note`, `prompting` and the reason it can't run. An agent with no default model still reports the harness a launch runs its own default on, and `decided_by` names the file that wrote the entry the view names. Both take `--exclude-harness`.
- `mars models alias --note TEXT` sets the alias's `note`.
- `mars models alias --for coder,explorer` adds the alias to those agents' `models` in the same config file, as an on-request entry after `"..."` (the agent keeps the package's list); `--backup` places it as a backup, `--first` as the default. A model the agent already runs, from this file or a layer below, keeps its role unless `--first` or `--backup` asks for another.
- `mars agents set NAME --models a,b,c` writes an agent's `models` line.
- `--user-config` on `mars models alias` and `mars agents set` writes your user config (`~/.mars/config.toml`), which every project reads; `--user` is the user level's `mars.toml`, which projects do not read aliases or agent overlays from.
- An agent's `model` and `models` may share one `[agents.<name>]` table: `model` replaces the default, then `models` edits the list. This was a load error in the 0.42.0 pre-release only.
- `mars agents list` text shows what each agent runs on (`RUNS ON`, `model · harness`).
- `mars validate`, `mars sync` and `mars check` warn for a name in a `models` list that is neither an alias nor a known model (`unknown-model`); `mars validate` and `mars sync` warn for a config list that leaves every entry on-request (`models.no-default`). `models = []` in a config file is an error.
- `mars agents set` refuses a duplicate or unknown model and removes a `model` line in the same table that its new list makes inert. It and `models alias --for` write `[settings] min_mars_version = "0.42.0"` to the file they change.

### Changed
- A higher layer's `[models.<alias>]` entry now overrides the lower one field by field instead of replacing it whole, between `~/.mars/config.toml`, `mars.toml` and `mars.local.toml` and between a package's alias and yours. `model`, `match`, `exclude`, `provider` and `harness` move together; `description`, `prompting` and `default_effort` inherit when unset, and `description = ""` clears. A pinned alias routes exactly as before. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#merge-precedence).
- One walk over the list picks the model for the launch bundle, native copies and plugin builds, and one function builds it (with `default_model` in it) for those and for `mars agents show` and `mars models prompting @agent`. A native copy now follows the alias's `harness` as the launch does, and no longer picks an on-request entry. A plugin build now tries every entry of the list, not only alias rules.
- A model's `effort`, `sandbox`, `approval` and `network` each come from the highest source that sets them: the overlay's entry for the model, then its matching rules in order, then the profile's entry and rules the same way, then `[[settings.model-policies]]`. A bare `models` entry no longer hides a `model-policies` rule (glob rules included), in one file or across layers.
- `no-fallback` on an entry inherits like `when`: a bare `"fable"` over a lower on-request `fable` stays on-request, except as a line's first entry, which is the default.
- An agent with no default model (rules only, no `default_model`) gets a native copy that names no model, as `meridian spawn` leaves the choice to the harness; it used to take the first backup. A backup that names an alias with no `model` or `match` is skipped at launch, with its reason in the error if nothing else runs; only `-m` on it fails.
- An exhausted launch says what happened: for an agent with no default it no longer prints an empty model name.
- `agent_copy` writes a native copy only for an agent the harness's own agent tool may launch: none for a `mode: primary` agent, none for an agent in `[settings.meridian.fanout]`. The next sync removes copies that no longer qualify.
- `mars agents --json` reports no `native-harnesses` for a primary, also under `agent_emission = "always"`, where its file is still written.
- Native copies ask the launch's own evaluator, so a copy matches the model `meridian spawn` runs.
- A model no listing confirms is decided again once on freshly read listings of the harnesses the route considered before it is rejected, so a model added to a harness within the last minute no longer fails once with "No permitted, runnable harness". A harness is read again at most once per command; sync and `mars agents list` never read again, and a listing whose read failed is read again only after the cache window.
- `models alias` with no runnable harness fails as `model_candidates_exhausted` with the route report, not as `invalid_config`.
- An agent's default is the first entry of its list that isn't on-request (`no-fallback`); a `models` line that splices the list below keeps a default, and `model = "x"` replaces that entry.
- `mars agents show` prints the effort, sandbox, approval, network and harness a launch uses, not the profile's. Reasons read as sentences; a model that exists but can't run says why, never that no such model exists.
- `mars agents list --json` and `mars agents show --json` carry their warnings in a `warnings` array of strings and no longer print them on stderr. Text output still prints them on stderr.
- `mars models alias` checks a new alias's route the way a launch's `-m NAME` does, and a refusal prints the launch's error followed by "Nothing was written".
- With `catalog_providers` set, `mars models aliases` hides an alias whose provider is outside it and ends with one line counting them (`left_out` in `--json`); `mars models list` hides such rows like a curated hide, and `--all` shows them. Routing never skips anything for it.

### Deprecated
- `[settings.meridian.agent_copy] include_fanout` is read as nothing and warns on sync (`agent-copy-include-fanout-deprecated`). It goes in the next minor release.

### Fixed
- `mars agents` no longer reports `native-harnesses` for a `fanout` agent under `agent_emission = "always"`: it is spawned through Meridian, as a `mode: primary` agent is launched as a session, so neither has a harness-native route. See [what an agent runs on](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#what-an-agent-runs-on).
- A config write killed midway no longer leaves its temp file behind for good: the next write to that file removes the stale ones.
- When no harness can run a model because its own harness is excluded or not a target, the launch error and the views name that harness, and say it once.
- `mars build launch-bundle` no longer repeats a model's warning when routing falls back to a later harness: each warning appears once.
- A native copy matches what `meridian spawn` runs: its effort is the launch's own (an OpenCode copy used to check effort against the harness's levels only), and a Pi copy, selective or not, names the `provider/model` slug a spawn sends instead of the bare model ID.
- The warning for a native copy whose route fails names the reason without an empty route report.

## [0.41.3] - 2026-11-28

### Changed
- `MERIDIAN_DELIVERS_AGENTS` (comma-separated harness IDs, read only under `MERIDIAN_MANAGED=1`): for each named harness, Mars writes no native agents and removes the ones it wrote, as it does for a harness Meridian launches. Meridian sets `agy` when its agy custom-agent setting is off, so no `.agy/agents/` agents exist for the default agent to start as subagents at the custom-agent rate (#487). Skills, hooks, MCP and routing are unchanged, and with the variable unset nothing changes. See [Emission Control](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-compilation.md#emission-control).

## [0.41.2] - 2026-11-28

### Fixed
- A translated `agy` hook no longer breaks when the venv whose `mars` ran the sync is removed. When Meridian runs the sync (`MERIDIAN_MANAGED=1`), the hook command in `.agy/hooks.json` is `meridian mars hook run ...`, which follows the `meridian` on `PATH`. A standalone sync still names the `mars` that ran it by absolute path.
- The `agy` hook runner reads data files of any format version up to its own, because under Meridian the `mars` that wrote the file and the `mars` that reads it can be different installs. A newer file reports to upgrade the `meridian` on `PATH`.
- The `agy` hook guard tests a `mars` path as an executable file, so a non-executable file or a directory there is settled by the hook's failure rule instead of blocking every call.

## [0.41.1] - 2026-11-28

### Fixed
- An agent that names a skill no installed package ships no longer fails the sync, wherever the
  agent comes from: the user level's `.mars-src`, a dependency, a host's bundle or a plugin
  build. The sync installs the agent and warns once, and the warning says who can fix it: the
  folder to edit for your own items or a path dependency, `mars --user upgrade <dep>` for a
  user-level dependency, `mars upgrade <dep>` for a project dependency, or updating the host.
  In 0.41.0, a user-level agent that named a Meridian skill failed every project sync.
- A host's skills given with `--provided-root` count as available to every agent's `skills`,
  whatever the targets. A `.claude`-only project synced by Meridian no longer warns about
  `work__meridian`, and nothing is written for it. A `--provided-root` that is not a directory
  now fails every command that takes it, `validate` included. Before, it failed only when a
  target takes host content.
- `mars validate` takes `--provided-root` too, so it judges an agent's skills with the inputs
  `mars sync` uses: with Meridian's bundle it no longer warns about `work__meridian`.
- `mars doctor` (and `doctor --json`) no longer reports `missing-skill`,
  `provided-skill-unavailable` or `provided-skill-undeclared`. It checks what is on disk against
  the lock. `mars validate` reports missing skills by the same rule `mars sync` uses.

## [0.41.0] - 2026-11-28

### Upgrade notes
- `mars provide` and `--fallback-root` are deprecated and go in the next minor release. A host gives its bundle to `mars sync --provided-root HOST@VERSION=DIR` instead, and personal items go at the user level. See [`mars sync`](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-sync).
- A `~/mars.toml` no longer makes your home directory a project: Mars skips it when it searches for a project and warns with the steps left to move it to the user level. For this release `--root ~` still opens it, only to read it and to `unlink` its targets (from `~/mars.lock` alone once `~/mars.toml` is gone). Its store, `~/.mars/`, is now the user level's folder, so while `~/mars.toml` or `~/mars.lock` exists every user-level write is refused and project syncs install no user level, each naming the steps. See [Moving a home project](https://github.com/haowjy/mars-agents/blob/main/docs/cli/user-level.md#moving-a-home-project).
- `config.toml` and `curated.toml` move to `~/.mars/`. For this release Mars still reads them from the old folder (`~/.config/mars` or `$XDG_CONFIG_HOME/mars` on Linux, `~/Library/Application Support/mars` on macOS) while `~/.mars` has none, and warns to move them. `MARS_CONFIG_DIR` is renamed `MARS_HOME`; the old name is read, with a warning, for this release. See [Where its files are](https://github.com/haowjy/mars-agents/blob/main/docs/cli/user-level.md#where-its-files-are).

### Added
- `--provided-root <dir>` on `mars build launch-bundle`, `mars agents` and `mars skills`: a host's
  bundle directory (`agents/<name>.md`, `skills/<name>/SKILL.md`), read in place as the last
  layer after the project and `--fallback-root`. It answers a name only when no installed agent
  or skill has it, and nothing is installed. A launch bundle applies the `[agents.<name>]`
  overlay to a provided agent, and listings show it with scope `provided`. See
  [Provided content](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#provided-content).
- `mars build launch-bundle --agent` and `mars agents show` / `mars skills show` fail with the JSON
  error codes `agent_not_found` / `skill_not_found` for a name no layer has, and `agent_renamed` /
  `skill_renamed`, listing the names to use, for a name sync renamed on a collision (two or
  more `<name>__<source>` copies that `mars.lock` records from the sources their suffixes
  name). A skill a profile loads under a renamed name warns `skill.renamed`.
- `mars sync --provided-root HOST@VERSION=DIR`, accepted by every command that syncs, installs a host's bundle into the targets the host does not launch (`.agy`) as the lowest layer. See [`mars sync`](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-sync).
- A user level: `mars --user add`, `sync`, `upgrade`, `list` and the other root commands manage agents, skills, hooks and MCP servers for yourself. Its manifest, lock, own items (`.mars-src/`), settings and installed copies are all in `~/.mars/` (`MARS_HOME` moves it). It never writes `~/.claude` or any other harness folder. See [The user level](https://github.com/haowjy/mars-agents/blob/main/docs/cli/user-level.md).
- Every project's `mars sync` installs the user level into the project's targets, at the versions the last `mars --user sync` pinned. These installs are recorded only in `.mars/machine.lock` and listed in a block Mars owns in `.git/info/exclude`, so they never reach a commit. The project's own item of the same name wins, and `mars list` shows the user items it kept out under NOT INSTALLED HERE. See [In a project](https://github.com/haowjy/mars-agents/blob/main/docs/cli/user-level.md#in-a-project).
- `--json` output objects carry `root`: `{"kind": "project" | "user", "path"}`, and warnings about deprecated settings and a home project appear in `diagnostics`.

### Changed
- `mars agents show` and `mars skills show` exit 3 instead of 1 when the name matches nothing,
  the exit code `build launch-bundle` already used for a missing agent. The message is
  unchanged.
- `mars build launch-bundle --agent <name>` for an agent no layer has now says
  ``agent `<name>` not found``, the text `mars agents show` uses, instead of an I/O error
  naming `.mars/agents/<name>.md`.
- Commands that only read (`list`, `agents`, `skills`, `models`, `why`, `build launch-bundle`) use the user level when no project encloses the working directory. Commands that write fail there and name `--user`. Under `--json` the error code is `project_not_found`.
- `mars init` leaves `.gitignore` alone (`mars doctor` warns when `.mars/` isn't ignored). It refuses the home directory and `~/.mars`, and so do the automatic inits of `mars add` and `mars link`.
- A relative path given to `mars add` or `mars override --path` resolves from the working directory and is stored relative to the manifest.

## [0.40.0] - 2026-11-23

### Added
- `mars build launch-bundle --harness agy` carries an agent's scoped `deny` and `ask` rules as agy permission strings in a new per-rule `native_permission` list, so `meridian agy` can enforce them through agy's `--settings`. `bash(git reset --hard *): deny` gets `native_permission: ["command(git reset --hard)"]` and a `note` on what agy doesn't catch (`bash -c`, `$(...)`, `xargs`, absolute paths, options before a subcommand, shell access to files). `native`, `native_tools` and `native_status` keep their meaning, and every other entry omits the key. (#475)
  - Carried: plain-word `bash(...)` prefixes; `read`, `write` and `edit` of a relative path or directory; `skill(...)` deny (both `.agy/skills/` and `.agents/skills/`); `mcp(server/tool)` and `mcp(server)` under both names agy gives a server (`_agy_<server>` for one Mars installs, the bare name otherwise).
  - Not carried, with the reason in the `note`: quotes, `$`, pipes or an inner `*` in a command; a command behind `env`, `cd`, `timeout`, `nice` or `VAR=value`; absolute, `..` or glob paths; a skill ask; an MCP tool glob; any allow.
  - The agent file's `tools:` is unchanged, so `mars sync` still reports these rules as lost on agy, now marked "enforced only when launched by `meridian agy`".

### Changed
- `agent_emission = "never"` no longer stops Mars writing agents for Antigravity (`agy`). agy can only run an agent from `.agy/agents/`, and Meridian does not launch it, so Mars writes them there and warns `agent_emission = "never" does not apply to .agy` on the sync that writes or changes one. Agents for the harnesses Meridian launches are still withheld. (#468)

## [0.39.4] - 2026-11-22

### Fixed
- Rebuilding a plugin whose sentinel an older Mars wrote now settles in one build. The first rebuild after the Cursor cleanup left `.cursor-plugin` recorded in `plugin/.mars-plugin.json` and the next build dropped it, so a pre-commit hook that rebuilds and compares refused the `mars version` commit. The same happened after deselecting a harness.
- `mars sync` no longer drops an agent's `model:` that Mars doesn't know, such as `model: sonnet` in a package whose project defines no `sonnet` alias. When no model the agent names is one Mars knows, it writes the first one unchanged to each harness that isn't launched through Meridian and has a model field, and warns once per agent that it couldn't check it. A candidate Mars can route still wins, and a known model the harness can't run still means no model. `mars models alias <name> <model-id>` makes the name translate.
- Mars only calls a model unknown when a model catalog is loaded. With none (an offline first sync, a failed refresh), it writes no model, as before.
- No bare model name is written to an OpenCode agent, because OpenCode skips the whole agent file for one.
- `mars build launch-bundle` still refuses a model it can't route; the message now says no alias or model by that name exists and how to define one.
- A harness missing from `PATH` is reported as "not on PATH" instead of "not installed", since that is what Mars checks.

## [0.39.3] - 2026-11-22

### Fixed
- A skill renamed because two dependencies provide the same name now installs one directory deep. For a `--plugin` dependency, named `<repo>/<plugin>`, 0.39.1 nested it at `skills/<name>__<repo>/<plugin>`, where no harness finds it. Upgrading removes the old nested copy and the empty directory it leaves in every target. The rename warning prints once, when the renamed skill is installed or changes.
- `mars validate` and every sync keep listing a `[skills.<name>]` or `[agents.<name>]` overlay left pointing at a name a rename took away.
- Two dependency names that differ only in where a `/` or `-` falls (`a/b-c`, `a-b/c`) still stop the sync on a collision; the error now says to name one of them differently in `mars.toml`.

## [0.39.2] - 2026-11-22

### Fixed
- `mars build plugin` and `mars version` rebuild a plugin that Mars 0.36.0 or 0.37 wrote. They refused it with `plugin sentinel records unsupported generated root file '.cursor-plugin/marketplace.json'`, because Mars 0.38.0 retired Cursor. The rebuild now removes the Cursor tree and `.cursor-plugin/marketplace.json` that the sentinel recorded, when Mars wrote them and nobody edited them since. A retired file edited by hand is kept.
- `mars sync` now warns when a package declares something Mars installs less of: a skill's own `hooks` or `disallowed-tools` on a target that has no equivalent, skill text past agy's 24,000-byte body limit, a dependency that installs no items (including a `--subpath` that names an `agents/` folder), and Claude plugin `commands` written as `{name: {source}}`. Each warning appears once, with the sync that installs the item. A package that ships only `[models]` aliases is not warned about.
- `disable-model-invocation: true` becomes `model-invocable: false` in every foreign skill, not only in Claude-shaped packages. A retired key in a dependency is a warning, not an info line, and a path dependency's shows on the first `mars add`.
- agy agents carry a whole-tool deny such as `edit: deny` by leaving the tool out of `tools:`. An allow agy can't write (`bash(npx test *)`), or one a deny on the same agy tool overrides (`write: allow` beside `edit: deny`, both `write_to_file`), is reported as lost.
- A loss in a dependency whose package name differs from its source name was never shown by `mars sync`.
- `mars validate` lists every held loss each time it runs. The rule: a command that writes no lock (`validate`, `check`, `init`, `build plugin`, `--verbose`) prints every held warning; a sync prints one only when its lock change makes it news.

## [0.39.1] - 2026-11-22

### Fixed
- `meridian agy` works again for an agent with a patterned tool rule such as `bash(killall *): deny`. The launch bundle reported the rule's `native_status` as `unscopable`, a value outside its three-value contract, and Meridian rejected the whole bundle. Mars now reports it as `unknown`, with a note saying agy's tool takes no pattern.

## [0.39.0] - 2026-11-21

### Upgrade notes
- A hand edit of `targets` now acts on the next sync: take a target out of `targets` in `mars.toml` or `mars.local.toml` (and no file names it) and `mars sync` removes everything Mars installed there, as `mars unlink <target>` does, and keeps an output you edited. This replaces v0.38.0's rule that a sync kept it until `mars unlink`. A project whose `managed_root` key Mars 0.37.0 read loses what Mars installed in that directory on its first sync; `mars link <dir>` installs it again. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#managed_root).
- A `targets` list in `mars.local.toml` now adds to the project's list instead of replacing it. `mars.local.toml` cannot drop a project target: a machine whose local list left out some of `mars.toml`'s targets now syncs all of them, and an empty local list adds nothing. To stop syncing a project target on one machine, take it out of `mars.toml`. Meridian's set of allowed harnesses widens the same way: a local list that narrowed routing on one machine now also allows every project target. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#settings).
- `.mars/machine.lock` holds the lock records of a target only `mars.local.toml` names. The first sync after upgrading moves them out of `mars.lock`, so `mars.lock` shows a diff that removes them; commit it. Nothing installed is removed. Mars v0.38.0 run over the new layout stops a sync with `blocked by unmanaged destination` for a skill that has a local-only copy. Do not run v0.38.0's `--force` over this layout: `mars link --local` writes `min_mars_version = "0.39.0"` to `mars.local.toml`, so v0.38.0 then stops with `compat-version` and changes nothing. A `machine.lock` v0.38.0 wrote (without `provided_entries`) heals on the first sync. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/internals/lock-file.md#two-files).
- `mars link <target>` keeps a file of yours that is in the way, with a `target-unmanaged-collision` warning and exit 0, where v0.38.0 refused with exit 2. `mars link --force` is `mars sync --force`: it adopts collisions in every target and resets local edits to managed items under `.mars/`. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-link).
- `mars resolve` is deprecated and removed in the next minor release; see Deprecated below.

### Added
- `mars link --local <target>` writes the target to `mars.local.toml` instead of `mars.toml`, so only this machine syncs it and the committed files do not change. `mars unlink --local <target>` removes it from `mars.local.toml` only, and leaves a target `mars.toml` also names linked. Plain `mars link <target>` takes the target out of `mars.local.toml`, and `mars unlink` still removes it from both. See [mars link](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-link).
- `mars build launch-bundle --harness agy` now builds a bundle for Antigravity. `routing.harness_model` is one `agy models` slug that carries the model and its effort (`gemini-3.8-flash` with `high` gives `gemini-3.8-flash-high`), and an effort the model lacks moves to the nearest listed tier with a warning. See [Antigravity model and effort](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-compilation.md#agy-model-and-effort).

### Changed
- `mars link <target>` runs a sync with the target added to `targets`, so it installs hooks and MCP servers too and prints the sync's report (human and `--json`, which keeps `target`, `local`, `settings_updated`, `synced` and `removed`; the last two are the linked target's counts, not the sync's totals).
- An unknown key or table in the project's `mars.toml` or `mars.local.toml` (`field.unknown`) is a warning that names the closest key Mars reads (`target` → `targets`, `[setting]` → `[settings]`). In a dependency or the user config it stays `info`. Like every warning of a sync, it prints before the list of what the sync changed; the sync still acts in the same run, and `sync --diff` shows it before anything is removed.
- `mars sync` lists what it removed from a target `targets` no longer names, and `--json` carries `dropped_targets` and `dropped_outputs`. `--frozen` refuses such a sync. A retired target such as `.cursor` that `targets` still names keeps its files, and the `retired-target` warning stays. The "removed" list shows only what was deleted, in path order; `sync --diff` also says what a real run would keep.
- `targets` in `mars.local.toml` adds to the project's list. The routing report's `target_source.origin` is `local` only when the local file adds a target `mars.toml` does not name.
- The lock records of a target only `mars.local.toml` names live in `.mars/machine.lock`, never in the committed `mars.lock`, so a teammate's sync no longer warns about them or removes them. A skill's `.mars` output stays in `mars.lock` and its output on a local-only target goes to `machine.lock`.
- Only a `--harness agy` pin routes to `agy`. A profile's `harness: agy`, an alias harness, `harness_order`, `default_harness` and the provider fallback still skip it, with a route diagnostic.

### Deprecated
- `mars resolve` is deprecated and removed in the next minor release. It still works and now warns on each run (`command.deprecated`). It recorded a hand edit to an installed item as resolved, but the next `mars sync` replaces that edit with the source. To keep a change, use an overlay (`[agents.<name>]` or `[skills.<name>]` in `mars.toml`), or edit the source. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#mars-resolve).

### Removed
- The `unnamed-target` warning, in `mars sync` and `mars doctor`: a sync removes what it described instead.

### Fixed
- A sync or `mars unlink` no longer deletes an output you changed after Mars wrote it: an edited skill, a file you added inside a skill's directory, or an edited generated hook file (`.opencode/plugins/mars-<hook>.ts`, `.pi/extensions/mars-<hook>.ts`). It stays, Mars stops tracking it, and one warning per target (`output-kept`) lists it. The same holds for an output whose item the source dropped and for a native agent file. A path that fails to delete keeps its record on every removal path.
- One path Mars cannot delete no longer stops the sync. The warning names the error and path, the record stays, and the next sync retries. A retry whose outputs are still there says `pending` for that target (`pending_targets` in `--json`) instead of "removed what Mars installed", until the removal goes through.
- A directory Mars cannot remove no longer fails `mars sync` or `mars unlink` with `I/O operation failed for <unknown>`. Mars prunes empty directories on a best-effort basis and leaves one it cannot remove; an error it still reports names its path.
- Dropping `.agy` no longer leaves an empty `.agents/` behind.
- A hand-edited `mars.local.toml` `targets` list now draws the `min-mars-version-low` warning like a `mars link --local` one, because Mars before 0.39.0 reads that list as the whole list.

## [0.38.1] - 2026-11-20

### Fixed
- `mars sync --frozen` no longer fails on a fresh clone. A checkout with `mars.toml` and `mars.lock` but no `.mars/` or target directories now installs what the lock records and exits 0; `--frozen` refuses only a sync that would change `mars.lock`.

## [0.38.0] - 2026-11-20

### Upgrade notes
- Mars no longer supports Cursor. A project whose `targets` still names `.cursor` keeps loading and syncing its other targets, and each sync warns once (`retired-target`) that nothing is synced to `.cursor`. Nothing there is written or deleted until you run `mars unlink .cursor`, which removes what earlier syncs installed (hook directories, and the MCP servers and hook entries Mars added to `.cursor/mcp.json` and `.cursor/hooks.json`) and keeps your own entries and files. A dependency's model alias pinned to `cursor` is dropped from `mars.lock` on the first sync. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#cursor).
- `[settings] managed_root`, which `mars init` wrote before 0.37.0, is no longer read. A project that relied on it now has no targets, so a sync writes nothing to `.claude/` and routing is no longer limited to the harnesses it named. Each file that has the key warns once per sync (`field.retired`) with the line to write instead, such as `targets = [".claude"]`. `mars link .claude` writes it and clears the warning. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#managed_root).
- A sync now updates only the targets `targets` lists. What it installed in any other target stays on disk and in `mars.lock` until you run `mars unlink <target>`, and each sync warns once per such target (`unnamed-target`). Before, taking a target out of `targets` by hand made the next sync delete that target's MCP servers and hook entries, orphan its hook directories and keep its copied skills. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-unlink).
- Each item's outputs in `mars.lock` are written in `(target_root, dest_path)` order, so the first sync rewrites a lock written by an older Mars once, and again after an older Mars writes it. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-unlink).
- Dependency names starting with `_provided-` are reserved and now rejected. See [reserved names](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#reserved-names).
- Known gap: a target only one person's `mars.local.toml` names. If a teammate commits `mars.lock` with records for such a target, your sync keeps them untouched and warns that the target is not in `targets`. Running `mars unlink` on it removes the owner's records from the shared lock; their next sync reinstalls them, and may ask for `mars sync --force`. Nothing is lost. A machine-local record file will close this. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-unlink).

### Added
- `mars provide` takes `hooks/<name>/hook.toml` (with `visibility = "exported"`) and `mcp/<name>/mcp.toml` beside `skills/`. `mars sync` installs a host's provided skills, hooks and MCP servers into linked targets whose harness Meridian does not launch (`.agy` today) and into no other. Their records are kept in the machine-local `.mars/machine.lock`, never in `mars.lock`. A provided item whose name a package or `.mars-src/` also uses is skipped, with one `provided-shadowed` warning naming the host, whichever arrived first. A provided hook in a retired schema keeps its last install and warns. A directory with none of `skills/`, `hooks/` or `mcp/` removes everything the host provided, and `mars provide` no longer copies an unchanged bundle again. See [mars provide](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-provide).

### Changed
- `mars provide` accepts a directory with no `skills/`, and fails with `provided-hook-invalid` or `provided-mcp-invalid` for a broken hook or server.
- `mars unlink <target>` also removes that target's copies under `.mars/` and its hook records at once; its `removed_outputs` count includes them. `mars doctor` warns about a target `targets` no longer names, as sync does.
- `harness: cursor` in an agent, `[models.<alias>] harness = "cursor"`, and `default_harness` or `harness_order` naming `cursor` each warn once per sync as retired (`field.retired`). For a dependency's own alias, an installer sees it as `info`. `mars link cursor` fails, `[plugin] harnesses = ["cursor"]` is an error, and the harness lists in errors name every harness, `agy` included.
- `agy` rows in `mars models list` no longer show effort levels: Meridian does not launch `agy`.
- The `managed_root` warning is `field.retired`, not `field.deprecated`.

### Removed
- The `.cursor` target, the `cursor` harness, its model listing, its native agent, skill, MCP and hook files, and the `cursor` plugin tree.
- Reading `managed_root` as `targets`.

### Fixed
- A dependency hook whose `hook.toml` is broken from its first line is kept at its last install with a warning, instead of being uninstalled silently.

## [0.37.4] - 2026-11-20

### Fixed
- `mars unlink .claude` (or a sync that removes your last hook) left `.claude/settings.local.json` holding `{}`, and `.codex/hooks.json` holding `{}`. Mars now deletes a hook file when removing its hooks leaves nothing in it. A file with any key of yours stays.

## [0.37.3] - 2026-11-20

### Fixed
- With `MERIDIAN_MANAGED=1` (any sync run through `meridian`), every `mars sync` removed `.agy/agents/<name>.md`, wrote it again and printed `removed 1 target file`. A second sync now says `already up to date`.

## [0.37.2] - 2026-11-20

### Fixed
- A sync that was killed, or whose `mars.lock` write failed (a read-only project root, say), no longer leaves skills, hooks and agents "unmanaged" for good. The next `mars sync` adopts any target file that holds exactly what Mars would write, with no warning, instead of warning `no installed-content claim` on every sync until you ran `mars sync --force`. A file you edited or wrote yourself is still kept and reported.

## [0.37.1] - 2026-11-20

### Fixed
- `mars link` on a target that is already linked no longer deletes the hook file Mars generated for it (`.agy/hooks/mars-<name>.hooks.json`, `.pi/extensions/mars-<name>.hooks.ts`, `.opencode/plugins/mars-<name>.hooks.ts`). Before, the hook stayed broken until the next `mars sync`.

## [0.37.0] - 2026-11-20

### Upgrade notes
- `[settings] managed_root`, which `mars init <dir>` wrote before this release, still works for one more minor, read as `targets` when no `mars.toml` or `mars.local.toml` sets `targets`. A sync warns (`field.deprecated`) until you replace it with `targets = [".claude"]`. When another file's `targets` overrides it, the warning says it has no effect and to delete it. `mars init`, `mars link` and `mars unlink` drop the key from the file they write. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#managed_root).
- Cursor support is deprecated and goes away in the next minor. A sync warns while `.cursor` is a target; run `mars unlink .cursor`. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-link).
- The first `mars sync` after upgrading rewrites a Claude or Pi skill that sets `model-invocable: false` or `user-invocable: false`. Its frontmatter keys come in a new order: same keys, same values, one rewrite. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/skill-compilation.md#model-invocable).

### Added
- **The `agy` target.** `mars link agy` writes Antigravity (`agy`) its skills, agents, hooks and MCP servers as a plugin in `.agy/`, and adds one entry to the project's `.agents/plugins.json` so `agy` loads it. Your own entries there are left alone. See [Antigravity](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#antigravity-agy).
  - **Agents.** An `agy` agent gets an explicit tool list. A `deny` or `ask` rule, which `agy`'s agent file cannot express, is reported as a lost restriction.
  - **Hooks.** A native `[targets.".agy"]` hook installs as written (default file `agy.json`). A portable `[hooks]` table is translated for `agy`'s events and replies by a hidden `mars hook run` command, and sync reports each event or answer that does not carry over.
  - **Reading.** `.agy/hooks.json` names the `mars` binary by absolute path, so `.agy/` is machine-local, like `settings.local.json`.
- `mars models list` includes `agy`'s models.

### Changed
- **Fewer warnings, each worth reading.** `mars sync` warns only when you can act on it, or when the installed files do less than the package declares. Examples:
  - a lost restriction, including `model-invocable: false` a target cannot carry;
  - a package's hooks Mars does not convert;
  - an MCP env key a target cannot set;
  - a hook event or answer a target has no counterpart for;
  - an agent's missing skill.

  Each prints once: on the sync that installs or changes the affected files, or when you link a target it applies to. An unchanged sync is quiet. Whoever wrote the item decides the level only when nothing is lost; schema advice about a dependency is an `info`. `--verbose`, `mars check` and `mars validate` still show every item.
- **Downgraded or removed.**
  - Now `info`: `mcp-env-missing`, a stale models cache with a refresh already running, `models-reasoning-missing` and the plain `.agents` deprecation.
  - `deprecated-agents-target` and `target-skills-duplicated` are one diagnostic. It is a warning only when a harness that also reads `.agents/skills` (`agy`) is linked, with the advice `mars unlink .agents`.
- **Collisions.** Collisions and edited installs are one line per source or target. The advice covers files Mars wrote and lost track of (`mars sync --force` adopts them).
- **The "lose restrictions" line.** It names skills as well as agents, and `--verbose` labels each restriction kind (`shell`, `tools`, `mcp`).
- **`mars doctor`.** It reports a missing skill as a warning and exits 2 only for an error. `mars doctor --json` adds `diagnostics` (`level`, `code`, `message`); `errors` and `warnings` stay for one minor release.
- **`mars validate` and `mars check`.** They print every warning through one printer, so hook and plugin warnings in `mars check` go to stderr.
- **Agent files under Meridian.** Under `MERIDIAN_MANAGED=1`, `agent_emission = auto` writes native agents for `agy`, which Meridian does not launch. Other harnesses keep today's behaviour.
- **Routing never selects `agy`.** Meridian does not launch it, whatever named it: the fallback list, `harness_order`, `default_harness`, an alias or `--harness`. `mars models resolve` and `mars build launch-bundle` fall through to a harness that can run the model, such as OpenCode. The trace says `Meridian does not launch agy`, and `--harness agy` fails with `explicit_harness_excluded`. Settings that name `agy` still load.
- **`mars init`.** `mars init <target>` records the target in `targets`. `mars init --json` no longer has `managed_root`, and the routing report's `target_source.field` is `targets` or `none`.
- **Routing trace.** `skip_reason` for a Pi that cannot be driven is `incompatible_harness`, not `pi_incompatible`, as `mars models list` already showed.

### Fixed
- Warnings in `mars.toml` itself, such as a deprecated key, show on a plain sync instead of only under `--verbose`.
- `mars sync` no longer says `already up to date` when it wrote or removed files in a target directory, such as a target added by editing the config. It prints `wrote N target file(s)`.
- A "warning: warning:" doubling in rename and `[package.tools]` messages.
- A transitive dependency's missing `[package] schema` was worded for its author instead of for you.

## [0.36.2] - 2026-11-20

### Fixed
- `mars add <repo> --plugin <name>` installs only the skills a marketplace entry lists when the entry's source is the repository root, even if the repository also has a `.claude-plugin/plugin.json` with its own `skills` key. `jamesrochabrun/skills --plugin frontend-designer` installed 24 skills and now installs 1.

## [0.36.1] - 2026-11-20

### Fixed
- `mars add VoltAgent/awesome-claude-code-subagents` no longer fails with `resolve authored package entry failed ... Not a directory`. A plugin whose `plugin.json` lists agent `.md` files (`"agents": ["./api-designer.md", ...]`) now imports them, and the repository asks for `--plugin <name>` like any other marketplace.

## [0.36.0] - 2026-11-16

### Upgrade notes
- `mars sync` no longer moves a dependency that has no `version` (or `version = "latest"`) to its newest release, nor a dependency locked at a bare commit to its repository's first tag. Run `mars upgrade` (or `mars upgrade <name>`) to pick up new releases; the sync summary names each dependency with one waiting. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#version-constraints).
- `mars upgrade <name>` with a name not in the project now says `not found in the resolved project graph`, not `not found in mars.toml`, and checks the name after resolving.

### Added
- `read('mars.toml')` in `@meridian-flow/mars-schema` returns every table Mars reads, not only `[package]` and the dependencies: `settings`, `models`, `agents`, `skills` and `plugin`, with the diagnostics `mars validate` gives. Each table that is valid on its own is returned; a broken `[settings]`, `[models.<alias>]`, `[agents.<name>]` or `[skills.<name>]` is left out with an error whose `path` names it. A `mars.toml` with no `[package]` still returns its dependencies. Every value is plain JSON, dependency entries included (a TOML date becomes text; a `__proto__` key or an integer beyond 2^53 is dropped with a diagnostic). `fields` and the dependency tables are unchanged, and `mars` itself still refuses a project's own broken `mars.toml` whole, with the same messages. See [what changed](https://github.com/haowjy/mars-agents/blob/main/npm/@meridian-flow/mars-schema/README.md#effort-and-aliases).
- `resolveAlias(rows, alias)` takes any model alias (a pinned `model` is returned as written), and `aliasCandidates(rows, alias)` and `resolveAliases(manifest, rows)` are new: every id an alias accepts, newest first, and every alias of a parsed manifest resolved the way `mars models resolve` does. The old `resolveAlias(rows, { match, exclude, provider })` call works as before. `narrowRows(rows, providers?)` applies the `catalog_providers` rule `mars` narrows models.dev by; resolve over narrowed rows to get the model `mars models resolve` picks. See [what changed](https://github.com/haowjy/mars-agents/blob/main/npm/@meridian-flow/mars-schema/README.md#effort-and-aliases).

### Changed
- `mars sync` keeps the locked version of a dependency that has no `version`, as it already did for one with a `version` the lock satisfies, and keeps a lock at a bare commit when the repository gains its first tag. The WASM `resolve` keeps them too.
- `mars outdated` lists dependencies that other packages require, marked `(transitive)` (`"transitive": true` in `--json`), and `mars upgrade <name>` takes any dependency in the resolved graph. The upgrade hint `mars sync` prints names each dependency waiting (`up v1.0.0 → v1.1.0`); `--json` adds `upgrades`. See [`mars upgrade`](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md).
- `mars upgrade` says which dependencies it moved (`moved  up v1.0.0 → v1.1.0`) even when no installed file changed; before, it could print "already up to date". A move under the same label (a branch pin that advanced, a tag moved to a new commit) names both commits: `moved  r main@a78e35c96dc4 → main@5868c2a9effd`. `--json` carries them as `dependencies_moved`.
- `mars outdated` shows a dependency locked at a bare commit by its short commit in LOCKED.
- The WASM string exports (`read` and the others) throw `input.invalid` for a non-string argument instead of "memory access out of bounds".

### Fixed
- The `--frozen` error for a locked commit the repository no longer has now says to run `mars sync` without `--frozen`, or `mars upgrade`. A first `mars add` of a URL whose archive is missing no longer blames a lock.

## [0.35.1] - 2026-11-16

### Upgrade notes
- A project that relied on a fetched package's `path` dependency now fails to sync. Declare that path dependency in your own `mars.toml` instead. The root's `path` dependencies, `[local-dependencies]` and `mars override --path` are unchanged. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md).
- TypeScript consumers of `@meridian-flow/mars-schema`: since 0.35.0, `Effort` and `AgentFields.effort` include `"minimal"` and `"auto"`, so an exhaustive `switch` or a `Record<Effort, …>` stops compiling until it handles them. 0.35.0's notes left this out. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md#effort).

### Fixed
- A git package's own `path` dependency is no longer read from your disk. `mars sync` used to follow it, install whatever package-shaped folder it found there and record the path in `mars.lock`. It now fails with `source error: <name>: `<package>` declares a path dependency `<name>`, which this resolution cannot read: a path names a folder on one machine`, the same `path` failure `resolve` in `@meridian-flow/mars-schema` already returned. v0.34.5 and v0.35.0 have this fault.

## [0.35.0] - 2026-11-16

### Upgrade notes
- A package that writes `effort: minimal`, `auto` or `null` (on an Agent or a model policy), or a model alias `default_effort` of `none`, `minimal`, or any value not in lowercase (`HIGH`, `Auto`), needs `requires-mars >= 0.35.0`. An older Mars refuses those values and fails the whole sync. `mars check` errors until `requires-mars` covers them, and `mars version` writes it. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md#effort).
- The models.dev catalog is now one snapshot per user in the Mars cache root, and Mars no longer writes a project's `.mars/models-cache.json`. A tool that reads that file (Meridian's cost estimate before its next release) finds it frozen at its last contents. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-models).

### Added
- Effort resolves to a level both the chosen model and harness take, read from models.dev. A level that isn't on both lists moves to the nearest one that is, and Mars warns. A tie goes up, and a move never lands on `none` unless `none` was asked. For example: "effort `max` → `high`: `o3` takes low, medium, high". A model that doesn't reason gets no effort. The warning is `launch.warning` in a launch bundle, and `agent.effort-moved` at sync (one line, or one per Agent and harness with `--verbose`).
- `minimal` joins the effort ladder: `none < minimal < low < medium < high < xhigh < max`. `auto` (or YAML `null`) sends no effort and overrides lower layers, while `none` turns reasoning off. `[models] default_effort` takes every value an Agent's `effort` does, and `--effort`, `[agents.<name>] effort` and model policies take `auto`.
- `mars models list` shows each model's reasoning levels: an `EFFORT` column, and `reasoning` in the JSON. `mars models catalog --json` adds `provider_key` and `reasoning`.
- `mars build launch-bundle --config-effort <level>` carries the caller's own configured effort above the alias's `default_effort`. `routing.catalog_row` in the bundle is the models.dev row of the model the harness runs, or `null`.
- `@meridian-flow/mars-schema` exports `resolve(input)`: the version resolution `mars sync` does, for a caller that fetches for itself.
  - It returns the fetches it still needs: tags, refs, and the files of a commit.
  - Once those are answered, it returns the lock rows to store verbatim, or the first failure with the text `mars sync` prints.
  - Answers can come in any order, and the later answer to the same fetch wins.

  The types and the loop are in the package README under `resolve`.
- `@meridian-flow/mars-schema` exports `resolveEffort`, `resolveAlias` and `effortLevels`, so a gateway resolves effort and `auto` aliases with Mars's own code. `Effort` gains `minimal`.

### Changed
- When a resolution restarts, a warning the discarded pass also printed is no longer repeated: warnings describe the final graph, once.
- When two things are wrong, an error found during resolution (a conflict, an engine mismatch, an unreachable repository) is reported before an error reading a dependency's hook folder or `[models]` table.
- A new pin or `mars upgrade` of an annotated tag records in `mars.lock` the commit the tag points at, not the tag object's id, whether chosen by version or by ref (`version = "stable"`). So `mars sync` and Meridian Flow write the same lock. An existing lock keeps its id through `mars sync`. The first `mars upgrade` on a lock that holds a tag object's id rewrites that id to the commit, even when no version changes, so expect a one-time `mars.lock` diff.
- Fetching a version takes one `git ls-remote` instead of two.
- A wrong `subpath` is reported as "`<name>`: subpath `<path>` does not exist in the source" (or "is not a directory"), with the same exit code. The message no longer prints the cache folder.
- The models.dev catalog is shared by every project and Mars build on the machine. A project's `catalog_providers` filters what it reads, and `models_cache_ttl_hours` still decides when that project asks for a refresh. A machine with no snapshot is seeded once from an old `.mars/models-cache.json`. Each command reads only the providers it needs.
- An alias's `provider` compares models.dev's canonical provider keys, so `mistralai` selects `mistral` models and `meta-llama` selects `meta` models. Before, those spellings matched nothing. Every alias in `meridian-base` resolves to the same model as before.
- `mars models refresh` says how many models it fetched and how many the project's `catalog_providers` let through. `--json` adds `fetched_models_count` next to `models_count`.
- Claude Code: `effort: none` becomes `low` with a warning, since Claude Code can't turn reasoning off. Before, it was left out of the native file.
- Cursor: a level the model has no slug for moves to the nearest slug and warns. Before, only `max` fell back, to `xhigh` then `high`, and every other missing level failed the launch. The bare slug counts as `medium`. A launch that sends no effort no longer needs Cursor's model list.

### Fixed
- A git network or authentication error while fetching a locked commit stops the sync with git's own error and keeps the lock. So does a commit that exists but fails to export (a smudge filter that errors, a full disk). Each used to be read as a missing commit, which dropped the lock and chose a newer version. A commit the remote really doesn't have still drops the lock with a warning.
- A locked commit that no tag or branch reaches any more, but the remote still serves, is now kept on a fresh cache too. Before, only an existing cache fetched it by hash.
- `mars sync` and `mars upgrade` no longer fail with "would clobber existing tag" when a tag was moved upstream. A lock keeps its commit until `mars upgrade` moves it.
- A version chosen before a resolution restart is reused only for the source it was chosen for, and only while it meets the current constraints. Before, a restart that changed where a dependency came from could install the old source's files under the new URL, and one that changed the constraint could keep a version outside it.
- A dependency cycle holds each edge to its constraint. `a ^1`, whose dependency `b` needs `a ^2`, is now a version conflict instead of a lock that breaks both constraints. Cycles whose constraints agree resolve as before.

## [0.34.6-rc.1] - 2026-11-16

None. CI-only change: workflow actions move to majors that run on Node 24; nothing a user or developer notices changes.

## [0.34.5] - 2026-11-16

### Changed
- After upgrading, each GitHub dependency is downloaded once more, because its cache directory has a new name. The old copies stay in the cache until `mars cache clean`.

### Fixed
- A git dependency outside GitHub installed the files of whichever commit of that repository Mars had fetched last, not the one `mars.lock` names. It showed with two dependencies on one repository at different versions, with an engine fallback, and with `mars sync` after `mars outdated`. Each commit now has its own directory in the cache.
- A dependency URL with a user or token in it (`https://user:token@host/repo`) no longer puts the credential into cache directory names, or into error messages that print those paths.

## [0.34.4] - 2026-11-16

### Changed
- `project` for `meridian-flow` lowers `mcp(...)` rules and MCP wire tokens onto Flow's connection tools (`mcp_describe`, `mcp_call`, `mcp_run`). Any `mcp(...)` deny or ask lands on all of them, whatever it names. An `allow` or `ask` under an allow-list gives none and stays `known` with a `note` saying so, because Flow cannot scope a connection tool to one server; Flow shows the note as a warning. Other hosts are unchanged. See [what changed](https://github.com/haowjy/mars-agents/blob/main/npm/@meridian-flow/mars-schema/README.md#project).

## [0.34.3] - 2026-11-15

### Added
- `[plugin].marketplace-repository` pins the generated Claude marketplace entry to the release tag, so installs from the marketplace get the tagged commit instead of `main`. See [the `[plugin]` table](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#plugin-optional).

## [0.34.2] - 2026-11-15

### Added
- `mars version --no-tag` bumps, rebuilds the plugin and commits without creating the tag, so CI can tag the pushed commit after its checks pass. With `--push` it pushes only the branch. See [mars version](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-version).

## [0.34.1] - 2026-11-15

### Changed
- a file that shares a slug with another is marked on both files with `import.duplicate-slug`, and `definition.duplicate-slug` is gone;
- a ref to a skill that no package in reach ships is now the `skill-ref.missing` error, even in a package with no dependencies; it used to be the `skill-ref.external` warning.

## [0.34.0] - 2026-11-15

### Upgrade notes
- Mars 0.34.0 no longer reads a package whose `[package]` has no `schema` (the pre-v1 format), and `mars migrate` is gone. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#package-without-schema).
- If a dependency of yours was published before schema 1 (for example `writing-sync` 0.1.1 locked in `mars.lock`), `mars sync` fails with `manifest.schema-missing`, names the version it resolved to and the dependency. Run `mars upgrade <name>` to take a newer version (widen its `version` constraint if `mars upgrade` keeps this one), or stay on a Mars before 0.34.0. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#package-without-schema).
- If you author a package with no `schema`, run `mars migrate` from Mars 0.33.x in its repository first, then upgrade; Mars 0.34.0 cannot do it. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#package-without-schema).
- `mars check` prints each finding in a package's files with its code and file, one group per file, and `--json` gains `diagnostics` next to `agents`, `skills`, `errors` and `warnings`. A script that parses the text must read the new layout. `--json` keeps its old fields, but the `errors` and `warnings` strings from a package's files now start with `[code]` instead of `error:` / `warning:`, so a script should read `diagnostics`. See [`mars check`](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-check).

### Breaking
- A package whose `[package]` has no `schema` is now an error (`manifest.schema-missing`): add `schema = 1`, or run `mars migrate` from Mars 0.33.x first. Mars no longer upgrades such a package in memory. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#package-without-schema).
- A consumer's `.mars-src/` and a manifest-less tree declared `mars-native` are read as schema 1, so a `.mars-src` Agent with no frontmatter is now `frontmatter.missing`. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#an-agent-with-no-frontmatter).
- `approval: yolo`, `effort: adaptive` and `effort: disabled` are ordinary invalid values. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#values-that-changed).
- `@meridian-flow/mars-schema`: `prepare` no longer takes `migrate`, and the `mars-legacy` classification and the `edited` change record are gone.
- Foreign-dialect trees no longer get pre-v1 keys rewritten. In a Claude dependency, `model_invocable` and `network_deny` now warn as retired and have no effect (the agent becomes invocable and the hosts are no longer denied), and a `permission` map warns instead of being set aside under `harness-overrides` with a hint. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md#agent-underscore-spellings).
- In `.mars-src/`, `tools: [Read, Grep]` is now the error `tools.list-form` (it was converted to allow rules), Claude-only keys such as `color` and `background` stay top-level as `field.unknown` Info instead of moving to `harness-overrides.claude`, and `disallowedTools` warns as retired instead of folding into a deny rule.
- An installed `.mars` tree that Mars wrote before 0.20 needs one `mars sync` before it reads again.
- A git dependency published without `schema` fails the sync with a message for the consumer: it names the resolved version and says to run `mars upgrade <name>` (or widen its `version` constraint if that keeps the version; under `mars upgrade` it leads with widening), or stay on a Mars before 0.34.0. A path dependency or an override gets the author message, which names its `mars.toml`.

### Added
- `field.retired`: a warning for a key Mars moved off (`disallowed-tools`, `permission`, `network_deny`, ...), naming the key and linking to how to fix it. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md).

- `@meridian-flow/mars-schema` exports `check({files, context?, declaredDialect?, dependencies?})`, which returns `{ diagnostics, dependency_diagnostics, missing_dependencies, unreadable_dependencies }`: what is wrong with a package, per file, from its bytes. While either dependency list is not empty the result is not a verdict. See [the package README](https://github.com/haowjy/mars-agents/blob/main/npm/@meridian-flow/mars-schema/README.md#check).
- `mars check` warns `skill.no-definition` for a `skills/<dir>/` that holds files and no `SKILL.md`; nothing reported it before.
- `definition.duplicate-slug`: two files with one slug and different names mark the first file too (`import.duplicate-slug` is on the second).

### Changed
- `mars build plugin` picks each agent's model per tree. When the agent's own `model:` doesn't run on that tree's harness, the build takes the first `model-policies` rule, in written order, whose model does, and applies that rule's `override` (effort, sandbox, approval, network). An agent with `model: terra` (a GPT alias) and a `sonnet` rule now gets `model: sonnet` in the Claude tree instead of Claude's default. Only `match: {alias}` rules are tried. The build reports which agents took a fallback model in one `plugin-model-fallback` info line per tree. See [Agent models](https://github.com/haowjy/mars-agents/blob/main/docs/plugin-authoring.md#fallback-models).

- `mars check` prints each finding in a package's files with its code and file, one group per file (`mars.toml` first, then by path), errors first within a file. Info prints in its own colour. What only the binary checks (the `requires-mars` floor, hooks, plugin output, model aliases, dependency resolution) prints after the groups, with no file. The rules behind it are one function, `mars_schema::check`, which `@meridian-flow/mars-schema` now exports as `check`.
- Findings graded by what the author loses (error: won't load or install; warning: something written won't take effect; info: nothing written is lost). Now Info: an Agent with no `description` (the message says Claude does not load it), an Agent with no `name`, a `name` that differs from the file or folder name (now for every dialect), a root item that a dependency also ships (the root's is installed), a translated value quoted so YAML could read it (`frontmatter.repaired`), a `[package]` with no `version` (`manifest.version-missing`), a Claude skill `name` outside `a-z0-9-` (`skill.name-invalid`) and a Claude skill `description` over 1024 characters (`skill.description-too-long`). `mars sync` and `mars init` no longer print the last four by default.
- A key a pre-v1 Mars read, in a file that says `schema = 1` (`disable-model-invocation`, `network_deny`, a `tools` entry of a skill, ...), is now a `field.retired` warning; it was a `field.removed` error, so a package that failed `mars check` with one now checks and installs, and the key has no effect. See [Retired keys](https://github.com/haowjy/mars-agents/blob/main/docs/config/retired-keys.md).
- A duplicate `name` is reported once per file, on each file, with the other file's path.
- A bad `requires-mars` and a bad `requires-meridian` are both reported; before only the first was.
- The "skill not found" error lists the packages searched without their versions, and the duplicate-across-packages note names a file or `mars.toml` instead of the label `selection`.
- `mars check` counts each Agent and skill file; two files with one `name` are two, where they were one.
- `--json` keeps `agents`, `skills`, `errors` and `warnings` (the strings change as the text does), and gains `diagnostics`: `{ source_path, code, severity, path, message }` for each finding in a file, info included, with `dependency` on a dependency's own Agent. A warning-level finding of a file (`field.restriction-lost`, `field.execution-ignored`, `field.retired`) is in both `warnings` and `diagnostics`; a finding now at info is in `diagnostics` and no longer in `warnings`, except a `field.unknown` note, which stays in `warnings` as before.
- `@meridian-flow/mars-schema`: `prepare` returns `manifest.version-missing`, `skill.name-invalid` and `skill.description-too-long` as `info` (they were warnings) and `frontmatter.repaired` in `changes` as `info`; `skill.name-mismatch` is gone, replaced by `definition.name-mismatch` in `check`.

- A duplicate-`name` error says `mars sync` installs both and one native file replaces the other, and `mars check` adds that the file is a symlink when it is. A skill's `definition.name-mismatch` says refs and install use the folder name. A slug two dependencies ship reads "shipped by both `a` and `b`; one is installed". `skill-ref.dependency` lists the Agent's own package first in `searched`.
- `@meridian-flow/mars-schema`: `inspect` of a root whose `kind` is `invalid` returns the manifest's findings under `diagnostics["mars.toml"]` (`manifest.schema-missing` for a package with no `schema`); `prepare` marks a package it could not read with `selection.unreadable: true`, and `check` judges no skill ref against it and lists it in `unreadable_dependencies`; `mars check` reports it as `[dependency-incomplete]`. A `prepare` result stored before 0.34.0 has no flag, so re-prepare stored dependencies.
- `mars check` and `check` no longer report `skill-ref.missing` on the root when the skill could come from a dependency that could not be read; that dependency's own error is the one shown.
- `@meridian-flow/mars-schema`: a `Map` of packages in `check` or `selectItems` gets the same unknown-key check as an object, and `index.d.ts` types both forms.
- The two dependency errors of `mars check` carry `[dependency-resolution]` and `[dependency-incomplete]`.

### Removed
- `mars migrate`, and the in-memory upgrade of a package with no `schema`.

### Fixed
- A `mars check` message about a file no longer names the wrong one: each carries the path of its own file.
- A symlinked Agent or skill is read as its target, as `mars sync` reads it, and no longer skipped with a warning. A link and its target that both sit in the folders Mars reads are now a `definition.duplicate-name` error, because `mars sync` installs both.

## [0.33.7] - 2026-11-15

### Fixed
- A sync killed while it updates a hook entry in `.claude/settings.local.json`, `.codex/hooks.json` or `.cursor/hooks.json` no longer leaves the file without the hook: removing the old entry and adding the new one are one atomic save.
- A sync no longer reports a hook file as written, or its stale hook keys as removed, when the save failed.

## [0.33.6] - 2026-11-15

### Fixed
- After a `mars sync` was killed while writing `mars.lock`, running `mars link`, `mars unlink` or `mars resolve` left every later `mars sync` and `mars repair` failing with "mars.lock changed since the pending write". These commands now recover the interrupted write first. The error no longer suggests `mars repair`, which could not clear it.

## [0.33.5] - 2026-11-15

### Fixed
- `mars unlink` finishes an interrupted `link` or `unlink` instead of leaving the target's lock records behind.
- `mars unlink` removes a target listed in `mars.local.toml`; before, it said the target wasn't managed, and the next `sync` installed it again.
- `mars link .mars` and `mars unlink .mars` are refused. `unlink .mars` could delete the canonical store, edits included.

## [0.33.4] - 2026-11-15

### Fixed
- A failed background refresh of the OpenCode or Cursor model listing, landing in the same second as the last good one, no longer reads as a healthy listing. Pi already did this correctly.

## [0.33.3] - 2026-11-15

### Fixed
- `mars add` no longer refuses a Claude Agent or skill whose unquoted frontmatter value YAML refuses (a `: `, or any of `{}[]*&#!|>%@` or a backtick, for example `description: [DEPRECATED] ...` or `... <example>Context: ...`), which Claude Code loads. The value is read as quoted text; `mars check` warns. Schema 1 files stay strict. See [Dialect](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#dialect).

## [0.33.2] - 2026-11-15

### Fixed
- An Agent whose frontmatter has no `name` now loads in Claude after `mars sync`: every native Agent file (`.claude`, `.codex`, `.opencode`, `.cursor`, `.pi`, and `mars build plugin` trees) carries the name Mars resolved, the file name when frontmatter has none.
- `mars sync` and `mars build plugin` now warn about Agents written for Claude with no `description`, which Claude does not load (`native-agent-no-description`). `mars sync` lists them in one line per sync.

## [0.33.1] - 2026-11-15

### Fixed
- A denied tool in a `.claude/agents` file now takes effect. Mars wrote `disallowed-tools`, which Claude ignores in an agent file; it now writes `disallowedTools`.
- A Claude plugin agent's tool list reads as Claude names it today: `KillShell` is `TaskStop` (and the rest of Claude's alias table), and retired tools (`BashOutput`, `TaskOutput`, `NotebookRead`) are removed. `Agent(types)` no longer becomes `SendMessage(types)` and `ListAgents(types)`.
- When Mars's capabilities give a Claude agent more tools than its list named (`Edit` also enables `Write`), sync warns with `agent.tools-widened` and names the added tools. A tool Mars cannot name is reported by name.
- A scoped deny such as `bash(git push *): deny` is no longer written to `disallowedTools`, in `.claude/agents` or the plugin tree. Claude removes the whole tool for a scoped entry there, so an agent like `coder` lost Bash and Skill. Only whole-tool denies are written; each scoped one is reported as a lost restriction (`mars sync` prints one line, `--verbose` one per agent). `mars build plugin` had the same bug and is fixed too.
- A Claude skill's `allowed-tools` and `disallowed-tools`, and an agent's `autoCompactWindow`, `omitClaudeMd` and `experimental`, stay in `.claude/` output through `harness-overrides.claude` instead of being dropped.

## [0.33.0] - 2026-11-15

### Changed
- An Agent file whose first line is not exactly `---` is now an error, `frontmatter.missing`, in a package that says `schema = 1`. Before, it read clean with every field at its default, the widest permissions, so a stray line above `---` turned `sandbox: read-only` into an unrestricted Agent. The error stops `mars check`, `mars sync`, `mars add`, `mars validate`, `mars build plugin` and `mars migrate`, and the `read` and `prepare` WASM calls. To fix your own package, put `---` as the file's first line, followed by the frontmatter and a closing `---`; an Agent with no frontmatter takes two `---` lines. If a dependency has such an Agent, your whole `mars sync` stops with the error, and `exclude` on that dependency does not help: ask its author to add the `---`, or pin the previous version. Pre-v1 and foreign packages, a project's `.mars-src/` and skills are unchanged. See [file rules](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md#file-rules).

## [0.32.1] - 2026-11-14

### Fixed
- `@meridian-flow/mars-schema`: `prepare` now adds a package's `[package.tools]` rules to each shipped Agent's `tools` reading, as `mars sync` writes them into the installed file. An Agent that names the same key keeps its own rule, and an added rule has `origin: "package"`. Before, a package's `deny` was missing from every Agent reading. `project(rules, host)` and `ToolRule.origin` are now documented for whole keys such as `bash(git *)`, and `project` keeps each rule's `origin`. When a package's `mars.toml` has any error (an invalid `[package.tools]` entry included), `prepare` gives each of its Agents a `package-tools.unreadable` error, as `mars sync` refuses that package. `--agent-tool-rules` and the bundle's `origin` column list `package`.

## [0.32.0] - 2026-11-14

### Added
- `project(rules, host)` in `mars-schema` and `@meridian-flow/mars-schema`: lowers an Agent's tool rules onto a host (`claude`, `codex`, `pi`, `opencode`, `cursor` or `meridian-flow`) with the code `mars sync` uses, and reports the native names for allow, deny and ask, each rule's gap or stricter rule, whether a pattern can be scoped, and the `default` an unmatched tool gets from a `*` rule. On `meridian-flow` the tool set is closed: a tool Flow lacks (`bash`, `web_search`, MCP refs and so on) is `absent`, so `unknown` there means only a name Mars does not recognize. See [the package README](https://github.com/haowjy/mars-agents/blob/main/npm/@meridian-flow/mars-schema/README.md#project).

## [0.31.1] - 2026-11-12

### Added
- `mars build launch-bundle` for an OpenCode agent carries `tools.opencode_permission`: the `permission` map Mars writes to the agent's native file, as an ordered list of `{permission, pattern, action}`. A launcher applies it instead of deriving its own rule. See [launch bundle](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md).

## [0.31.0] - 2026-11-12

### Upgrade notes
- The `allowed`, `disallowed` and `mcp` lists in `[agents.<name>.tools]`, deprecated in 0.30, are deleted. A leftover list fails the load at its own line (`wanted string or table`). Write rule entries instead: `bash = "deny"`, `"bash(git push *)" = "ask"`. See [agent tool rules](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#agentsname).
- `mars check` fails, where it warned, when `[package].requires-mars` is missing or lower than the package needs: `schema = 1` and `uses-providers` need `>=0.20.0`, `[plugin]` `>=0.19.0`, `[hooks]` `>=0.25.0`, and a `deny` or `ask` in `[package.tools]` or an agent's `tools` `>=0.30.0`. The error names the key and the line to write; `mars version` writes it. See [requires-mars](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#package-optional).
- A `.opencode` agent file now carries the agent's whole tool policy, so an agent with an allowlist or an `ask` rule decides the tools it names itself, over the project's `opencode.json` and OpenCode's built-in `read *.env: ask`. Put restrictions every agent must keep in `[settings.tools]`. See [the OpenCode agent file](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-compilation.md#opencodeagentsnamemd).
- A `min_mars_version` that does not parse fails the load; it used to warn and go on. A bare `0.30.0` means that version or newer, as in `requires-mars`.
- `disallowedTools` and `disallowed_tools` in a `schema = 1` agent file are refused as pre-v1 keys, and `mars migrate` turns them into deny rules. Before, Mars warned and the tool was not denied.

### Added
- `mars version` raises the package's `requires-mars` to what its keys need, says so, and keeps every other byte of the file, an upper bound included. `--json` adds `requires_mars`.

### Changed
- Fewer lines on a sync. A key Mars does not read (a typo, a key from a newer Mars, a deleted key) is reported by `mars validate`, `mars check` and `mars sync --verbose`, and no longer by a default `mars sync` or in the launch bundle's `warnings`. `validate --strict` no longer fails on one. What drops a restriction is still a warning or an error.
- `[overrides]`, `managed_root` and `targets` in the user `config.toml` are unread keys like any other (`[overrides]` was an error). The user config honors `min_mars_version`.
- `mars migrate` converts a `schema = 1` package's pre-v1 keys by the same rules as a package with no `schema`, so every key the reader refuses as pre-v1 has a working way out. A `permission` map moves to `harness-overrides.opencode.permission`; when a restricting key is written twice with different values, the restricting one is kept and noted.
- A `.opencode` agent file's `permission` map holds the `*` default, allows, `ask` rules, denies and scoped patterns. It is never looser than the agent's tool rules or its `harness-overrides.opencode.permission`, and is exactly the tool rules when there is no override. `mars sync` no longer reports those rules as lost for `.opencode`; `.codex`, `.pi` and `.cursor` are unchanged.
- An unknown key inside a `model-policies` rule in an agent file is reported; it was silent. One rule's rejections are all reported in one pass.
- A value Mars does not accept in an overlay is reported at the line of the value, not at the table header.
- A package whose `[package.tools]` holds only `allow` rules needs no `requires-mars` floor.

### Removed
- The `tool-overlay-additive` and `tool-overlay-lists-deprecated` notes, and the `agent-copy-fanout-moved`, `unknown-network-key`, `unknown-settings-key`, `stale-config-key`, `ignored-user-setting` and `compat-version-parse` warnings.

## [0.30.1] - 2026-11-11

### Upgrade notes
- 0.30.1 is the first published 0.30 build. The `v0.30.0` tag exists, but a GitHub Actions outage failed its release run and nothing was published from it. Everything listed under 0.30.0 ships in this version; there is no code change between the two.

## [0.30.0] - 2026-11-11

### Upgrade notes
- Of the rules that match a tool call, the strictest now wins on every harness (deny, then ask, then allow), however narrow a key is. `bash: deny` beside `bash(rg *): allow` turns Bash off; write `'*': deny` with the allows instead. `edit: deny` beside `write: allow` now denies writes on Claude and Pi, and `web: deny` beside `web_fetch: allow` denies the fetch. A longer scoped allow inside a shorter scoped deny or ask no longer wins. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#project-wide-tool-rules).
- An allow or ask that a stricter rule covers is no longer dropped. It stays in the agent's rules and the launch bundle with empty `native` and `native_tools`, a `covered_by` (`{"action": "deny", "key": "bash"}`) and a `note` naming the stricter rule. The bundle's `tools.set_aside` is always `[]` for this release, and `mars validate` prints `tool-rule-covered` in place of `tool-rule-set-aside` and `tool-rule-form-changes`. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#project-wide-tool-rules).
- A Mars from 0.29.0 up to this release fails the load on `allow` or `ask` in `[settings.tools]`. A project that uses them should set `min_mars_version = "0.30.0"`. See [older Mars](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#project-wide-tool-rules).
- A Mars before 0.30.0 reads `[package.tools]` as an unknown package field, warns, and installs the package's agents without the rules, exit code 0. Set `requires-mars = ">=0.30.0"` in a package that uses it. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#package-tool-rules-packagetools).

### Added
- `[package.tools]` in a package's `mars.toml`: tool rules that act as if each entry were written in the `tools:` map of every agent the package ships (`"bash(pkill -f *)" = "deny"`). A profile's own key wins; `[agents.<name>.tools]` replaces a key per agent. Values are `allow`, `deny` or `ask`; `*` is refused. `mars check` warns when `requires-mars` admits a Mars before 0.30.0. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#package-tool-rules-packagetools).
- `[settings.tools]` accepts `allow` and `ask` beside `deny`; `*` is still refused. A project-wide `allow` never gives an agent a tool that its `'*'` rule closes, and a project-wide `ask` on an allowlist agent asks only where the agent allows. See [project-wide tool rules](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#project-wide-tool-rules).
- `mars build launch-bundle --agent-tool-rules <path>` takes an agent's tool rules from the caller and applies the current `[settings.tools]` to them. Meridian uses it when a session continues or forks, so the agent's rules stay as the session started and project-wide rules are current. See [commands](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md).

### Changed
- Every native permission name goes to the strictest rule that names it, on Claude, OpenCode, Pi and Codex, so no name is in both a bundle's `allowed` and `disallowed` list. Mars no longer reports a tool that is "both allowed and denied". See [tool name projection](https://github.com/haowjy/mars-agents/blob/main/docs/config/agent-compilation.md#tool-name-projection).

### Fixed
- A project whose `min_mars_version` is above the running Mars now fails `mars sync` and `mars build launch-bundle` with `[compat-version]` (exit 2) and changes nothing on disk; before, only `mars validate` reported it. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md).
- A pre-v1 package whose `model-policies` entry has one bad `override` key now keeps the rest of the list: only that key is dropped. A lost `sandbox`, `approval` or `network` shows on every `mars sync` as `field.restriction-lost`; a lost `effort` is listed once as `field.execution-ignored`. See [migrating to schema 1](https://github.com/haowjy/mars-agents/blob/main/docs/config/migrating-to-schema-v1.md).

## [0.29.1] - 2026-11-11

### Fixed
- `mars sync` no longer warns `tool-rule-unsettled` that a project-wide deny "may not hold" on `.opencode`, `.codex`, `.cursor` and `.pi` against an agent's allow. None of those files writes the allow, and the next line already says the deny is lost there. The launch bundle's `note` on the project deny is unchanged. See [unsettled pairs](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#set-aside-rules-and-unsettled-pairs).

## [0.29.0] - 2026-11-11

### Upgrade notes
- A string-valued key in `[agents.<name>.tools]` other than `allowed` and `disallowed` used to be ignored. It is now a rule, so a stray one (`stray = "yes"`) stops `mars.toml` loading and names the key. See [rule entries](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#project-wide-tool-rules).
- A Mars before 0.29.0 ignores `[settings.tools]` and rule entries without a word, so a deny written there does nothing, and `min_mars_version` does not stop it: only `mars validate` checks that field. A project that relies on a project-wide deny must make sure everyone's Mars is 0.29.0 or newer. See [older Mars](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#project-wide-tool-rules).
- `[agents.<name>.tools] mcp = [...]` in the user config, `mars.toml` or `mars.local.toml` now fails the load, naming the file and key. It was ignored with a `stale-config-key` warning: delete the key and put each MCP grant in `tools.allowed` as `"mcp(server)"`. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#agentsname-overlay).

### Added
- `[settings.tools]` in the user config, `mars.toml` and `mars.local.toml`: project-wide tool denies for every agent and for a launch with no agent (`"bash(pkill -f *)" = "deny"`). Only `deny` is accepted; `allow`, `ask` and `*` fail the load and name the file and key. Layers merge by key. See [project-wide tool rules](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#project-wide-tool-rules).
- A project-wide deny that covers an agent's allow or ask sets that allow or ask aside: the agent's rules no longer include it, and the launch bundle lists it under `tools.set_aside` (`{capability, pattern, action, origin, by}`). See [set-aside rules](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#set-aside-rules-and-unsettled-pairs).
- `[agents.<name>.tools]` takes rule entries (`"bash(pkill -f *)" = "allow"`) beside `allowed` and `disallowed`. An entry replaces the same key in the profile and in `[settings.tools]`, for that agent only, which is how one agent is exempted from a project-wide deny.
- `mars validate` prints three `info` notes: each allow a project deny set aside (one line per rule, naming its agents), each profile with an unscoped deny or ask beside an allow it covers (that allow stops working in a release after 0.29.0), and each use of `allowed` or `disallowed`. `--strict` does not fail on them.

### Changed
- Every tool rule in `mars agents show --json` and in the bundle's `tools.rules` has `origin`: `profile`, `overlay` or `project`. Origin is not part of a rule's identity.
- A project deny that a target's agent files cannot carry is one line for the project in `mars sync`, named `tools.<key>`; `--verbose` lists it once per target instead of once per agent. A profile rule with the same key and action as a project deny is one rule of origin `project`.
- `mars sync` warns once for the project (`tool-rule-unsettled`) when a project deny and an agent rule may overlap and Mars cannot tell from the keys: it names the deny, one agent rule, the agents and the targets. It prints nothing when `.claude` is the only configured target. In the launch bundle the project deny carries a `note` on every harness but Claude, joined with `; ` to any note it already has.

### Fixed
- A pre-v1 or foreign agent file that writes `effort`, `mode` or `harness` as something other than a string (`effort: 3`) now gets a `field.execution-ignored` warning that names the value and the allowed values; `mars check` prints it in your own package and `mars migrate` lists it. Before there was no message. A `sandbox`, `approval` or `network` written that way keeps its `field.restriction-lost` line, which now also lists the allowed values. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/migrating-to-schema-v1.md).

## [0.28.0] - 2026-11-07

### Upgrade notes
- `hook.toml` target tables no longer read `fragment` (deprecated in 0.26). Rename it to `native-hook`. A dependency that still sets it keeps its last good install and warns. See [native hooks](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#native-hooks).

### Removed
- The `fragment` key in `hook.toml` target tables. Your own hook fails the sync with `field.removed`; a dependency's hook warns `hook-invalid-kept` and keeps the last sync's install. `hook-fragment-deprecated`, `hook.native-hook-conflict` and `plugin-hook-fragment-dropped` are gone.

## [0.27.4] - 2026-11-07

### Changed
- Mars no longer treats a scoped allow as a restriction; it only pre-approves the calls it matches. `mars sync` stops warning that an agent "loses restrictions (shell)" when its `tools` has scoped allows such as `bash(rg *)` and no plain `bash` rule. This reverses the report added in 0.27.2 (#329). A `bash: deny` beside a scoped allow, and a `'*': deny` allowlist, are still reported where the target can't carry them. Where a target's unscoped deny blocks the scoped allows beside it, `--verbose` now records those allows.

## [0.27.3] - 2026-11-07

### Fixed
- `doctor` reports a missing `.mars/` store alongside its other findings instead of exiting on it alone.
- `approval: confirm` writes `approval_policy = "on-request"` in Codex agent files. Codex has dropped `"untrusted"`.
- `mars sync` counts merged hook files such as `.codex/hooks.json` as written. `mars sync --diff` now previews them, and previews native skill copies that a real sync would repair.

## [0.27.2] - 2026-11-06

### Fixed
- `mars sync`, `add`, `upgrade`, `check`, `init` and `build plugin` print one line for the project when an agent loses a restriction. It lists the agents, the targets and the kinds lost as three separate sets, so it stays true for any mix. For example:
  ```
  warning: 5 agents (`asker`, `net`, `sbx` and 2 more) and project setting `default-network` lose restrictions across .claude, .codex and .pi (shell, MCP, network, permission) that the target does not apply; run `mars sync --verbose` for the rules per item and target
  ```
  The command in the line is the one you ran (`mars check --verbose`, `mars build plugin --verbose`). Closes #318.
- The kind follows the rule on every target, Claude included: a `bash: ask` is a shell loss, an `mcp(...)` `ask` an MCP loss, an `edit: deny` beside a `bash(rm *)` deny reports both, and an allow list that grants `bash` is a tool loss only.
- A capability with only scoped allows (`bash(rg *)` and no plain `bash`) is recorded as a lost shell restriction on every target, Claude included. It was never reported. Closes #329.
- Only a restriction prints by default. `model-invocable: false`, a `harness-overrides` key that carries no permission (`mode`, `developer_instructions`, an unknown key) and `default_network = "allow"` are listed under `--verbose`. A `harness-overrides` key that carries permissions (`sandbox_mode`, `approval_policy`, `permission`, `permissions`, `permission-mode`, `tools`, `disallowed-tools`) prints by default as a permission loss. `build plugin` gains `--verbose`.
- A project `[settings]` network key (`default_network`, `network-allow`, `network-deny`) is part of the same line, and `mars check` reports it as `sync` does. It replaces the separate `project-setting-dropped` warning.
- Contains #323:
  - `mars add` of an MCP-only package, a project-root `mcp/` entry, and any sync that edits or removes an MCP server list each MCP config file Mars wrote and no longer print `already up to date`; `sync --diff` previews them as `would update N MCP config files`. `sync --json` gains `mcp_files_changed`.
  - `already up to date` prints only when the sync wrote nothing and raised no warning other than advisory ones (lossiness notes, unset env vars, unknown hook events, package format notices). A failed write or a hand-edited file left in place withholds it. `sync --diff` prints `no pending changes found` instead.
  - `sync --diff` shows the MCP warnings a real sync would, and reports a hand-edited native agent as `would repair diverged native agent`. `mars validate` and `validate --strict` stay quiet about both.
  - A dependency whose `mcp.toml` fails to scan no longer deletes the MCP servers the last sync installed.
  - `mars validate` warns about each unknown key in `[settings]` (`unknown-settings-key`) and prints `validate: no errors, N warning(s)` when it has warnings.
  - `mars adopt PATH --root ROOT` and `mars build plugin PATH --root ROOT` resolve a relative `PATH` against the `--root` project when it does not exist in the working directory.

## [0.27.1] - 2026-11-06

### Fixed
- An empty `.agents/` directory is no longer reported. One with content says Mars does not touch it and to check that nothing in it is yours or tracked by git before removing it.
- `target ... has stale config entries` says to run `mars sync`.
- `source X collides with unmanaged path` leads with moving your copy out of `.mars/` (`.mars-src/` for an agent, skill or bootstrap doc you want to keep) and then warns that `mars sync --force` replaces every colliding path in the project and discards local edits, with `mars sync --force --diff` to preview. The `--force` clause is dropped where it cannot work.
- A local hook collision says to move the path.
- `mars doctor` in a project that has `mars.toml` but no `.mars/` says there is no compiled store yet and to run `mars sync` (same error, same exit code 3).
- `package.bootstrap` in a package's `mars.toml` says Mars does not read it and finds bootstrap docs in `bootstrap/<name>/BOOTSTRAP.md`. Part of #317.
- `mars doctor` no longer reports generated hook files (`.pi/extensions/mars-<name>.hooks.ts`, `.opencode/plugins/mars-<name>.hooks.ts`) as "divergent in target ... failed to hash ... Not a directory" on a clean install. Closes #128.
- `mars doctor` no longer calls an item it could not read a local modification: it says "could not check target item" or "wrong kind of file" with the reason. Its closing line follows what plain `sync` does per kind: an edited native agent or skill is overwritten by the next `mars sync` (copy the edit into its source first), an edited hook needs `mars sync --force` (project-wide, which the text says), a missing item needs `mars sync`, and nothing else is overwritten.

## [0.27.0] - 2026-11-02

### Added
- `mars agents list --json` rows report `subagents`, `model-invocable`, `native-harnesses` (the harnesses the last sync installed the agent into natively) and `fanout` (named in `[settings.meridian.fanout].agents`). `mars agents show` reports the same, plus `user-invocable`.
- `mars agents --model-invocable` lists only agents a model may pick, and the table gains the `M-INV` column, as in `mars skills`.

### Changed
- An agent without `mode` reports `subagent` instead of `""`, and `--mode subagent` now matches it.
- `mars agents` fails when the effective config can't be read, as `mars build launch-bundle` does.

### Removed
- The launch bundle no longer carries the agent inventory: `prompt_surface.inventory_prompt` and the `# Meridian Agents` block in `system_instruction` are gone. Meridian lists agents itself with `meridian spawn subagents`.

## [0.26.2] - 2026-10-31

### Changed
- `mars sync` and `mars upgrade` print `info` diagnostics only with `--verbose`. The default human report keeps warnings and errors; `--json` still carries every diagnostic.
- The `codex-hooks-need-trust` warning now says what to do: open Codex and run `/hooks` to review and trust the named handlers, which Codex skips until then.

## [0.26.1] - 2026-10-29

### Fixed
- `mars build plugin` now ships hooks generated from `[hooks]` in the OpenCode tree. A hook with no `opencode` native hook is no longer dropped from that tree with `plugin-native-hook-dropped`.

## [0.26.0] - 2026-10-29

### Upgrade notes
- Package authors: keep `fragment` until your consumers run Mars 0.26. Mars 0.25's reader rejects `native-hook`, so a dependency that switches early stays at its last good install there. See [native hooks](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#native-hooks).

### Changed
- `hook.toml` target tables now name the harness-native hook file with `native-hook`. `fragment` still works for one release and warns `hook-fragment-deprecated`; setting both is an error (`hook.native-hook-conflict`).
- Diagnostic codes `hook-fragment-*`, `plugin-hook-fragment-dropped` and `hook.fragment-*` are renamed to `hook-native-*`, `plugin-native-hook-dropped` and `hook.native-hook-*`.
- `@meridian-flow/mars-schema`: `FileOutput.fragmentProblem` is now `nativeHookProblem`.

## [0.25.0] - 2026-10-29

### Upgrade notes
- A package that uses `[hooks]` should set `requires-mars = ">=0.25.0"`: an older Mars rejects `[hooks]` and fails the whole sync, and a path or branch dependency has no older version to fall back on. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#upgrading).
- A plugin package that moves an `opencode.ts` fragment into `[hooks]` loses that hook in the OpenCode plugin tree until the tree can load generated hooks; keep the fragment for plugin builds. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#upgrading).
- An OpenCode or Pi target table in `hook.toml` must name its fragment (`fragment = "opencode.ts"`); an empty table is now an error in your own hooks. It used to pick up a stray `opencode.json` and install it as a plugin. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#upgrading).
- Codex runs a project's `.codex/hooks.json` only in a trusted project, and asks you to review new or moved handlers in its `/hooks` screen; Mars warns `codex-hooks-need-trust` when a sync moves one. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#ordering-and-codex-trust).
- Upgrading from Mars 0.23 or earlier: Mars forgets old MCP and hook records with a warning; delete the leftovers it names by hand. See [Upgrading](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#upgrading).
- Upgrading from Mars 0.11 or earlier (a version 2 `mars.lock`): sync once with any Mars from 0.12 to 0.24 first, or run `mars sync --force` once, which also overwrites local edits at those paths. See [Upgrading](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#upgrading).

### Added
- Write a hook once in `hook.toml` as `[[hooks.<Event>]]`, Claude's hooks JSON in TOML, and Mars installs it natively for Claude Code, Codex, OpenCode and Pi: entries in `.claude/settings.local.json` and `.codex/hooks.json`, a generated `mars-<name>.hooks.ts` plugin for OpenCode and extension for Pi. A harness gets the events Mars maps for it; Mars reports the rest (`hook-event-skipped`), and `mars check` lists them. See [which harness gets what](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#which-harness-gets-what).
- `${MARS_HOOK_TARGET}` in a hook command names the harness running it (`.claude`, `.codex`, `.opencode`, `.pi`, or `plugin` in a plugin build).
- `skip-targets = [".codex"]` at the top of `hook.toml` turns that harness's generated entries off. A hand-written fragment for a harness replaces the generated entries only for the events it declares; an empty event array turns that event off. See [choosing targets](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#choosing-targets-skip-targets).
- The WASM package exports `renderHooks(hookToml, targets, tokens?)`, returning each harness's output and diagnostics.

### Changed
- A dependency's `hook.toml` is read leniently: an unknown key or event warns and the rest installs. A dependency hook that becomes invalid keeps what the last sync installed (`hook-invalid-kept`) instead of failing the sync; one that was never installed installs nothing, with a warning. The same faults in your project's own hooks fail the sync. See [validation by origin](https://github.com/haowjy/mars-agents/blob/main/docs/config/mcp-and-hooks.md#validation-by-origin).
- A sync that changes no hook entries no longer rewrites the harness's hook file, so Codex keeps trusting what it already reviewed.
- `mars build plugin` writes the shared Claude-tree `hooks/hooks.json` as something Codex can also parse, leaving out handlers Codex rejects with a warning.
- Hook names may not contain control characters. A handler's `timeout` must be more than 0 and at most 2147483 seconds, and `onFailure` must be `block` or `continue`.
- Generated OpenCode and Pi hooks use Claude Code's per-event default timeouts (600 s; `UserPromptSubmit` 30 s; `SessionEnd` 1.5 s) instead of 600 s for every event. An `async` handler is never timed out, as on Claude.

### Removed
- Mars no longer cleans up state written by 0.23 and earlier: the old `.claude/.mcp.json` and `.codex/codex_mcp.json` MCP locations, the `codex_hooks.json` and `opencode.json` hook sweeps, and the version 2 lock promotion. Records Mars cannot interpret are dropped with a warning, and nothing is deleted.

### Fixed
- An error in a dependency's `hook.toml` names the package and hook, not Mars's internal staging path.
- `mars remove` and `unlink` no longer delete a `.codex/config.toml` that still holds your comments after Mars removes its last MCP server from it.
- A dependency hook whose `hook.toml` breaks, including its `name` line, keeps what the last sync installed. Mars now finds it by the hook's directory, recorded in `mars.lock` as `source_path`. Older Mars versions read the new lock and ignore that field.
- `mars sync` reports generated hook files it wrote (`wrote N generated hook files`, JSON `hook_files_rewritten`), and `mars sync --diff` previews them, instead of saying "already up to date" when only a generated OpenCode or Pi hook file changed.
- On Windows, a generated OpenCode or Pi hook that times out now kills its whole process tree, not only `bash`.

## [0.24.2] - 2026-10-28

### Fixed
- `settings.provider_order` no longer warns about providers Mars has seen, such as `opencode-go` or `xai`, on every launch. `mars models list` warns once about an entry Mars has not seen, such as the typo `anthropc`. `models resolve`, sync and launch bundles no longer print this warning.

## [0.24.1] - 2026-10-28

### Fixed
- `mars outdated --json` and every other `--json` command no longer print warnings and status lines (such as "`dep` is overridden by mars.local.toml") to stdout ahead of the JSON, so `json.loads(stdout)` works again. They go to stderr.

## [0.24.0] - 2026-10-28

### Added
- `@meridian-flow/mars-schema` (WASM) exports `satisfies`, `satisfiesRequirement`, `selectVersion` and `selectItems`, so a caller that resolves a package's dependencies applies the same version and item-selection rules as `mars sync`.
- `selectVersion({available, constraints, locked?})` answers `{pin}`, `{tag}` or `{untagged: true}`. It settles the constraints first, skips tags that are not versions, and treats `latest` as any version.
- `selectItems({packages, root?, requests?})` takes each package's `prepare` result as it is. The root's manifest entries apply as the consumer's own requests, with their filters and `exclude`; root items have `package: null`. Input keys are snake_case, and an unknown key (a typo, `rename`) throws.
- Every `@meridian-flow/mars-schema` export throws an `Error` with a `code`. The `prepare` result carries `selection`, the facts `selectItems` reads.
- A dependency entry in a package manifest whose filter conflicts (for example `agents` plus `exclude`) warns with `dependency.filter-conflict`; the selection is unchanged.
- Duplicate Agent and skill names across packages warn during sync; `selectItems` reports a root and a dependency item with one slug as `selection.duplicate-slug`.
- Remote MCP servers: an `mcp.toml` with `url` (instead of `command`) and optional `headers` is registered as a Streamable HTTP server in every target. A header value is a literal or `{ from = "env", var = "X", prefix = "Bearer " }`; each harness gets its own spelling (`${VAR}`, `${env:VAR}`, `{env:VAR}`, Codex's `bearer_token_env_var` / `env_http_headers` / `http_headers`). OAuth is left to the harness. SSE is not supported. A field that doesn't apply to the server's transport (`args`/`env` on a `url` server, `headers` on a `command` server) warns and is ignored.
- Importing a Claude plugin now brings its MCP servers: `.mcp.json` (with or without the `mcpServers` wrapper) and `plugin.json` `mcpServers` (inline, a path to a JSON file, or a list) become `mcp/<name>/mcp.toml` servers with `local` visibility, stdio and remote alike. A server Mars can't represent faithfully (SSE or WebSocket transport, `headersHelper`, `oauth` config, `${CLAUDE_PLUGIN_ROOT}`, `${VAR:-default}`, literal env values, `.mcpb` bundles, or a header carrying a credential Claude never sends to a remote server) is skipped with a warning naming the reason; harmless fields (`timeout`, `description`) are dropped with a warning. A bare skill repository's `.mcp.json` is not imported (it warns once).
- `mars-schema` exports the MCP server vocabulary and parser (`mcp_server`: `McpServerDef`, `McpTransport`, `HeaderValue`, `EnvRef`, `parse_mcp_toml`), and `@meridian-flow/mars-schema`'s `prepare` and `normalize` results carry a Claude plugin's translated servers (`mcp_servers`, each with its rendered `mcp.toml`).

### Changed
- `mars-schema` (breaking for crate consumers) now owns the dependency-entry vocabulary (`names`, `filter`, `dependency`, `git_url`) and the version rules (`version`: `parse_constraint`, `parse_tag`, `satisfies`, `satisfies_requirement`, `settle`, `select`, `choose`). `select` takes `PreferLockThenLatest` or `LatestOnly`; `--frozen` is the binary's own concept. The manifest reading carries the package's `[dependencies]` and `[local-dependencies]` and keeps a dependency entry's `rename` order. `Selection` is now `SelectionResult`, and selection computes the registry order itself.
- A `mars.toml` dependency entry with both `url` and `path`, or neither, is refused when the file is read.
- A skill's own `skills:` frontmatter no longer pulls other skills. An Agent's `skills` still do.
- `mars check` counts the skills the dependency graph installs, not every skill of a package that no filter reached, and shares one root-package selection path with install.
- Two requests that pin different refs of one package fail as a version conflict that names the package, in any declaration order and even when a request selects nothing. A pin beside a semver range fails too.
- `potential-version-drift` warns once per run, not once per resolve pass.
- The `.pi` target now gets MCP servers in `.pi/mcp.json`.
- A server that ships its own files (`${MARS_MCP_DIR}`) is written with an absolute path, so teams that commit `.mcp.json` see per-machine diffs for such servers.
- A locked version that still meets every constraint is kept even when its tag has been deleted upstream; only `mars upgrade` moves it. `selectVersion` of `@meridian-flow/mars-schema` now answers `{ locked: true }` instead of `{ tag }` in that case (and whenever the lock holds, even if its tag still exists), which breaks a caller that reads `.tag`; and `read("mars.toml")` is typed `ManifestRead` with `dependencies` and `local-dependencies`. `selectItems` refuses an `mcp-server` in `extra_items`.
- An MCP server that installs its own directory (`${MARS_MCP_DIR}`) needs a name of letters, digits, `-`, `_` and `.`, reported as `mcp.name-invalid` (was `mcp-invalid-name`). The plugin build reports what Codex cannot read as `mcp-lossy` (was `plugin-codex-mcp-env-rename`).

- `@meridian-flow/mars-schema`'s `vocabulary().natives["meridian-flow"]` now matches the tools Flow ships: `ask_user` maps to `ask_user` (was `ask`, which stays a tool-policy action word only), and `glob` is `absent` because Flow has no glob tool yet. `grep` still maps to `grep`.

### Removed
- The `import.mcp-not-converted` warning ("MCP servers are not converted yet").

### Fixed
- `mars sync` with `agents = ["foo"]` (or `skills`) no longer also installs an item of the other kind named `foo`.
- A dependency's Include filter now installs the package's bootstrap docs, as the resolver intended; a consumer's `exclude` of a bootstrap document holds when a skill ref pulls in its package.
- A package reached through two paths of the dependency graph installs its own dependencies whichever path the resolver met first. A diamond through a filtered entry could drop them.
- A dependency's broken `[local-dependencies]` entry warns instead of failing dependents' syncs.
- A manifest `plugin` entry with a `dialect` warns, since the dialect is ignored there.
- `parse_constraint` no longer overflows on `v` majors or minors past `u64::MAX`.
- MCP servers now reach the harness. Mars writes Claude servers to the project's `.mcp.json`, Codex servers to `.codex/config.toml`, and Pi servers to `.pi/mcp.json`. It no longer writes `.claude/.mcp.json` or `.codex/codex_mcp.json`, which neither harness reads; the next sync removes mars's entries from those files and deletes a file only if it ends up empty.
- Mars no longer overwrites or deletes an MCP entry it didn't write (#235). A same-named entry is kept with a warning (`mars sync --force` adopts it), and removal deletes only entries still equal to what mars wrote.
- `mars sync` warns when a skill links into a sibling skill that the consumer excluded or renamed, or that a name collision renamed (`name__<source>`), and names the link to use instead. Before, these links broke after install with no warning.
- A link to another skill's folder (`../c/`) no longer warns when the folder is installed.
- The link check covers every skill the same way: `mars check`, `mars sync` and a project's `.mars-src` skills agree, for Mars-native packages as well as Claude ones. A link is judged against everything installed, so a link to a skill a local one shadows, or to another package's skill, is not reported.
- `mars check` no longer fails a package whose dependency's Agent names a skill only the package ships; check and a consumer's `mars sync` now select the same way.
- A consumer's `exclude` now holds when another dependency reaches the same package through an unfiltered entry, in `mars sync` and in the `selectItems` export of `@meridian-flow/mars-schema`.
- The "upgrade available" hint after `mars sync` and the `UPDATEABLE` column of `mars outdated` no longer advertise a version that `mars upgrade` refuses because its `requires-mars` is too new.
- A bare `host/path` URL in a dependency's `mars.toml` is fetched over `https://`, as it already was in a project's own `mars.toml`.
- `mars add --only-skills --only-agents` reports the conflict against the real dependency name, not `cli`.
- A cache that was cloned at one tag no longer fails every later fetch after upstream deletes that tag, so a dependency locked at a deleted tag keeps its lock and `mars upgrade` can move it.
- `mars outdated` resolves the dependency graph as `mars sync` does, so its `UPDATEABLE` column honours version constraints from other packages and `mars.local.toml` overrides, and matches what `mars upgrade` picks. It fails like `sync` and `upgrade` when the graph cannot be resolved (for example an unreachable repository). A `?` row with a warning appears for a plugin-selected or `mars.local.toml`-overridden dependency, or when listing versions fails after the graph resolved.
- `mars check` names the dependency that owns an Agent whose skill is missing, with a hint to use a version that ships it.
- A dependency URL written as `user@host:path` or a bare `host:path` is treated as SSH for any user, not only `git@`. So `mars add bitbucket:owner/repo` now tries SSH to host `bitbucket` (it used to fail to parse); when that fails the error suggests `github:`, `gitlab:` or `owner/repo`.
- The upgrade hint after `mars sync` and `mars outdated` work for dependencies on hosts other than github.com and gitlab.com, and over SSH.
- `mars build plugin` no longer warns about links from the plugin's own skills to skills it ships from dependencies.
- A link written inside an inline code span or an indented code block (`` `[x](../y/SKILL.md)` ``) is no longer reported as a skill link, and a code fence now closes only on a fence of the same kind.
- A JSON MCP file Mars writes (`.mcp.json`, `.cursor/mcp.json`, `.pi/mcp.json`, `opencode.json`) ends with a newline.
- Hook config files (`.claude/settings.local.json`, `.codex/hooks.json`, `.cursor/hooks.json`) are now written through a symlink, keep their permissions, keep the order of your keys, and end with a newline. Before, a sync replaced a symlinked `settings.local.json` with a regular file, reset its mode to `0644` and sorted every key.
- Removing the last MCP server no longer leaves an empty MCP config file: a file mars changed and left empty is deleted, and a file with other content is kept.
- A malformed MCP or hook config file stops the sync with one `config error:` prefix (it was printed twice) and names the target that reads it.

## [0.23.4] - 2026-10-28

### Fixed
- A direct dependency's MCP servers with the default `local` visibility are now registered for its consumer, as the docs describe; before, only `exported` servers were. Every default-visibility server from a direct dependency now appears in the consumer's MCP config. Transitive dependencies still contribute only `exported` servers.

## [0.23.3] - 2026-10-28

### Added
- The user `config.toml` (`$MARS_CONFIG_DIR/config.toml`, else the platform `mars/config.toml`) accepts the same `[settings]`, `[models]`, `[agents]` and `[skills]` sections as `mars.local.toml`, so one file replaces per-project copies. It ranks below `mars.toml`: `user config.toml < mars.toml < mars.local.toml < CLI`. `[overrides]` is rejected there with an error that points to the project's `mars.local.toml`.

### Changed
- A user `config.toml` key that Mars once ignored with a warning (`default_model` and other `[settings]` keys) now applies. Unknown keys no longer warn, as in `mars.local.toml`.
- A TOML parse error in any config file reads `failed to parse <path>: …`, and a read failure carries the file path.

## [0.23.2] - 2026-10-28

### Fixed
- `mars check` no longer warns "has a model policy for alias `X`, which is not a catalog alias here" for aliases a dependency defines; it reads them from `mars.lock`, as `mars sync` does. When the lock records no dependencies, the warning says their catalogs were not consulted.

## [0.23.1] - 2026-10-27

### Fixed
- Importing a Claude plugin no longer warns about a link from one skill to another when the link still resolves after install. It warns when the target skill is not imported or the link breaks, and names the link to use instead.
- Links from a root `SKILL.md`, and links into a nested skill's folder, are now checked; they used to break after install with no warning.
- Importing a Claude skill that mentions `scripts/` no longer warns `skill.needs-scripts` ("runs scripts; … will not work until scripts can run"); the check is removed.

## [0.23.0] - 2026-10-27

### Added
- `mars build plugin` now registers the package's agents in the OpenCode plugin. OpenCode lists each as `<plugin>:<agent>` and can spawn it as a subagent. See [plugin authoring](https://github.com/haowjy/mars-agents/blob/main/docs/plugin-authoring.md#opencode-agents).

## [0.22.0] - 2026-10-27

### Upgrade notes
- The `harness-overrides` namespaces are now `meridian-flow` and `meridian-cli`, replacing `flow` and `meridian`. Run `mars migrate` to rename them in place, comments kept. See [what changed](https://github.com/haowjy/mars-agents/blob/main/docs/config/migrating-to-schema-v1.md).

### Changed
- The two Meridian hosts are named in full everywhere: `harness-overrides.meridian-flow` and `harness-overrides.meridian-cli`, and the vocabulary row `natives.flow` is now `natives["meridian-flow"]`.
- `mars check` and the reader report the old names as `field.removed` and name the new key.
- `mars migrate` renames the old keys in place in pre-v1 and schema 1 agents and skills, and `mars add` installs pre-v1 packages that still use them.
- When a file has both the old and the new block, `mars migrate` merges them key by key, including nested mappings such as `capabilities`. Where both set the same key, the new block wins and the dropped key is named in a warning. A dropped `permission` or `capabilities` entry is reported as `field.restriction-lost`.
- A key in the old block that is not a string is carried over, so the reader reports it, and `mars migrate` no longer turns that invalid file into a valid one without saying so.

## [0.21.0] - 2026-10-27

### Upgrade notes
- A top-level `resident-rearm-budget` or `meridian-capabilities` in an Agent is now a `field.removed` error, where v0.20.7 only warned about the unknown key; package authors run `mars migrate`, which moves both, values and order unchanged, under `harness-overrides.meridian`. See [what the migration changes](https://github.com/haowjy/mars-agents/blob/main/docs/config/migrating-to-schema-v1.md#what-it-changes).

### Added
- `harness-overrides.meridian` is a reserved consumer namespace, as `harness-overrides.flow` is for Flow: Mars keeps the block in `.mars/agents/` and never writes it to a native file, a plugin tree or a launch bundle. Its keys belong to the Meridian CLI: `resident-rearm-budget` (an integer) and `capabilities` (a map). See [the consumer namespaces](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md#harness-overrides-and-the-consumer-namespaces).
- `@meridian-flow/mars-schema`'s `prepare` takes `migrate`, the repair `mars migrate` makes to a schema 1 file: a removed Agent key whose replacement is a `harness-overrides` key moves there. Left off, a schema 1 file is read exactly as written.

### Changed
- `mars migrate` repairs a schema 1 package that still carries a key schema 1 moved under a `harness-overrides` namespace (`permission`, `resident-rearm-budget`, `meridian-capabilities`) instead of failing the run on it, with one conflict rule: a block already written wins and the top-level twin is dropped with a note, which says a restriction was lost when the twin is `permission`. Any other removed key still fails and names the file and the key.
- Adding an entry to an existing `harness-overrides` block keeps the comments, flow style and indentation you wrote in the entries beside it; when the block has to be re-rendered instead, the file is reported `fully rewrote`. See [editing minimally](https://github.com/haowjy/mars-agents/blob/main/docs/config/migrating-to-schema-v1.md#it-edits-minimally).
- The docs no longer describe `.agents/` as a default target: with nothing linked, a sync writes only to `.mars/`, `mars link DIR` adds `settings.targets`, and `mars init` creates no target directory.

### Fixed
- `mars build plugin`'s term scan reads only what a package ships: a `harness-overrides` block owned by a consumer namespace (`flow`, `meridian`) no longer warns that the Agent "mentions meridian" in a package without `requires-meridian`, and text the package does ship (a harness entry sharing a line with one of those blocks, a comment after it) stays scanned.
- `mars migrate` no longer reports a schema 1 definition's YAML parse error twice (`definition.upgrade-failed` beside `yaml.invalid`): the reader names it once.
- `permission` advice for a value Flow does not define no longer sends the author back to `harness-overrides.flow.permission`, which would reject it again: a `write` grant is pointed at `tools`, and a permission map at `harness-overrides.opencode.permission`.

## [0.20.7] - 2026-10-27

### Upgrade notes
- Changelog entries go in the PR body's `## Changelog` section now. `CHANGELOG.md`
  `## [Unreleased]` is an empty anchor and no PR edits that file; CI rejects a PR that adds
  content under the anchor or a release heading. See
  [the PR body gate](https://github.com/haowjy/mars-agents/blob/main/.github/workflows/README.md#pr-body-gate).
- `scripts/manually-release.sh` collects merged PR notes by default, so it needs an
  authenticated `gh`. `--notes-file PATH` adds notes after the collected ones, and
  `--no-collect` releases from that file alone (offline, or a direct-push-only range). It no
  longer promotes `[Unreleased]` or refuses an empty one. See
  [manual backfill](https://github.com/haowjy/mars-agents/blob/main/.github/workflows/README.md#manual-backfill).

### Changed
- A changelog entry no longer blocks a PR. Entries are written in the PR body's `## Changelog`
  section; the release job renders that section into `CHANGELOG.md` under the new version
  heading and uses it as the GitHub Release body. Nobody edits `CHANGELOG.md` in a PR, so two
  branches can no longer conflict on it.
- Every merge since the last release contributes its notes, once per PR. The release job walks
  the first-parent commits since the last `release: v` commit, resolves each commit's merged PR
  targeting `main`, renders the bodies deduplicated by PR number, and always includes the
  merging PR. A `release:skip` merge, a failed or cancelled run, and two merges in one push keep
  their entries. If a second merge lands while that release is still running, the second run
  sees that the first release already contains it and skips instead of cutting an extra version
  that repeats its notes.
- The PR gate refuses a `CHANGELOG.md` edit. `.github/workflows/pr-body.yml` validates the
  body's `## Changelog` section, then compares the branch's file with the base branch's and names
  what the PR adds: content under `[Unreleased]`, or a release heading (a pasted `## [X]`, a
  second `## [Unreleased]`, a duplicate of a released heading). A typo fix inside a released
  section still passes.

### Fixed
- `## [0.20.5]` ships the entries #238 added. They landed under `## [0.20.4]` because a branch
  that merged `main` back in appended to the `### Fixed` block the 0.20.4 release had left
  below its own heading, so `0.20.5` released empty; the two entries now sit under `[0.20.5]`.
- `scripts/manually-release.sh` resolves a relative `--notes-file` against the directory it was
  invoked from, and runs the full preflight before writing version bumps, so a failed gate
  leaves the tree clean.

## [0.20.6] - 2026-10-27

### Fixed
- `mars build plugin` clears the sentinel's `root_files_previous` recovery record once the root
  files are written, so a package whose root `package.json` changes (every version bump) is
  byte-identical to an immediate rebuild instead of needing a second build. A publication killed
  between the tree swap and the root-file rewrite is still resumed by the next build.

## [0.20.5] - 2026-10-27

### Fixed
- A dependency narrowed by any include filter (`agents`, `skills`, `only_skills`, `only_agents`)
  now still contributes its exported MCP servers, instead of silently dropping every server it
  declares. Filters select agents, skills and hooks; they never named servers. Upgrading: a
  newly visible server whose name matches an entry you wrote by hand in that target's MCP config
  replaces that entry.
- `mars build plugin` keeps the building package's own agent and skill names when a dependency
  defines the same name: the root ships `rev.md` and the dependency `rev__adep.md`, instead of
  both being renamed to `rev__pkg.md` and `rev__adep.md`.

## [0.20.4] - 2026-10-27

### Added
- `${MARS_MCP_DIR}` in an MCP server's `command` or `args` names its own `mcp/<name>/` files.
  `mars sync` installs that directory beside each target that writes MCP and substitutes the
  installed absolute path; `mars build plugin` copies it into each tree and maps the token to
  the harness plugin root (or resolves it at runtime in the OpenCode tree). A server that never
  names the token registers and copies exactly as before, and a target that writes no MCP
  config receives no directory. Executable bits are preserved and a removed server prunes its
  installed directories. A token-using server's name must be a single path component; other
  names skip that one server with a warning.

### Changed
- Anything unmanaged at `<target>/hooks/<name>/` no longer fails `mars sync`, whether it is a
  directory or a file where that directory belongs. It warns, survives untouched, and withholds
  that target's hook entry, as an MCP server's unmanaged `mcp/<name>/` already did;
  `mars sync --force` adopts and overwrites it.

### Fixed
- A FIFO, socket or device inside a skill, hook or MCP server directory is rejected with an error
  naming it, instead of hanging `mars sync` while hashing the tree. File errors from that hash walk
  now name the path instead of `<unknown>`.
- Editing an installed hook or MCP server directory under `.claude`, `.codex`, `.opencode`, `.pi`
  or `.cursor` now reports `target-divergent` with the `mars sync --force` / `mars repair` hint, as
  skills already did on targets without skill variants; the edited copy is kept and its config
  entry is withheld.

## [0.20.3] - 2026-10-27

### Fixed
- A generated-plugin sentinel with a Windows-absolute path entry (`C:\x`, `\\server\x`, `/x`) is rejected on every host, and `root_files_previous` entries are validated like `root_files`. `mars-schema` now owns the one generated root-file table and sentinel validators that the binary and `mars check` use, so a new plugin tree cannot be accepted by one copy and refused by the other. The binary reports the reason `mars-schema` gives, which names the offending entry, instead of testing the rules a second time.

## [0.20.3-rc.1] - 2026-10-27

### Fixed
- `@meridian-flow/mars-schema` publishes to npm again: its `package.json` names the source repository, which npm needs to verify provenance.

## [0.20.2] - 2026-10-27

### Fixed
- `mars sync` no longer fails with `Not a directory` on a dependency read without a `mars.toml` (a foreign skill tree, a `subpath` into another repo) whose `skills/` holds a file such as `__init__.py` or `README.md`; the file is ignored, as in 0.18.
- `mars check PATH --root DIR` checks `PATH` instead of failing, so `meridian mars check <package>` works again.

### Changed
- README plugin support table: cells are generated from what each plugin tree actually does. Grok
  agents now list the Claude agent fields that are dropped; Codex and Grok hooks state the `claude`
  fragment rule. Generated plugin output is unchanged.

## [0.20.1] - 2026-10-26

### Fixed
- An installed `.mars` tree an older Mars wrote reads again without `mars sync` first: when an installed Agent or skill reports a pre-v1 spelling, it is upgraded in memory exactly as a pre-v1 package is and read again, so a skill's `type` or an Agent's `model_invocable` no longer drops it from the launch bundle, `mars skills`, `mars agents` or `mars models prompting`. Schema v1 text and files that are invalid rather than pre-v1 read as before; authored packages that declare `schema = 1` stay strict.
- Codex gets `effort: max` as `max`: its models accept the level, so the native file and the launch bundle no longer write `xhigh` and warn that they approximated.
- `mars migrate` adds `[package] requires-mars = ">=0.20.0"` to a package that has no requirement, so a migrated schema v1 package needs no hand edit. It never rewrites an existing one: a requirement that allows a Mars older than 0.20.0 is reported with `mars check`'s warning and left as authored, and so is a manifest it cannot edit minimally (an inline `[package]` table).

## [0.20.0] - 2026-10-26

Schema v1: one versioned format for agent definitions, skills and the `[package]` table, read by `mars-schema` and shared with the npm package. See [Schema v1](docs/config/schema-v1.md) and [Migrating a package](docs/config/retired-keys.md#package-without-schema).

### Breaking
- Sync reads every package as schema v1 before writing any installed content. An error (removed key, invalid value, `tools` list form, unclosed or non-mapping frontmatter, duplicate key, YAML anchor, `yes`, `no`, `on` or `off` in a boolean field) now fails `mars sync`, `mars add` and `mars upgrade` with exit 2 and changes no installed content, target file or `mars.lock` (a fresh project still gains `.mars/sync.lock`); `mars check` exits 1. Before, sync installed such files with a warning. Unknown keys still warn and are kept. A package with no `schema` in `[package]` is upgraded in memory with one warning that names it; a tree with no `mars.toml` is translated by its dialect's rules, and a key or value translation cannot make schema v1 moves under `harness-overrides.<dialect>` (or is dropped when no harness reads it) with a warning that names it, so only an authored schema v1 file is refused for its fields.
- Agent keys removed: `disallowed-tools` (write `tools: {name: deny}`), `fanout` (use `[settings.meridian.fanout]`), `models`, `mcp-tools`, `autocompact`, `autocompact_pct`, `model_invocable`, `user_invocable`, `network_allow` and `network_deny` (write `network-allow`, `network-deny`), a `tools` list, `permission` (now `harness-overrides.flow.permission`) and `approval: yolo` (now `never`).
- Skill keys removed: `type` (now `metadata.type`; the launch bundle still reports `skill_type`), `when_to_use`, `tools`, `disallowed-tools`, `allowed-tools`, `model_invocable`, `user_invocable`, `invocation`, `disable-model-invocation`, `allow_implicit_invocation`. Skills carry no tool policy; `[skills.<name>.tools]` overlays are deleted.
- `package.visibility` removed from the manifest.
- Compaction comes only from `[models.<alias>]`. Agent and overlay `autocompact`/`autocompact_pct`, and `autocompact`, `autocompact_pct` and `harness` in `model-policies` overrides, are gone. A `model-policies` override sets only `effort`, `sandbox`, `approval` and `network`.
- Precedence for effort, sandbox, approval and network: CLI, `[agents.<name>]` overlay, matching `model-policies` rule (overlay, then profile), the profile's own value, `[[settings.model-policies]]`, `[settings]` `default-network` (network only), alias `default_effort` (effort only). A profile rule's override now beats the profile's top-level value, which was the reverse. Example: `meridian-dev-workflow`'s `coder` has `effort: max` and a `deepseek` rule with `override: {effort: high}`; with `deepseek` its bundle's effort was `xhigh` and is now `high`, and `explorer` goes from `medium` to `low` the same way. To keep the top-level value, delete the rule's `effort` override.
- An `[agents.<name>]` overlay with `approval = "yolo"` fails `mars.toml` loading. v0.19.0 passed `yolo` into the bundle. Write `never`.
- A marketplace dependency with several plugins and no `plugin` is an error that lists them. Add `plugin = "<name>"` to the dependency entry (or run `mars add <marketplace> --plugin <name>`). A marketplace with one plugin keeps working without it.
- After upgrading Mars, `mars sync --frozen` fails once with `lock file would change`: schema v1 changes the installed bytes of pre-v1 packages and so their checksums. Run `mars sync` once and commit `mars.lock`.
- The launch bundle's `execution_policy.effort` can be `none`; the bundle stays version 4, so a consumer that maps efforts must handle it.

### Added
- `mars provide <provider>@<version>=<directory>` installs a host program's own skills into
  `.mars/skills/` and records the names in `.mars/provided.lock`, a machine-local file no other
  command writes. Nothing committed changes: `mars.toml`, `mars.lock` and every managed target stay
  byte-identical, and provided skills are never projected. A fast path answers `up-to-date` without
  the sync lock only when a re-plan would write nothing — the record matches the source and every
  source skill is either claimed by a package or installed with its source bytes and executable
  bit (installs are `0o644` plus the source's execute bits, so flipping a script's execute bit replaces the skill) — so a skill left
  out earlier (shadowed, collided) installs once the blocker is gone, and a run whose plan changes
  nothing writes nothing. A held lock answers `busy`, an interrupted sync answers `sync-pending` until `mars repair` or `mars sync` recovers it,
  and a crash mid-apply converges on the next run, which reclaims a skill directory the killed run
  left staged under `.mars/skills/`. `--json` reports the status, the recorded names
  and per-name `installed`/`replaced`/`adopted`/`removed`/`shadowed`/`collisions`; shadowed names
  and collisions are reported on every run while they last. `FileLock::try_acquire` is the one
  non-blocking lock helper now shared with the model probing caches, which log a lock error and
  skip the cache instead of reading it as contention.
- `[package] uses-providers = ["meridian"]` names hosts that supply skills at sync time; each entry
  must match `[a-z0-9][a-z0-9-]*`. A dependency's agent may list `<skill>__<provider>` for a
  declared provider: the ref resolves, nothing is pulled, and sync continues with
  `provided-skill-unavailable` where the host has not run `mars provide` (silent where it has).
  A ref to an undeclared provider stays `skill not found` on every machine, with a conditional
  `uses-providers` hint, as does a typo. The resolver never reads `.mars/provided.lock`, and
  `mars.lock` is byte-identical with or without a host. See
  [mars.toml](docs/config/mars-toml.md#provided-skills-and-uses-providers).
- A package item or `.mars-src/` item that wants a destination a provider installed replaces it,
  instead of `unmanaged-collision` or "blocked by unmanaged destination"; the next `mars provide`
  reports it `shadowed` and drops its record. Sync treats a recorded destination as Mars-owned
  through one ownership rule (`mars.lock` claim or provided).
- In a package repository, sync warns `provided-skill-undeclared` for a local agent ref to a
  provided skill whose provider is not in `uses-providers`. `mars check` (the publish gate, which
  ignores `.mars/provided.lock`) passes a declared `<skill>__<provider>` ref and fails an undeclared
  one naming `uses-providers`, with or without `[dependencies]`. `mars doctor` scans the canonical
  store and warns, instead of erroring, on a missing `<skill>__<provider>` ref; it does not read the
  record. Sync reads a corrupt or newer `provided.lock` as nothing provided, with one
  `provided-lock-unusable` warning; a missing one is silent. A recorded
  name counts as provided only while `.mars/skills/<name>` is a directory, so sync,
  `mars validate --strict` and `mars doctor` agree when a package replaced a provided directory and
  was later removed; ownership still follows the record, which covers directories a crash has not
  left behind.
- `[package] schema = 1`, the schema v1 format. It can still change in a 0.x minor release, listed in the CHANGELOG; from Mars 1.0 a change in meaning needs schema 2.
- `mars migrate [--check]` upgrades a package's authored definitions to schema v1 in place. It rewrites only the top-level keys that change and keeps every other byte, including a body whose line endings differ from the frontmatter's; a rare full rewrite re-renders the frontmatter only and copies the body as authored. It never touches dependencies, `.mars/` or `mars.lock`, and in a consumer project migrates only `.mars-src/`.
- `mars-schema` crate and `@meridian-flow/mars-schema` npm package (WebAssembly) with one reader for agents, skills and `mars.toml`: `read` returns a plain-object reading (file spellings, `null` for absent, `Uint8Array` bytes, mapping keys in file order) with stable diagnostics keyed by structured path; `emitValue` and `rewriteBlock` are a quote-safe YAML emitter for lossless editors; `vocabulary` publishes the tool capabilities, their aliases and each host's native tools, with a typed Flow table; `prepare`, `inspect` and `normalize` read a whole repository as packages. Fixture suites pin every behaviour and run in Rust and Node.
- `inspect` and `normalize` read Claude plugins, marketplaces (`strict` and `source` rules) and bare skill trees as schema v1 packages with relocated `skills/<slug>/` and `agents/<slug>.md`, a generated `mars.toml` and provenance; commands, hooks and MCP definitions are reported as not imported. Skill tool keys are dropped with a warning, `type` and `version` move to `metadata`, an unquoted `description:` colon is repaired, and Agent `disallowedTools` merge into `tools`. Dependencies without `mars.toml` go through `normalize`; `agent-skills` is a dialect.
- `plugin = "<name>"` on a dependency installs one plugin of the Claude marketplace at its `url` or `path`; each plugin is its own dependency, package and lock entry. A marketplace with exactly one plugin needs no `plugin`; with several, a dependency without one is an error that lists them. A plugin in another repository (`github`, `url` and `git-subdir` sources, at the entry's `sha`, else `ref`, else default branch) is fetched like any git source; `npm`, `archive` and `command` sources are refused naming the shape. `mars.lock` records the plugin and its content commit beside the marketplace's: `mars sync` replays both, `mars upgrade` re-reads the marketplace and resolves the content anew and reports a plugin whose source moved, and `--frozen` requires the locked content commit. Only a plugin dependency's lock entry gains `plugin` and `content`. `mars add <marketplace> --plugin <name>` writes the entry.
- `effort: none` (and `--effort none`) asks for no reasoning effort and stays distinct from absent end to end. Codex writes `model_reasoning_effort = "none"`; Claude has no off value, so its agent file omits `effort` and reports the loss; OpenCode, Pi and Cursor write no effort field.
- `when` on a `model-policies` rule (one non-empty line) describes when the rule's model fits. `mars models prompting @agent` prints the Agent's guide ahead of the alias's text, and the Agent inventory marks Agents that have one. `mars check` warns on a policy alias it cannot resolve, naming the agent and file.
- `ls` and `work` are tool capabilities. `harness-overrides.flow` is a reserved namespace for Flow that Mars passes through and never interprets.
- Reference pages for [schema v1](docs/config/schema-v1.md) and [migration](docs/config/retired-keys.md#package-without-schema), and READMEs for the crate and the npm package.
- `mars check` warns when committed plugin output was built by another Mars version than the running one (the sentinel's `mars_version`): a Mars upgrade can write different files for the same inputs, which the input fingerprint cannot see. Rebuild with `mars build plugin`.
- `mars check` warns when a package that declares `schema = 1` has a `requires-mars` that allows a Mars older than `0.20.0`, the first release that reads schema 1. A plugin package with no `schema` keeps the `0.19.0` floor; the warning names one floor, the higher. v0.19.0 built `schema = 1` packages without complaint, and wrongly.

### Changed
- Installed files under `.mars/` get mode `0o644` plus the source's execute bits, the rule target projection already used; before, a skill, hook or bootstrap doc copied the source's full mode, so a `0600` file stayed unreadable to the group.
- Mars prepares every package (dependencies, `.mars-src`, the local package, `mars check`, `validate`, `migrate`, publish inputs) through `mars_schema::prepare` before it mutates anything. The authored tree stays untouched; sync projects prepared bytes into the recoverable `.mars/.staging.pending` generation after the diagnostic gate and publishes it by rename. Relative path dependencies resolve from the authored origin. Pre-v1 `.mars-src` content is upgraded in memory with a warning that names `mars migrate`.
- A package declaring `schema = 2` or higher is one `schema.newer` error ("package declares schema N; this Mars reads schema 1 — upgrade Mars") and nothing else.
- Frontmatter is bounded: a block over 64 KiB (`frontmatter.too-large`) or with more than 64 open brackets (`frontmatter.too-deep`) is not parsed. Nested brackets stalled the YAML scanner for seconds at 64 KiB. `read`, `prepare` and the npm package apply the same limits.
- Sync targets, lossiness preview, plugin builds and `doctor` take Agents and skills from the prepared package, not a second walk of the materialized tree; the binary's walk finds only hooks and bootstrap documents.
- Native agent files (`.claude`, `.codex`, Cursor, plugin trees) resolve effort, sandbox, approval and network through the launch bundle's chain, minus the CLI layer, so `[agents.<name>]` scalars, the matching `model-policies` rule and `[[settings.model-policies]]` apply; an artifact that names no model gets only the overlay and top-level values.
- A project's `[settings]` network (`default-network`, `network-allow`, `network-deny`) is reported once per Codex target (`project default-network is not projected to .codex`), not as a dropped field on every Agent; an Agent's own `network` keeps its per-Agent warning. Plugin builds ignore the package's own `[settings]` network.
- `[agents.<name>]` and `[skills.<name>]` overlays are consumer configuration outside the schema; a dependency's own overlay tables are inert. Keys they no longer read are ignored with a warning that names them.

- An unknown key in an Agent or skill reaches no native file (skills used to pass it to every harness); the `field.unknown` warning says to use `harness-overrides.<harness>`. Skills read `harness-overrides` like Agents.
- `harness-overrides.<harness>` is written into that harness's native Agent and skill files and plugin trees (Codex: extra TOML keys), never another harness's. A key Mars lowers itself keeps Mars's value and the override is dropped with a warning.
- Importing an OpenCode agent maps `tools: {write: false}` to `allow`/`deny` and keeps `permission`, `temperature` and the other OpenCode-only keys under `harness-overrides.opencode`; it failed `mars sync` before and v0.19.0 installed it.
- Importing a Claude plugin keeps its Claude-only keys instead of deleting them: `color`, `maxTurns`, `permissionMode`, `memory`, `background`, `isolation`, `initialPrompt` and `hooks` on Agents, and `argument-hint`, `arguments`, `model`, `effort`, `context`, `agent`, `hooks`, `paths` and `shell` on skills move unchanged to `harness-overrides.claude`, with an info message (`agent.claude-keys-moved`, `skill.claude-keys-moved`) in place of the old `*.claude-keys-dropped` warning; `mars sync` prints one line per package with the count of files translated.
- `mars migrate` prints each key it removed, by code and file (and as `dropped` in `--json`), and maps `adaptive`/`disabled` effort in `model-policies` overrides as it does in `effort:`.
- `[agents.<name>]` `effort`, `approval`, `sandbox` and `network` are checked when `mars.toml` loads; stale overlay keys (`autocompact*`, `tools.mcp`, `[skills.x.tools]`) warn by name, in `mars.toml` and `mars.local.toml` alike. The error lists `max`.
- The pre-v1 upgrade (in memory and `mars migrate`) moves Claude-only keys to `harness-overrides.claude`, the same list the Claude importer uses, so a pre-v1 skill's `argument-hint` still reaches `.claude/`.
- Commands that save `mars.toml` or `mars.local.toml` (`add`, `remove`, `link`, `unlink`, `override`, `init`, `models alias`, and sync mutations) edit the authored document: only the changed keys are touched, so comments, key order and unknown `[package]` and `[dependencies.<n>]` keys survive. Unknown dependency keys warn (`field.unknown`) like package keys. `mars add` then `mars remove` of the same dependency leaves `mars.toml` byte-identical. `mars init` writes `[dependencies]` only; v0.19.0 also wrote the default `[settings] models_cache_ttl_hours = 24`, which still applies when absent.
- Removing a frontmatter key no longer reorders the keys after it.
- `mars sync`, `check` and `doctor` warn once per pre-v1 package (`legacy-package`, with the count of files to upgrade) and no longer repeat each key the upgrade drops or moves; `mars migrate` lists those. The upgrade and `mars migrate` keep a CRLF file CRLF.
- A Claude-only key that `harness-overrides.claude` already sets is dropped with a warning that names it, and the override wins; a `harness-overrides` or `claude` entry that is not a mapping leaves the keys in place with a warning.
- Diagnostics keep the schema crate's own code (`yaml.non-json-value`, `skill.name-*`, `marketplace.*`) in `--json` output, not `schema-diagnostic`.
- A skill's `disallowedTools` is a removed key like `allowed-tools`: the reader errors on it and the pre-v1 upgrade drops it with a warning. It used to be an unknown field.
- "Valid harnesses" lists read claude, codex, pi, opencode, cursor.
- The `@meridian-flow/mars-schema` `.wasm` builds for size (936 KB, 373 KB gzip, from 1.27 MB). Parsing is about 60% slower: 78 definitions read in 7.9 ms, from 4.8 ms.
- `effort: max` is a level of its own, above `xhigh`, and no longer reads as `xhigh`: the bundle's `execution_policy.effort` carries `max` for every harness but Codex (a consumer that maps efforts must handle it; the bundle stays version 4), `mars build launch-bundle --effort` takes it, the `@meridian-flow/mars-schema` `Effort` type gains it, and a model alias's `default_effort` accepts it. Claude agent files and plugin trees write `xhigh` as `xhigh`; v0.19.0 wrote it as `max` because Claude Code had no other spelling. Codex tops out at `xhigh`, so a Codex file and a Codex bundle write `max` as `xhigh` and report it as approximately mapped. On Cursor, where the model slug carries the effort, `max` picks the `-max` variant, else the model's `-xhigh`, else `-high`, and warns.

### Fixed
- `mars sync` and `check` no longer walk `node_modules` and every other tree under a package looking for generated plugin output; one bounded walk checks the marker as it enters a directory.
- A skill with a YAML anchor reads its fields and reports `yaml.anchor` beside them, as an Agent does; `mars agents` and `mars skills` list it instead of skipping it.
- `mars check` prints its success line only when there are no errors.
- `mars remove <repository>` after `mars add <repository> --plugin <name>` (or a `--subpath`) says `did you mean` and names the dependencies that start with `<repository>/`; the dependency is named `<repository>/<plugin>`.
- Dependency `dialect` accepts `opencode` and the `open-code` spelling v0.19.0 required, and `agentskills`, `agent_skills`, `marsnative` and `mars_native` as the dialect parser does.
- A `mars.local.toml` `[settings]` key Mars does not read is kept, as in `mars.toml`, instead of failing the load; one that looks like network policy warns by name.
- A dependency with no `mars.toml` that carries keys only pre-v1 Mars defined (`fanout`, `models`, `model_invocable`, `approval: yolo`...) installs instead of failing as a foreign tree: those keys are rewritten one by one in whichever dialect the tree is read, so a `tools` list still restricts the agent and a sibling skill's `model_invocable` still renames, as in v0.19.0. A tree declared `dialect = "mars-native"` is upgraded as a pre-v1 package.
- A dependency with no `mars.toml` and an OpenCode Agent (a `permission` map, or a `tools` map of booleans) is read as OpenCode without a declaration: `write: false` becomes `write: deny` and `permission` and `temperature` reach `.opencode/agents/` through `harness-overrides.opencode`.
- A translation never moves a key Mars lowers itself (an Agent's `model`, `effort`, `tools`, `skills`, `mode`; a skill's `license`, `metadata`, `user-invocable`, `disable-model-invocation`, `alwaysApply`) under `harness-overrides`, where native lowering would discard it: an invalid entry of `tools` is dropped and the rest kept, an invalid scalar is dropped, each with a warning. Native lowering and the translation read one list per kind, both in `mars-schema`. The legacy upgrade drops what it cannot convert instead of writing it to `harness-overrides.flow`, which holds only `permission`.
- Losing a restriction in a translation or upgrade (a `deny` or `ask` tool entry, a `network-deny` host, `network`, `permission`, `sandbox`, `approval`) is a change coded `field.restriction-lost`, naming the agent. `mars sync` prints it on every run, beside the count of files translated, and `mars migrate` lists it with the other keys it dropped (plain output and `--json` `dropped`, for `.mars-src` too). For a `permission` map the note says it is OpenCode's and to declare `dialect = "open-code"`. A `network-allow` or `network-deny` list with one bad entry keeps its valid entries and drops only the bad one, reported per entry.
- Prediction: a skill's `allowed-tools` is a key the Agent Skills specification defines, so it no longer counts as Claude evidence, and Claude evidence found only on skills ranks below an Agent written the way only OpenCode writes one (a `permission` map). An OpenCode Agent beside a standard skill with `allowed-tools` reads as OpenCode, not Claude. A tree predicted OpenCode still reports `commands/` as not imported.
- OpenCode agent files carry deny rules as `permission: {<tool>: deny}` (OpenCode's current tool control; `tools` booleans are deprecated), merged over the author's `harness-overrides.opencode.permission`. A scoped deny rule, an allow and an `ask` stay reported as dropped. An OpenCode agent imported with `tools: {write: false}` keeps its denial in `.opencode/agents/`; the file used to lose it.
- `approval: yolo` in an Agent file is one error, not two.
- `mars doctor` hashes a bootstrap document as its directory, so it no longer fails with `Not a directory` (v0.19.0 did too).
- `mars check --root PATH` validates `PATH`; `--root` was ignored.
- `mars add <dir> --plugin <name>` (or `plugin = "<name>"`) on a Mars package says it is a Mars package, read as one, and to drop `plugin`. It claimed the `.claude-plugin/marketplace.json` was missing when a package's own plugin output had put one at its root.
- A Cursor plugin build no longer reports an Agent's `mode` as dropped (and `mars sync` no longer lists it as approximately mapped for `.cursor`): the Cursor agent file writes it.
- The "effort maps to --variant on subprocess only" note (OpenCode, Cursor) and Pi's effort note no longer fire for `effort: none`, which writes nothing for those harnesses.
- Colour codes are written only to a terminal: output piped or redirected carried raw escape codes unless `NO_COLOR` was set. `NO_COLOR` still turns colour off on a terminal.

### Security
- `mars sync` refuses a dependency holding a symlink that leaves the package (`authored package entry escapes package root`). v0.19.0 copied the target, such as `/etc/hostname`, into `.mars/`.
- A dependency URL, tag, ref or locked commit that starts with `-` is refused before git runs (`--upload-pack=<cmd>` would run `<cmd>`), and `--` precedes the repository and the checked-out revision. `plugin` names are letters, digits, `-`, `_` and `.`, starting with a letter or digit, so `mars add <marketplace> --plugin ..` is an error. `mars-schema` refuses a marketplace entry's unsafe repository or ref (option-like, whitespace, `ext::`, `file://`, an absolute path, any scheme but `https://` and `ssh://`) as an `unsupported` source with a reason, and a `sha` that is not a full commit; a plugin name that is not a name is left out of the list. A marketplace can no longer name a local repository for a plugin.

## [0.19.0] - 2026-10-26

### Added
- `mars build plugin [PATH] [--out <dir>]` builds owned Claude, Cursor, and OpenCode plugin trees
  from a package's publish graph. Explicit output uses the nested
  `<dir>/{claude,cursor,opencode}/` layout with a root `.mars-plugin.json` sentinel.
- `[plugin]` configures committed output, identity, marketplace, description, and harnesses.
  Configured builds also generate the Claude and Cursor catalogs and root OpenCode `package.json`;
  `[package]` supplies author, homepage, and license metadata.
- `mars check` reports stale, hand-edited, skipped, or root-conflicted configured plugin output and
  warns when plugin packages do not require Mars 0.19.0 or newer.
- Build and commit configured multi-harness plugin output during `mars version`, with rollback-safe
  publication and a `--no-plugins` escape hatch.
- Plugin builds refuse source symlinks that leave the package, and special files, so published
  output never carries files from outside it. `[package].authors` takes `"Name <email>"` strings or
  `{ name, email }` tables, and plugin-only metadata never blocks `mars sync` or `mars list`.

### Fixed
- `mars sync --diff` and `mars version`'s validation pass no longer create `.mars/` state: a dry
  run stages in a temporary directory and never creates a sync lock (it takes an existing one so a
  concurrent real sync cannot show it a torn snapshot), so a package repo that does not gitignore
  `.mars/` stays clean for the next release.
- OpenCode sync now registers MCP servers under native `mcp` entries with `{env:VAR}`
  environment references and records each written entry in `mars.lock`. Legacy `mcpServers`
  entries Mars owns migrate on the next sync, and stale cleanup removes only the section the lock
  names, so same-named user entries survive. A non-object `mcp` value fails sync before any write.
- A failed MCP config write keeps the lock records of unchanged entries, which are still on disk,
  so a later sync can still remove them. It used to drop every record for that target.
- OpenCode sync now warns when a hook fragment lacks the required default `{ id, setup }` export,
  matching plugin builds while still installing the fragment.
- Plugin-only package metadata no longer blocks `mars version` for packages without `[plugin]`,
  and malformed non-table `plugin` values survive config loading and saving so non-plugin commands
  can continue while `mars check` and plugin builds report the invalid value.
- Native agent compilation now preserves `skills.load` versus `skills.available`: Claude and
  Cursor no longer preload available-only skills, while every target receives `/name` body
  guidance for skills its per-agent format cannot preload. Claude also repeats load guidance as a
  reminder for `--agent`, whose session path does not honor the native preload field.
- Hook order now follows shortest dependency depth, changing only when a direct dependency is
  also reached transitively. Codex users may need to re-trust moved hooks once with `/hooks`.
- Discovery, MCP discovery and staging skip any directory holding a valid `.mars-plugin.json`
  (generated plugin output), so a committed plugin tree is never re-imported as package source.
  A package's own configured `[plugin].dir` is excluded directly and silently from its `sync` and
  `check`; other generated trees still report each skipped path.
- Explicitly or automatically renamed agents and skills now carry their installed names in
  frontmatter, and `subagents:` references follow explicit agent renames as well as collision
  renames. Native agent sync also removes prior claims that are absent from the current emission
  set, including outputs left by dependency removals and renames.
- MCP server collisions now prefer the shallowest package, then dependency declaration order,
  so a package's own server cannot lose to a transitive dependency.
- Skill and hook copies now preserve source executable bits.

## [0.18.4] - 2026-10-25

### Changed
- Agent inventory prompts no longer include Meridian prompt-file and parallel-spawn usage tips;
  Meridian's injected guidance owns command usage.
  
## [0.18.3] - 2026-10-25

### Fixed
- Unknown hook and MCP `visibility` values now warn and remain local instead of being silently
  treated as local.

## [0.18.2] - 2026-10-25

### Fixed
- `mars check PATH` now resolves package path dependencies relative to the checked package,
  rather than the caller's working directory.
- `mars check` and `mars init` now report publish-view configuration warnings instead of
  dropping them; `mars check` also reports dependency-resolution warnings.
- Hook emission now uses the same filter- and collision-selected hook as installation, so an
  excluded hook no longer suppresses another dependency's installed hook or causes a false
  not-installed warning; shadowed dependency hooks no longer cause that warning either.
- Hook fragments removed by a filter or shadowed by a local hook are no longer validated, so
  a broken one no longer fails `mars sync`.
- `mars version` now changes only `[package].version`, preserving comments, formatting,
  ordering, and unrecognized tables in `mars.toml`.

## [0.18.1] - 2026-10-24

### Changed
- `mars version` now fills an empty changelog release section from package commit subjects since the latest reachable stable `v*` tag, opens an editor only with terminal stdin/stdout/stderr, and restores the starting commit plus changelog and config state when a pre-tag release step fails.

## [0.18.0] - 2026-10-24

### Added
- Agent `network: allow|deny|allowlist` mode plus canonical `network-allow` and
  `network-deny` host sets. Modes resolve by policy precedence; host sets merge across user
  config, project/local settings, profile, overlay, and repeatable CLI flags. Hosts accept
  exact names, IPs, `*.x` (subdomains), and `**.x` (apex plus subdomains). The launch bundle
  adds `execution_policy.network` as one `{mode, allow, deny}` object plus
  `provenance.network_source`, and fails an empty allowlist closed to `deny` with a warning.
  Both `_` / `-` separator spellings are accepted, duplicate spellings are errors, and other
  network-looking keys warn instead of silently losing a deny. Host validation rejects ambiguous
  numeric and hex-style endings and top-level wildcards, canonicalizes IPv4-mapped IPv6, and
  points Unicode users to punycode. Built-in web tools remain governed by `tools: web`; harness
  launchers report enforcement limits.
- User network defaults in `$MARS_CONFIG_DIR/config.toml` (or the platform Mars config
  directory): `[settings] default_network`, `network-allow`, and `network-deny`. An empty
  `MARS_CONFIG_DIR` is treated as unset.
- `--network allow|deny|allowlist` plus repeatable `--network-allow` / `--network-deny`.
  Package profiles reject deny-host replacement and tool replacement tables; those replacement
  forms belong to consumer overlays.

### Changed
- **Upgrade:** if a plain `[agents.<name>.tools]` or `[skills.<name>.tools]` `allowed` /
  `disallowed` list was intended to narrow the profile, change it to `{ replace = [...] }`
  ([how lists combine](docs/config/mars-toml.md#adding-to-or-replacing-a-permission-list)).
  These are the only existing permission sets whose behavior changes; the network sets below
  are new. Non-empty plain tool lists now add, while an empty plain list remains a no-op. A
  replacement drops every lower rule for that action, including `'*': allow`; existing `ask`
  rules and the `'*': deny` allowlist marker survive. For one release, Mars warns once for each
  non-empty plain tool list and names its source file; empty lists and `{ replace = [...] }` do
  not warn. A project tool list also now applies when a matching local block omits that list; the
  warning names both files and recommends a local `{ replace = [...] }` list or removing the
  project list. Package profiles cannot use replacement tables. The launch bundle, native agent
  files, and staged skills all use the same merge.
- **Upgrade:** matching `mars.toml` / `mars.local.toml` agent and skill blocks still use 0.17's
  whole-entry replacement for scalars, options, model policies, and unknown keys. The two new
  network sets (`network-allow`, `network-deny`) and the two changed tool sets (`tools.allowed`,
  `tools.disallowed`) instead compose. Use `{ replace = [...] }` where a local set should discard
  the project set and lower profile entries. Adding only `network-deny` to a local agent block
  still drops the project block's `model`, `harness`, `description`, and model policies; repeat
  the needed project scalars and model policies in the local block. `[models.*]` retains
  whole-entry replacement.

## [0.17.0] - 2026-10-22

### Added
- `image` tool capability (alias `view_image`): Codex `view_image`; Claude, OpenCode and Pi open images with their read tool, so it has no switch there.
- Launch bundle `tools.capability_natives` (additive in bundle schema 4), always carrying the
  resolved harness's native names and status for the `agent` and `task` capabilities. Launchers
  can enforce platform rules without keeping a second native-name table; the names come from
  the same projection as `tools.rules[]` and retain older-build names such as `TaskOutput`.
- Launch bundle `tools.rules[]` (additive in bundle schema 4): one entry per profile
  statement, `{capability, pattern, action, native, native_tools, native_status}`.
  `native` carries permission-rule spellings; `native_tools` carries the unscoped harness tool
  names the rule concerns. Consumers no longer have to infer either fact from the other.
  `native_status` is `known`, `absent` (the harness has no such tool) or
  `unknown` (Mars cannot name it: a gap to report, with the reason in `note`, for example
  "codex loads skills by reading files; no switch"). The `*` rule names no tool: empty
  `native` and `native_tools`, no `native_status`, no `note`. `tools.allowed` / `tools.disallowed` /
  `tools.mcp` stay, derived from the rules, for one release; they cannot carry `ask`, `*`
  or the capability behind a name.

### Changed
- Clarify bundle MCP permissions and document Meridian's compaction and skill-description use.
- `.cursor` target unmaintained. Support stays; no longer tested or extended.
- Tool vocabulary: `task` now means the task-list tools (Claude `TaskCreate`…,
  OpenCode `todowrite`, Codex `update_plan`), no longer an alias of `agent`
  (sub-agents). `web` is its own capability (`web_search` + `web_fetch`), no longer an
  alias of `web_search`. `todo_read`/`todo_write` fold into `task`. Claude-dialect
  packages keep working: staging renames Claude's `Task` tool to `agent`. That lift runs
  for every package not declared `dialect = "mars-native"`, in list and map form, and only
  for the exact spelling `Task`; every other name is case-insensitive. So `Task` means
  sub-agents in a lifted package and the task list in a mars-native one: set
  `dialect = "mars-native"` on the dependency whose `Task` means the task list.
- `tools: allow` / `tools: deny` (scalar) is a validation error instead of being read as
  a tool named `allow`/`deny`.
- `tools:` maps accept `ask` as an action next to `allow` and `deny`, and `'*'` as a
  capability (`'*': deny` plus allows is an explicit allowlist). Native agent files
  cannot hold `ask`, or an allowlist with nothing allowed; both are reported as
  dropped lossiness.
- Native tool names come from explicit per-harness tables (`compiler/tool_natives.rs`),
  one capability to one or more real tools: bare Claude `edit` is `Edit`, `Write` and
  `NotebookEdit`; `web` is `WebSearch` + `WebFetch` (OpenCode `websearch` + `webfetch`);
  `ask_user` is `AskUserQuestion` (OpenCode `question`). A capability a harness cannot do
  is `absent`; one it can do with no tool to switch it (Codex and Pi `skill`, Codex
  `web_fetch`, and Codex `read` / `glob` / `grep`, which it does through the shell) is
  `unknown`, so an unenforced deny is reported instead of counted as met; that gap carries
  its reason in `note`. A name Mars has no row for, or does not recognize, is left out
  instead of guessed, with its reason in `note` and, at `mars sync`, a warning (the
  PascalCase / lowercase naming convention is gone). The launch bundle adds no
  `warnings[]` entry for any permission gap: `native_status` and `note` are the only
  channel. Claude `task` also names `TaskOutput`, which Claude removed in
  2.1.277 but older builds still offer. Codex `bash` covers `exec_command` alone
  (`write_stdin` only feeds a session `exec_command` opened); `agent` covers the whole
  sub-agent tool family on Claude (`Agent`, `SendMessage`, `ListAgents`) and Codex
  (both multi-agent versions). Fixes Claude `Websearch` / `Askuser`, and OpenCode
  `browser`, which matched no tool. Cursor rows are carried over unchanged.
- Claude scoped file rules now use the permission categories Claude actually consults:
  `write(path)`, `edit(path)` and `notebook(path)` emit `Edit(path)`, while `read(path)`,
  `glob(path)` and `grep(path)` emit `Read(path)`. Bare rules keep their tool names, and
  `WebFetch(domain:...)` was already correct. Their `native_tools` still name the actual
  callable tools (`write(path)` → `Write`, `grep(path)` → `Grep`), so an allowlist does not
  remove the tool while adding its scoped permission. Known scoped rules carry a `note` when
  the category covers sibling tools; when two scoped capabilities collapse to one permission,
  `deny` beats `ask`, which beats `allow`.
- A rule on a narrower capability wins over a broader one for the tools they share, so
  `edit: deny` with `write: allow` leaves Claude's `Write` allowed (the `edit` deny covers
  `Edit` and `NotebookEdit`) instead of denying it. The bundle's `native` lists, the flat
  lists and native agent files carry the resolved names. A tool that stays both allowed
  and denied because the harness has one tool for both capabilities (Codex and OpenCode
  `write` / `edit`) is reported as agent-file lossiness and as a `note` on both bundle
  rules, with no bundle warning.
- A Claude agent file gets `tools:` only from a map-form `'*': deny` allowlist, because
  Claude reads that field as "only these tools". Map-form `allow`
  entries are grants, not an allowlist, so they no longer turn into `tools:`. Omitting
  `tools:` inherits every tool, so nothing is lost and no lossiness is recorded.
- `mars.toml` `[agents.<name>.tools].allowed` replaces the profile's allow rules and keeps
  its deny and `ask` rules; `disallowed` replaces its deny rules. The launch bundle now
  applies the overlay too, through the same merge as native agent files. `[skills.<name>.tools]`
  uses the same edit, so `allowed` no longer drops a map-form deny or `ask` in the skill's
  `tools:`; `allowed` only grants and makes no allowlist. The staged skill writes
  entries in canonical spelling (`agent`, not `Agent`), and denies in `disallowed-tools:`.
- A scalar `tools: Read, Grep` (Claude's own agent-file spelling) is read as the list
  `[Read, Grep]`; staging splits it before lifting `Task` and `mcp__…` entries.
- A malformed `tool(...)` entry (unclosed or empty parentheses, `*(x)`) is a validation
  error instead of passing through verbatim to the harness. So is a bare `mcp` or `MCP`,
  which names no server: it was an unknown tool that collided with the bundle's `mcp`
  capability.
- `bash` patterns `X:*` normalize to `X *` (`bash(git revert:*)` → `bash(git revert *)`),
  the one spelling OpenCode reads correctly. Other capabilities keep the colon, since it is
  part of a path or host (`read(./secrets:*)`, `web_fetch(domain:*)`).
- `mars agents show --json` / `mars skills show --json` print the tool policy as one `rules`
  list, in the launch bundle's rule shape (`{capability, pattern, action}`).
  `mcp(server)` shows as `mcp(server/*)`. The text view prints one `tool-rules` line.
  **Deprecated:** `tools` and `disallowed-tools` stay for one release, derived from `rules`
  (they cannot carry `ask`, `*` or the capability behind a name); `tools-denied` is folded
  into `disallowed-tools`.
- Tool names in `mars.toml` / `mars.local.toml` `[agents.<name>.tools]` and
  `[skills.<name>.tools]` are checked when the config loads, with the profile grammar: a
  malformed name (`mcp`, `mcp(`, `*(x)`) fails the load instead of reaching the policy. A skill
  overlay leaves a skill with a malformed `tools:` / `disallowed-tools:` entry untouched, so
  sync reports the entry.

### Deprecated
- List-form `tools:`. Still only grants. Warns. Use map form; add `'*': deny` for only
  those tools.

## [0.16.0] - 2026-10-14

### Added
- `--fallback-root` layers missing agents and skills from a secondary Mars
  project for launch bundles and the `agents` / `skills` inspection commands,
  while preserving the primary root as the sole configuration authority.
- Launch bundles and agent / skill inspection JSON expose absolute content
  source paths; layered list entries also identify their `root` or `fallback`
  scope.

### Changed
- `agents show` and `skills show` also match content by its installed file or
  directory stem, not only by the name declared in frontmatter.

## [0.15.0] - 2026-09-28

### Breaking
- `mars models list` is now the curated harness×model display, not the alias
  inventory; `--all` bypasses curation, not a raw catalog switch. The former
  `--include`, `--exclude`, `--providers`, `--no-visibility`, `--catalog`, and
  `--unavailable` flags and project/local `[settings.model_visibility]` are
  removed. Move authored display rules to `mars.curated.toml` or
  `mars.curated.local.toml`. Dependency package consumer settings are ignored
  when reading manifests and do not block sync.
- Meridian P4 migrates `models list --json` to `models aliases --json` and
  `models list --all --json` to `models catalog --json`. Publish Mars first;
  existing Meridian releases remain on their exact older Mars pin. Then update
  Meridian's exact pin and lock to the published package, verify the installed
  binary, and release Meridian. `PATH` overrides of bundled Mars require a
  coordinated upgrade.

### Added
- Split `mars models` into curated harness-model `list`, uncurated `aliases`,
  and raw `catalog` commands. `list --all` includes hidden rows; `--live` adds
  fixed-harness eligibility. JSON includes full Possible provenance and curation.
- Add a non-persisted Possible harness-model projection from the models.dev
  catalog and retained Pi/Cursor/OpenCode listings, including listing provenance.
- Add strict, display-only user/project/local curated TOML rule loading and
  deterministic tier evaluation for the `mars models list` command.

### Changed
- Treat the models.dev cache as indefinite last-known-good data. The 24-hour
  setting is refresh-after: stale usable catalog reads return immediately and
  refresh in a detached, deduplicated worker. Cold and forced refreshes still
  block; offline modes use disk only. Failures retain data and apply backoff;
  catalog JSON exposes stale/background status.
- Coalesce concurrent stale catalog readers at worker launch, not just at the
  network fetch. Recover crashed refresh claims after a bounded lease, reap
  POSIX workers in long-lived callers, and refresh project-less ad-hoc launch caches.
- On Windows, detach stale-catalog workers without inheriting captured output
  handles, so catalog commands return before background network work finishes.
- Bound catalog HTTP work end-to-end below the refresh-claim lease, including
  DNS and redirects. Recheck snapshot revision, cache freshness, and failure cooldown
  under the claim lock so paused readers neither launch after a peer completes
  nor bypass a peer's cooldown.
- Store catalog data, fetch time, and revision in one atomic snapshot; legacy
  generation sidecars are ignored. Centralize detached catalog and probe worker
  launches behind one no-inherited-handles platform API. Keep cache lifecycle
  methods together and test fixtures separate from the production source.
- Surface one top-level diagnostic per retained harness listing whose latest
  refresh failed, even when curation hides every row; distinguish this from a
  cold unavailable listing. Unknown prompting refs now point to alias inventory.
- Canonical `opencode` harness/probe JSON names, cold listing-failure diagnostics,
  exact per-provider-variant live verdicts, and stable nullable live fields in
  list JSON. Static aliases JSON no longer asserts an unavailable harness source.
- Remove `settings.model_visibility` and its old `models list` flags. Project
  and local legacy tables now fail with file-named curation migration examples.
- Preserve failed cold probe errors in command-local observation snapshots.
- Project runnable provider and launch ID together from the selected route;
  use typed harness IDs for Cursor build policy.
- Canonicalize provider-qualified Claude/Codex curation literals to native
  model IDs, preventing phantom declared rows. Precompute literal match context
  for catalog-sized lists; retain probe provenance atomically with outcomes.
- Treat an empty successful Cursor model listing as an empty Possible inventory
  without implying authentication. Normalize native provider labels, exclude
  curated files from flat skill installs, and avoid duplicate scope diagnostics
  or default warnings for uninstalled declarations.
- Honor supported authored harness preferences even when native auth is inconclusive
  or an ungated listing leaves auth unchecked; stop model fallback at that route.
- Treat successful Pi/Cursor credential-gated listings as configured-auth evidence,
  while OpenCode remains unchecked. Failed later listings retain last-good model
  support but lose implied auth until refresh succeeds.
- Derive live model availability and launch IDs from the selected routing assessment
  instead of independently rechecking support. Native launch IDs preserve the
  requested punctuation/case, while probe-backed IDs use the selected slug.
- Treat a cold failed Pi model listing as support-unknown passthrough, not a
  negative model match. Such an unverified route may launch when no better
  candidate exists; `models resolve` now says available listings cannot confirm
  it rather than claiming a model mismatch. Share typed listing evidence across
  routing consumers.
- Include `selected_by_preference` in route decision JSON (report version 3).

## [0.14.4] - 2026-09-23

## [0.14.3] - 2026-09-23

### Added
- `settings.model_visibility.providers` filters `mars models list` to the declared
  providers (exact, case-insensitive, variant-collapsing). Display-only: a hidden
  alias still resolves when named, and a plain model string still passes through.
  Empty and blank entries are ignored, so `providers = []` behaves like unset, and
  aliases that resolve to the `unknown` provider are never shown while the filter
  is active.
- `mars models list --providers` overrides config; `--no-visibility` shows every
  alias regardless of config or flags.

### Changed
- `settings.model_visibility` ignores blank entries in `include`, `exclude`, and
  `providers`, so a blank-only list behaves like unset for all three. Previously a
  blank `include`/`exclude` entry was a literal pattern that matched nothing.

## [0.14.2] - 2026-09-22

### Fixed
- Allow `mars sync --force` to explicitly adopt unowned regular self agent files and skill directories, recording normal `_self` ownership while continuing to reject symlink destinations.

- OpenCode native agents now emit the provider-qualified model route selected by the OpenCode probe instead of a bare canonical model id.
- Native-emission coverage now verifies provider preference, qualified inputs, and unavailable-route fallback.
- Explicit provider-qualified OpenCode model literals now remain on their requested provider when variants share a model id.

## [0.14.1] - 2026-09-17

### Fixed
- Honor alias `provider` when resolving OpenCode/Pi `harness_model`. A pin such as
  `xai` no longer drops its filter and pick OpenCode Zen (`opencode-go/…`) over
  `xai/…`. Broad `openai` pins still prefer `openai-codex` variants.

## [0.14.0] - 2026-09-16

### Added
- Literal launch-model pins bypass aliases and preserve deliberate harness defaults; expose provider constraints for continuation replay.

### Changed
- Launch bundle schema 4 and routing report schema 2 retain target provenance and every attempted model; JSON failures carry structured errors and available selection history.

### Fixed
- Make bundle and alias checks independent of installed developer harnesses and native log line endings.
- Preserve named Pi models and unresolved-alias provider constraints in final executable-model projection.
- Route standalone aliases through harness preferences; preserve base-alias provider constraints on prefix resolution.
- Resolve provider-qualified pinned aliases without deriving provider identity from their preferred harness.
- Treat launch profile/overlay/alias harnesses as preferences; preserve independent CLI pins and remove model-clearing recovery.
- Prefer an eligible backup over unverified primary or earlier backups; retain the first unverified attempt only when no model has an eligible route.
- Preserve unknown native auth as unverified; check auth for harness-default launches and cache observations per command.
- Separate runtime eligibility from model support; prefer eligible routes over unverified support and reject blocked fixed assessments.
- Mark rejected live model routes unavailable and prune them; never advertise unassessed harness paths as runnable.
- Remove unchecked default/linked route fallback and no-binary route fabrication; assess each permitted harness once.
- Treat harness order as preference, trying remaining permitted harnesses through the same evaluator.
- Apply caller harness exclusions before route selection and probes; explicit pins cannot override them.
- Enforce target scope for launches and standalone model commands; preserve empty scope and winning-file provenance.
- Remove unrestricted alias pre-routing and excluded availability paths; fail model resolution when no route is selected.
- Scan all concrete profile model-policy backups regardless of the active settings match; `no-fallback` excludes only its entry.
- Share fallback enumeration with inventory and distinguish literal model IDs from alias labels.

## [0.13.2] - 2026-09-16

### Changed
- Prune test scaffolding, duplicate assertions and forwarding wrappers. Fix weak safety checks; isolate touched CLI fixtures. Keep ownership and recovery regressions.

### Fixed
- Keep native agents present on the first successful retry after an interrupted destination move. Obsolete paths no longer erase surviving ownership.
- Recover new canonical outputs after failed or interrupted sync using durable write intent. Repeated updates and destination moves retain ownership until finalization.
- Preserve corrupt lock evidence through failed repair. Refuse changed outputs, links, malformed recovery records, and frozen recovery; no-op lock mtimes stay unchanged.
- Reserve the recovery journal path, including portable case/dot/space aliases, so custom destinations cannot overwrite or delete recovery evidence.
- Keep flat `.mars-src` resources whose names resemble project output directories; exclusions follow the actual source root.
- Flat self skills exclude native output trees including previously owned custom targets after configuration changes or when configured with absolute/dot-segment paths.
- Document self-sync recovery and occupied-layer discovery, including nested fallback and the non-hidden output limitation.
- Blocked self destinations fail before output writes, including identical bytes and `--force`. Unchanged-content source transitions refresh ownership without losing native output claims.
- Declared packages sync their own agents and skills as Mars-native sources. `.mars-src` wins before staging; dependency renames stay intact. Flat-root skills keep resources without copying generated output trees.

## [0.13.1] - 2026-09-11

### Added
- `[settings] catalog_providers` replaces the models.dev ingest allowlist. `["*"]` keeps every provider.

### Changed
- Default catalog ingest is now `anthropic`, `openai`, `google`, `meta`, `deepseek`, `xai`, `openrouter`. Mistral and Cohere are no longer ingested unless listed.

## [0.13.0] - 2026-07-29

### Added
- Package manifests can declare strict `requires-mars` and
  `requires-meridian` engine version constraints. Sync, upgrade, add, and
  repair enforce them with explicit ignore flags; `mars check` validates their
  syntax, and JSON sync reports describe engine-driven version fallbacks. A
  present but malformed `MERIDIAN_VERSION` fails closed when a package
  declares `requires-meridian`; engine remediation hints are
  direction-neutral.

## [0.12.1] - 2026-07-28

## [0.12.0] - 2026-07-25

### Changed
- **Breaking:** `mars.lock` version 3 distinguishes installed outputs from
  pending-deletion ownership records. Version 2 locks are promoted for one release
  so legacy hook cleanup can run; version 1 locks must be removed and regenerated.
- **Breaking:** `mars unlink` now removes only outputs and config entries recorded
  as owned for that target; handwritten files remain in place, and the target
  directory remains when it is not empty.
- Leave byte-identical native agents, native skill projections, `mars.lock`, and
  `.mars/native-agents.json` untouched during a no-op sync, preserving mtimes
  and avoiding redundant durable writes.
- **Breaking:** remove unused public helpers, wrappers, re-exports, and unread
  fields from the library API.
- `discover_installed` now scans only installed item identity and path instead of
  parsing every installed agent and skill frontmatter document.
- `mars doctor` conflict detection now matches `mars list --status` and `mars resolve`.
- Stop creating the unused `.mars/cache/bases` directory during sync.
- **Breaking:** hooks now author per-target native JSON fragments instead of
  `events`/`matcher`/`[action]`; Mars installs whole hook directories and
  substitutes `${MARS_HOOK_DIR}` with portable path separators. The old schema
  is rejected as an error.
- The v0.11.0 command-path cleanup joins the #130 one-release sweep deletion
  ledger.
- Hook discovery now consistently treats only package-root `hooks/` as the
  hook convention root.
- Same-name hook collisions are scoped per target.

### Added
- Cursor native hook fragments emit flat entries under a Mars-owned version 1
  wrapper with strict validation against its 21 camelCase events.
- OpenCode and Pi hooks place substituted TypeScript file fragments at
  `plugins/mars-<name>.ts` and `extensions/mars-<name>.ts`, respectively.

### Fixed
- Guide consumers to use `upgrade --bump` when removed hook schemas remain
  behind a package version constraint.
- Preserve corrupt `mars.lock` bytes when repair halts on an unreadable legacy
  hook source; the lock is now rebuilt in memory and replaced only after a
  complete repair.
- Let `upgrade`, `override`, and `remove` recover projects whose resolved
  packages still contain the removed hook schema. When legacy sources remain,
  recovery persists only the requested config intent and exits 2 before
  materialization with blocker guidance; `repair` likewise halts without
  writing. A fully readable post-mutation graph converges in the same command.
  Normal sync, including `sync --force`, continues to reject the old schema.
- Apply local overrides to transitive dependencies, allowing a broken
  transitive package to be replaced without first declaring it directly.
- Reject conflicting same-name transitive source declarations even when a
  project override supplies one effective replacement path.
- Preserve installed-content authority for matching skill and hook directories
  when promoting version 2 locks.
- Reject version 2 directory outputs containing symlinks or special entries
  before promotion can grant installed-content authority.
- Repair linked native skill projections when the destination is a symlink,
  a non-directory, or has structural differences such as extra empty directories.
- Describe pending-deletion copy collisions as paths without installed-content
  claims instead of incorrectly calling them untracked or divergent.
- Preflight `mars adopt` before moving user content, and restore the original
  path if the subsequent sync fails.
- Report stale config entries as removed only when removal was confirmed for
  that entry's MCP or hook surface.
- Record exact emitted hook config and remove only structural matches, preserving
  hand edits and reporting them as config divergence.
- Preserve untracked and hand-edited linked-target files; require `--force` to
  adopt collisions.
- Preserve ownership and suppress replacement after a failed removal so a later
  sync retries the removal.
- Treat pending-deletion records as deletion authority only, preserving content
  at a reintroduced path unless `--force` explicitly adopts it.
- Allow OpenCode file hooks to sync without validating an unrelated
  `opencode.json`.
- Make transitive hook precedence use deterministic longest-path depth, avoiding
  hook config churn across identical syncs.
- Reject malformed merge config before writing hook files instead of replacing
  user config.
- Skip MCP discovery for dependency filters that cannot emit MCP config.
- Report removed hook schemas from filtered transitive packages with source
  name and version instead of leaking internal staging paths.

## [0.11.0] - 2026-07-24

### Changed
- **Breaking:** hooks now declare harness-native events in per-target
  `[targets."<target>"]` tables. Migrate `event =` plus `targets = [...]` to
  `events = ["<native event>"]` under each target table.
- Codex `SessionEnd` hooks are rejected because the upstream-documented event
  is non-functional in codex-cli 0.144.4; use `unchecked = true` to override.

### Fixed
- Stop writing fabricated OpenCode `hooks` config. A removal-only sweep remains
  for one release to clean entries written by earlier Mars versions.
- Sweep stale hook bindings before writing native replacements so one sync
  converges upgraded config and lock state.
- Remove path-matched managed hook residue from legacy Codex string bindings
  in `codex_hooks.json` for one release while preserving user-authored commands.
- Prune Codex hook event keys emptied by managed-binding cleanup while
  preserving pre-existing user-authored empty arrays.

## [0.10.6] - 2026-07-24

### Fixed
- Claude Code hooks on `session.end` now compile to the valid `SessionEnd`
  event, so the hooks actually fire when a session ends.

## [0.10.5] - 2026-07-10

### Fixed
- npm publishing stays on npm 11.18.0 until npm 12 restores the missing
  `sigstore` provenance dependency, preventing release jobs from failing before
  the first platform package is published.

## [0.10.4] - 2026-07-10

### Fixed
- Removing a rename rewrite now reinstalls the raw source instead of leaving
  stale rewritten frontmatter on disk.

### Changed
- Restore auto-rename for cross-source naming collisions — both colliders are
  suffixed with `__{source_name}` instead of failing with a hard error.
  Explicit `rename` in mars.toml still takes priority.
- Rename rewrites now run once after unmanaged collision pruning and choose
  dependency candidates in mars.toml declaration order.

### Added
- `config-rename-dangle` warning when a config reference
  (`[settings.meridian.fanout].agents`, `[agents.<name>]` overlays, or
  `[skills.<name>]` overlays) points at an agent or skill name that an
  explicit or collision rename has replaced, so a silently mismatched
  config no longer goes undiagnosed.

## [0.10.3] - 2026-07-06

### Fixed
- Codex hook lowering now writes current `hooks.json` command-hook bindings with native Codex event names.

## [0.10.2] - 2026-06-25

### Fixed
- Inbound lift now rewrites foreign MCP tokens in **map-form** `tools:` keys (e.g. Claude `{ mcp__github__delete_repo: deny }`, Cursor `{ Mcp(github:delete_repo): deny }`). Previously only string/sequence tool values were lifted, so map-form MCP keys leaked foreign wire tokens into canonical `.mars/` unchanged or were reparsed as whole-server refs — silently changing per-tool allow/deny semantics. Non-MCP keys and each entry's allow/deny value are preserved.

## [0.10.1] - 2026-06-25

### Fixed
- OpenCode skills no longer emit a per-skill `model-invocable` dropped-field warning. OpenCode's skill frontmatter has no model-invocation gate, so the axis is structurally unrepresentable; the drop is uniform across every non-model-invocable skill and not actionable by the author. It is now an accepted known target limitation (silent drop) rather than per-item lossiness noise. Genuine OpenCode losses (tool gating, `user-invocable`) still warn.

## [0.10.1-rc.1] - 2026-06-24

### Fixed
- Cursor skill `model-invocable` now maps to native rule modes — `true`/default → Apply Intelligently (`alwaysApply: false` + `description`), explicit `false` → Manual (`alwaysApply: false`, no `description`) — instead of the old `alwaysApply: true` (which forced always-on context) and silent drop on `false`.
- Codex skills with explicit `model-invocable: true` no longer emit a spurious dropped-field warning — Codex is model-invocable by default, so explicit-true loses nothing.
- Lossiness warnings are tiered by behavioral consequence: launch-time/meridian-enforced agent fields (`approval`, `sandbox`, `mode`, `model-policies`, `autocompact`, `fanout`, …) are no longer warned per-agent — they collapse into one summary line, since Meridian applies them at spawn. Genuine target-enforced losses stay loud. `--verbose` restores full per-item detail.
- Inbound lift no longer infers `user-invocable: false` from an OpenCode agent's `mode` (the axes are independent now that `mode` lowers exactly).
- Inbound lift round-trips Cursor Manual skills: an `alwaysApply: false` rule with no `description` restores canonical `model-invocable: false` (and re-emits the Codex `openai.yaml` sibling) instead of erroring.

### Added
- Codex `openai.yaml` sibling (`policy.allow_implicit_invocation: false`) emitted for skills with explicit `model-invocable: false` — closes the Codex skill-invocation gating gap (#116). `LoweredOutput` now carries `siblings` written atomically alongside the primary artifact.
- OpenCode agents emit native `mode: primary|subagent` instead of approximate lossiness.
- `when_to_use` folds into native `description` for Cursor / OpenCode / Codex (which use `description` as the selection hook) instead of being dropped.
- `LossinessMode::Verbose` plus a `--verbose` flag on `sync` / `check` to surface meridian-only/launch-time field detail.

### Changed
- Skill `description` is required only at authored-source validation (MarsNative staging + `mars check`); canonical re-parse tolerates an absent description so lifted Cursor Manual imports stay valid without a fabricated description.
- **Breaking (Cursor output):** Cursor skill `.mdc` frontmatter changes (`alwaysApply`/`description` from the rule-mode + `when_to_use` mapping). Existing Cursor projections are reprojected once on next sync.

## [0.10.0] - 2026-06-24

### Fixed
- Source discovery finds convention `agents/` / `skills/` / `bootstrap/` directories nested below the package root, not only at the top level.
- Duplicate `(kind, name)` discoveries — across convention directories, or a convention item vs a `.claude-plugin` manifest declaration — now raise `DiscoveryCollision` instead of silently keeping one by path order.
- MCP inbound lift: merge `allowed-tools` with `mcpServers` without dropping the allowlist; preserve map-form `tools:` when appending whole-server `mcp(server)` entries.
- Malformed `mcp(...)` tool tokens (e.g. `mcp()`, `mcp(/x)`) are validation errors instead of convention-projected unknown tools — disallowed malformed MCP refs no longer fail open.
- Agent parser: retired top-level `mcp-tools:` / `mcp_tools` emits `RemovedField` diagnostic and staging strips the field from canonical frontmatter (mirrors skills).
- MCP inbound lift: boundary-safe Claude `mcp__` wire parse (no UTF-8 panic on near-prefix tokens); Cursor `Mcp(server:tool)` uses the last `:` as the tool separator so namespaced server ids lift to per-tool `mcp(server/tool)` instead of whole-server; scalar `allowed-tools` / `disallowedTools` strings lift like list entries.
- No-op `mars sync` no longer rewrites linked native skill outputs when projected bytes are already on disk (mtime churn on `.claude/skills/.../SKILL.md` etc.).
- Hook lossiness (`hook-dropped`/`hook-approximate`) now follows the same surface/suppress policy as agent/skill lossiness — hidden on `validate`/`export`/`add` and no longer escalated into a failure by `mars validate --strict`.
- `skill`, `workflow`, and `web` (alias of `web_search`) are recognized tool names — gating them (e.g. `skill(deep-research)`, `Workflow`) no longer emits "not a known tool; passing through verbatim" warnings and projects to native spellings (`Skill(...)`, `Workflow`, `WebSearch`). Recognition only — per-harness enforcement of `disallowed-tools` is unchanged.
- Unknown tools now project via the target harness naming convention instead of passing through verbatim (snake_case custom tools reach Claude/Cursor as PascalCase); MCP wire names (`mcp__…`) are recognized and preserved verbatim without re-casing.

### Added
- Inbound lift of foreign MCP permission tokens to canonical `mcp(server/tool)` on import — Claude `mcp__server__tool` wire refs and Cursor `Mcp(server:tool)` refs in `allowed-tools` / `disallowed-tools` lift without case change; `mcpServers` whole-server entries lift into `tools:` as `mcp(server)`.
- Canonical `mcp(server/tool)` grammar in `tools:` / `disallowed-tools:` — scoped MCP references are parsed and recognized (preserved verbatim, no convention projection or unknown-tool warning); real per-harness emission is a later phase.
- Canonical source staging seam: dependencies resolve through a derived `.mars/staging/` tree with `lift_frontmatter` hook before discovery/hash/apply.
- Per-dialect frontmatter lift tables (Claude/Codex/Cursor/OpenCode) in `staging/lift.rs`; default/inferred Claude lift is idempotent on mars-native packages.
- `when_to_use` on `SkillProfile` with lowering to Claude/Pi and warn-drop on other harnesses.
- `dialect` key on `[dependencies.<dep>]` plus `.opencode`/`.cursor` discovery roots for inbound dialect inference.
- `[skills.<name>]` overlay carriage in config; applied at staging after lift (description, invocability, tool policy).
- Skills `disallowed-tools` canonical denylist.
- Shared `compiler/tool_policy.rs` for agent and skill tool gating (`tools:` list-or-map, `disallowed-tools:`, inline `mcp(...)` grants).

### Changed
- **Breaking:** Source discovery is a single bounded convention walk that finds `agents/` / `skills/` / `bootstrap/` directories (and a root `SKILL.md` fallback) at any depth, grounded to the shallowest package layer (deeper nested containers are ignored). Hidden dot-directories are skipped, so harness output surfaces (`.claude/`, `.codex/`, `.cursor/`, `.opencode/`) are no longer auto-scanned as discovery *sources* — import a foreign hidden layout explicitly via `subpath` + `dialect`. Replaces the previous fixed-top-level scan + container-root heuristic.
- **Breaking:** Removed legacy `mcp-tools:` / `mcp_tools` frontmatter field and `[agents|skills].tools.mcp` overlay key. Author whole-server MCP grants as `mcp(server)` entries in `tools:` (or `tools.allowed` overlays); per-tool grants use `mcp(server/tool)`.
- MCP emission (Phase 4b): `EffectiveToolPolicy` carries structured `mcp_allowed` / `mcp_disallowed` [`McpRef`] values; harness lowering and launch bundles project them via `project_mcp_ref` instead of verbatim `mcp-tools:` strings. Claude agents emit `mcp__…` tokens in `tools:` / `disallowed-tools:` (no `mcp-tools:` field); Claude skills grant MCP into `allowed-tools:` with a lossiness note. Unsupported projections (e.g. Claude `mcp(*/tool)`, Codex/Pi MCP) record lossiness and omit the token.
- Inbound lift: Claude `mcpServers` now appends `mcp(server)` entries to `tools:` instead of lifting to `mcp-tools:`.
- MCP input unification (Phase 2): inline `mcp(...)` entries in `tools:` / `disallowed-tools:` converge on one internal policy model; agent and skill parsers share the same key set.
- Skills use the same canonical tool schema as agents: `tools:` (list or allow/deny map), `disallowed-tools:`, and inline `mcp(...)` MCP grants. Shared parser in `compiler/tool_policy.rs`. Foreign `allowed-tools` lifts to `tools:` at staging.
- Agents honor `user-invocable` (was skills-only).
- Agent `model-invocable` / `user-invocable` a target cannot express now warn (deduped per item×target) instead of silent drop; same for skill tool fields a target cannot carry.
- Lossiness warnings surface only on `mars sync`, `mars upgrade`, `mars init`, and `mars check`; suppressed on validate, export, add, and other sync-pipeline commands.
- `[agents.<name>]` overrides now adjust description, invocation axes, and tool policy (was routing fields only).
- Codex skills: `model-invocable` warn-dropped (Codex reads invocation from sibling policy file, not SKILL.md) instead of emitting ignored `allow_implicit_invocation` frontmatter.
- Authoring foreign flat `allowed-tools`/`disallowed_tools` in a canonical skill now warns (use `tools:`) and the key is stripped from the `.mars/` store instead of leaking into canonical and native output.

## [0.9.0] - 2026-06-22

### Fixed
- Tool policy names now normalize from lowercase, aliases, and PascalCase into Mars snake_case before projecting to each harness native convention.
- `harness-overrides.<harness>` now skips invalid nested values without dropping valid sibling passthrough keys.

## [0.8.12] - 2026-06-21

### Fixed
- `mars agents list` / `mars skills list` now accept their filter flags (`--mode`, `--source`, `--type`, `--model-invocable`). The filters are global, so they work on both the bare form (`mars agents --mode subagent`) and the discoverable subcommand form (`mars agents list --mode subagent`), which previously errored with "unexpected argument".

## [0.8.11] - 2026-06-21

## [0.8.10] - 2026-06-20

### Added
- `mars models prompting <ref>` resolves agent refs before model aliases and shows model prompting guidance, with JSON output for the resolved ref.
- `mars models prompting` accepts `--refresh-models` / `--no-refresh-models` for launch-policy model resolution.

### Changed
- `harness-overrides.<harness>` is now exact target-native passthrough: Mars preserves the matching block in launch-bundle `execution_policy.native_config` without using it to replace top-level Mars fields.

### Fixed
- Mars tool fields now normalize separator-aware aliases like `ask_user` to PascalCase (`AskUser`) before lowering, while preserving unknown tool spellings exactly for the target harness.
- `mars models prompting <agent>` now reports guidance for the launch-resolved runnable model, including overlays, model policies, fallbacks, and model clearing.

## [0.8.9] - 2026-06-19

### Added
- `mars agents list` and `mars skills list` subcommands (aliases for the bare listing commands).

## [0.8.8] - 2026-06-17

### Changed
- Cursor promoted from experimental to first-class launch-bundle target. Removed `is_experimental` flag, `harness_stability` provenance, and user-facing warning. Removed `experimental` field from `HarnessDescriptor`.
- Inventory prompt-file idiom updated from `/tmp/<name>.md` to `$(meridian work path prompts/<name>.md)`.

### Fixed
- Test harness now sanitizes `MERIDIAN_MANAGED` env var, preventing `managed_cmd` output drift when tests run inside a meridian session.

## [0.8.7] - 2026-06-12

### Changed
- Claude target writes hook bindings to `settings.local.json` (gitignored) instead of `settings.json`. Hook commands embed machine-local cache paths that churn on every sync and every machine, so they no longer belong in the committed file. Existing managed hooks in `settings.json` are migrated out on next sync; user-owned hooks are preserved.

## [0.8.6] - 2026-06-12

## [0.8.5] - 2026-06-12

### Changed
- Moved fanout agent list from `[settings.meridian.agent_copy].fanout_agents` to `[settings.meridian.fanout].agents`. Old key parses with a migration warning and is ignored.
- Fanout agents that are native-for-harness now appear in both the Meridian spawn inventory and the native harness agents section.
- Fanout agent list matching is case-insensitive for native emission, consistent with inventory dual-listing.

### Fixed
- `mars build launch-bundle` now surfaces the deprecated `agent_copy.fanout_agents` migration warning in bundle `warnings`.

## [0.8.4] - 2026-06-11

### Added
- `fanout_agents` field in `[settings.meridian.agent_copy]` — selectively enable fanout qualification for listed agents when `include_fanout = false` globally.

## [0.8.3] - 2026-06-07

### Fixed
- Native agent compilation now uses the shared model routing evaluator for native model pinning, resolving auto aliases from `.mars/models-cache.json`, respecting model-policy fallback order, and clearing/skipping target-native model fields when no candidate routes to that harness.

## [0.8.2] - 2026-06-07

### Fixed
- `mars sync` lock rebuild now carries forward existing non-canonical target ownership records while refreshing canonical `.mars` records, instead of relying on a post-build safety-net pass.
- Local package discovery scans only `.mars-src/`, preventing package source `agents/` / `skills/` directories at the project root from being misread as local unmanaged items; `--force` also repairs stale canonical cache files left by the old discovery behavior.

## [0.8.1] - 2026-06-06

### Removed
- `launch_actions` experiment and `mars build launch-bundle --context` / `--transport` flags; launch-bundle schema reverted from v4 to v3 (revival tracked in #101).

### Fixed
- `.mars/native-agents.json` manifest determinism (sorted agent keys via `BTreeMap`) and write ordering (lock persisted before manifest projection).

## [0.8.0] - 2026-06-06
### Changed
- `[settings.agent_copy]` renamed to `[settings.meridian.agent_copy]` (clean break, no shim) — marks selective native copy as meridian-managed-only.
- `mars build launch-bundle --context` / `launch_actions` projection marked EXPERIMENTAL — not consumed by meridian; may be removed.

### Added
- `mars sync` summary now reports native-agent emissions and removals (`emitted N native agents` / `removed N native agents`, with per-line `+/-  <target>/<path> (native agent)`). Previously a managed/SuppressAll sync that pruned native agents printed "already up to date" — the prune was silent. Emissions are diffed against the prior lock so steady-state re-syncs stay quiet; counts also added to `--json`.
- `mars build launch-bundle --context` emits v4 `launch_actions` with subprocess/streaming `kind`, `cwd`, stdin, files, env, and bootstrap/turn protocol shapes for Cursor, Claude, Codex, OpenCode, and Pi.
- `.mars/native-agents.json` manifest after sync/link; launch-bundle inventory splits Meridian spawn agents from harness-native agents.

## [0.7.17] - 2026-06-06

### Fixed
- Harness exhaustion no longer falls through to unlinked `pi`; launch-bundle walks profile model-policy fallbacks instead.

## [0.7.16] - 2026-06-05

### Fixed
- `apply_apply_outcomes_to_lock()` dropped `.claude`/`.cursor`/`.codex` output records on `Updated`/`Installed` actions — `copy_decision()` lost ownership, triggering "not tracked by Mars" warnings every sync.
- `finalize()` dropped non-canonical ownership when native emission failed (I/O, permissions) — carry-forward now preserves old records, respecting explicit removals from reconciliation.

## [0.7.15] - 2026-06-04

### Changed
- Cursor compilation: `sandbox` and `approval` classified as `Approximate` (was `Dropped`). Cursor supports `--sandbox enabled/disabled` and `--force`/`--yolo` CLI flags; runtime projection is in meridian-cli.

### Fixed
- Compilation matrix docs: Cursor sandbox/approval tables and lossiness matrix updated to match code.

## [0.7.14] - 2026-06-02

### Fixed
- Git upgrade hints adapt canonical `github.com/org/repo` identities back to fetchable remotes before `git ls-remote`.

## [0.7.13] - 2026-06-02

### Changed
- `mars sync` upgrade hint now checks locked transitive dependencies, so stale compatible packages pulled through dependency ranges surface before `mars upgrade`.

## [0.7.12] - 2026-05-31

### Added
- `[settings.agent_copy]` — under `MERIDIAN_MANAGED=1` or `agent_emission = "never"`, selectively emit qualifying agents to native harness folders (e.g. `.claude/agents/`) by model→harness binding; `include_fanout` checks profile `model-policies`. Overrides blanket suppression; `agent_emission = "always"` still emits all.

### Changed
- One default harness order (`claude`, `codex`, `pi`, `cursor`, `opencode`) drives provider candidate order and empty-model routing.
- Native agent lifecycle out of `compiler/mod.rs`; one canonical scan; sync + link share post-target lifecycle.
- Native agent compile emits pinned model IDs for model aliases; raw and unpinned aliases still pass through.
- Lock-replay sync skips latest tag lookup unless upgrading or emitting the post-sync upgrade hint.
- `AGENTS.md`: clarify generated `mars.lock` is ignored local state and document `MERIDIAN_TASK_DIR` vs inherited `MERIDIAN_PROJECT_DIR` for nested Meridian commands.

### Fixed
- First-sync native ownership seeds from apply outcomes.
- `mars link` SuppressAll native reconcile scoped to linked harness only.

## [0.7.11] - 2026-05-30

## [0.7.10] - 2026-05-30

## [0.7.9] - 2026-05-30

## [0.7.9-rc.1] - 2026-05-30

## [0.7.8] - 2026-05-29

## [0.7.7] - 2026-05-29

### Fixed
- `mars list` / `mars list --status` / `mars why` / `mars doctor` showed every item N× (once per configured target). Used `canonical_flat_items()` for catalog views, `flat_items_for_target()` for divergence checks.
- Overlay model override (`mars.local.toml`) with incompatible provider now pivots to a compatible harness instead of hard-failing. E.g. profile `harness: codex` + overlay `model: sonnet` → routes to `claude` harness.
- Harness constraint error messages now include actionable fix suggestions.

## [0.7.6] - 2026-05-28

### Changed
- `AutoResolve` model aliases no longer require `provider` when `match` is specified. When provider is omitted, resolution searches across all providers in the models cache.

### Fixed
- Cursor routing: when probe slugs don't contain the model but `provider_constraint` says `cursor`, return `Constrained` evidence instead of hard-rejecting with `no_model_match`. Stale probe cache no longer routes cursor models to Pi.

## [0.7.5] - 2026-05-28

### Fixed
- Launch-bundle fixed-harness routing now soft-fails `no_model_match` only when the harness comes from a higher-precedence source than the selected model (for example CLI harness overriding profile model), clears the model to passthrough routing, and emits a warning instead of failing hard.

## [0.7.4] - 2026-05-27

### Added
- `effort: none` accepted as valid sentinel in agent frontmatter and model-policy overrides — means "no effort level" (same as omitting the field). Previously errored with invalid value.

### Fixed
- Cursor effort resolution now falls back to bare slug for models that have no effort-suffixed variants at all in the probe list (e.g. bare `composer`), instead of erroring with `NoEffortMatch`.

## [0.7.3] - 2026-05-26

### Changed
- Builtin model aliases now act as an empty-project fallback only; any dependency, project, or local model alias suppresses them so package-provided alias sets stay noise-free.
- Added a shared layered config boundary for project + project-local overlays (`user < project < project-local < command`) and switched launch-bundle policy resolution plus `mars models` routing to consume the same effective settings view.
- `mars.local.toml [settings]` now overlays the full settings surface using typed merge semantics (scalar replace, map key replace, array replace) instead of a routing-only subset.
- Config layering helpers moved into `src/config/layering.rs`, with explicit replace-by-key overlay semantics for keyed `[models]` and `[agents]` blocks.
- Runtime config consumers (`build` policy resolution, `mars models`, and `mars doctor`) now reuse a single effective project-config load path per command and share model-alias merge helpers instead of reloading/hand-merging config at multiple call sites.
- Added command-scoped lazy harness capability sessions for Pi/OpenCode/Cursor probe checks, memoized per harness and consumed by `mars models resolve` and launch-bundle routing so candidate evaluation only probes harnesses that are actually assessed.
- `mars models list` is now static by default (alias/catalog metadata only). Use `mars models list --live` for routed harness + availability details.

### Fixed
- `mars models resolve` passthrough success output no longer emits noisy catalog warnings when routing evidence is `confirmed` or `constrained`.
- `mars models list|resolve`, build policy routing, sync cache refresh, and validate compatibility checks now read settings from the merged effective project config (including `mars.local.toml`), and models commands return local-config parse/validation errors instead of silently defaulting.
- `mars sync` and native agent generation now honor `mars.local.toml [models]` overlays, and dependency alias conflict diagnostics are suppressed when a local model alias owns that name.
- `mars sync` now persists dependency alias winners in committed `mars.lock` (`dependency_model_aliases`) and no longer uses `.mars/models-dependencies.json` as alias authority.
- Raw model-id resolution and launch-bundle routing continue to honor `mars.local.toml` `harness_order` overlays while using lazy probe lookups, so local routing precedence remains consistent without eagerly probing unrelated harnesses.
- Cursor effort routing now reports typed failure causes (probe unavailable/empty, missing model prefix, missing effort variant), supports Composer bare-slug fallback when no effort variant exists, and emits precise launch-bundle errors instead of warning-string heuristics.

## [0.7.2] - 2026-05-24

### Fixed
- `resolve_harness_model` no longer prepends `{provider}/{model_id}` from alias `provider` before harness logic; native Codex/Claude receive bare model ids, Pi/OpenCode use probe slugs (fixes `gptmini` → `openai/…` on Codex and Pi).

## [0.7.1] - 2026-05-24

## [0.7.0] - 2026-05-23

### Fixed
- Canonical sync diff uses `.mars` lock outputs, avoiding false local-modified warnings when linked targets store different compiled checksums for the same item path.

## [0.6.6-rc.1] - 2026-05-23

### Changed
- Cursor native agent lowering now emits Cursor-specific markdown: one-line normalized `description`, `skills` passthrough, and policy-field lossiness preserved.
- Removed user-facing `[models.<alias>.native]` model override config.
- Cursor native agent `model` now uses the shared Cursor effort resolver against cached probe slugs (with conservative fallback to original token when no probe/candidate match applies).

## [0.6.5] - 2026-05-23

### Changed
- Launch-bundle auto-routing defaults to `harness_order = ["claude", "pi", "codex", "opencode", "cursor"]` when `settings.harness_order` is unset (explicit empty/invalid still falls through).
- Native harness routing (`claude`, `codex`) compares the requested model id against the cached models.dev catalog (same slug matching as Pi/OpenCode), not only alias/provider affinity.
- `mars models list` and `mars models resolve` now use the same routing evidence assembly as launch-bundle, including cached catalog slugs for native harness matching.
- Cursor probe prefix matching now requires an exact match or hyphen boundary, avoiding ambiguous prefix matches like `gpt-5` matching `gpt-55-*`.
- Bare agent model tokens infer `provider_for_order` from model id prefixes (e.g. `claude-opus-4-6` → `anthropic`).
- Linked-harness fallback walks `harness_order` and skips harnesses already rejected (`pi_incompatible`, `no_model_match`, …) instead of always selecting the first linked target.
- Auto-routing defers `Passthrough` harness selection until later candidates are evaluated, so native catalog matches (e.g. Codex for OpenAI models) win over earlier universal harness passthrough.
- Launch-bundle resolves Cursor `model + effort` into the exact probe slug as `harness_model` and clears `execution_policy.effort` when applied; Claude thinking variants are preferred when multiple slugs match.
- Cursor effort `medium`, `none`, `auto`, and `default` resolve to the unsuffixed base slug when the probe lists it (Cursor’s default tier), instead of requiring a `-medium` suffix.
- `routing.candidate_slugs` is diagnostic-only; consumers should run `harness_model` verbatim.
- `--refresh-models` on `mars models list|resolve`, `mars sync`, and `mars build launch-bundle`: force models.dev catalog refresh and run harness probes synchronously (no background `__refresh-probe` spawn on stale cache).
- `--no-refresh-models` on `mars build launch-bundle` matches models/sync: disk-only catalog and probe `Skip` (stale probe cache still used when present).
- `build launch-bundle` calls `ensure_fresh` for the models.dev catalog (default `Auto`: HTTP only when TTL stale) instead of read-only `load_models_cache`.

## [0.6.4] - 2026-05-23

### Added
- Cursor probe: `cursor agent --list-models` probe backed routing. Cursor changes from `UniversalPassthrough` to `ProbeBacked`; cursor models show `availability: runnable` when probe succeeds.
- Cursor probe cache: TTL cache (`cursor-probe.json`) with stale/miss/hit/unavailable outcomes and background refresh via `mars models __refresh-probe --target cursor`.
- Cursor prefix routing: `candidate_slugs` in launch bundle routing section carries all catalog slugs matching the requested model prefix; supports Python-side effort resolution.
- `classify_cursor` in availability layer: `CursorProbe`, `CursorProbeNegative`, `CursorProbeUnknown` sources in `AvailabilitySource`.
- Graceful degradation: no probe result, probe failure, or empty catalog all fall through to passthrough behavior (same as previous `UniversalPassthrough`).

### Changed
- Cursor harness changes from `HarnessClass::UniversalPassthrough` to `HarnessClass::ProbeBacked` in registry.

## [0.6.3] - 2026-05-23

### Fixed
- Pi probe reads CLI output from stderr when stdout is empty (Pi 0.75+), fixing false `pi_incompatible` and empty `model_slugs` in routing and `mars models list`.
- Pi `--list-models` space-separated tables with extra columns (context, max-out, …) now parse provider/model from the first two columns.

## [0.6.2] - 2026-05-22

## [0.6.1] - 2026-05-22

### Changed
- Launch-bundle model now optional; unset model routes to installed/default harness and leaves harness model empty for harness defaults.
- Default to RC release when no release label present on merged PR (previously skipped release entirely).

### Fixed
- Linked-target sync no longer deletes or overwrites hand-written files when the lock only tracks the same path under `.mars`. Orphan cleanup, Removed handling, and copy paths now require a per-target `OutputRecord`. Pre-existing untracked collisions are preserved with `target-unmanaged-collision`; `mars sync --force` and `mars link --force` adopt them and record ownership (`target-unmanaged-adopted`). Closes #60.
