# Retired keys

Mars 0.34.0 dropped support for the format packages used before [schema v1](schema-v1.md), and with it `mars migrate`. A key an old Mars read and this one does not, is reported once as a `field.retired` warning that links here, and it stays in the file. A target directory it no longer writes (`.cursor`) is a `retired-target` warning on each sync. The warning is a warning because what the key set is lost: a `disallowed-tools` entry no longer denies a tool, a `permission` no longer restricts the Agent. Fix it by hand, using the entry below.

A key that is not listed here, or that was never Mars's, is an ordinary `field.unknown` instead.

A package that was migrated by Mars 0.33 or earlier has none of these keys. To convert one that was not, run `mars migrate` from Mars 0.33.x in the package's repository, then upgrade.

## Package without schema

A `[package]` table with no `schema` is an error: `manifest.schema-missing`. Mars 0.34.0 and later do not read the format that came before schema 1, so nothing in the package is installed. Add `schema = 1` to `[package]`, and read the entries below for every definition that still carries a retired key.

```toml
[package]
name = "my-package"
version = "1.0.0"
schema = 1
requires-mars = ">=0.20.0"
```

`requires-mars = ">=0.20.0"` is the first Mars that reads schema 1, so a consumer on an older Mars keeps the last release it can read. See [`requires-mars`](mars-toml.md#package-optional).

A dependency with no `mars.toml` is not a package of this kind: it is read as the dialect it looks like ([Dialects](mars-toml.md#dialect)).

## Package primary-agent

`primary-agent = "lead"` under `[package]` is deprecated in 0.56.2. It still works and warns
(`field.deprecated`) until a later minor release stops reading it. Move the name to its own table, which has the
shape of `[primary]` in Meridian's `meridian.toml`, and raise `requires-mars`:

```toml
[package]
requires-mars = ">=0.56.2"

[package.primary]
agent = "lead"
```

A package that sets both to different agents is an error, because Mars can't tell which one is meant.

## Package visibility

`[package] visibility` was removed. Delete it. Which models a consumer sees is the consumer's own setting.

## Host namespaces

`harness-overrides.flow` and `harness-overrides.meridian` became `harness-overrides.meridian-flow` and `harness-overrides.meridian-cli`, the full host names. Rename the block. The old block is not read, so what it set is lost until you do.

## Agent deny lists

`disallowed-tools`, `disallowed_tools` and `disallowedTools` became `deny` entries in `tools`. A deny list that is not carried over leaves the tool allowed.

```yaml
# before
disallowed-tools: [Bash]
# after
tools:
  bash: deny
```

A `tools` list (`tools: [read, grep]`) is an error (`tools.list-form`): schema 1 `tools` is a map of capability to `allow`, `load`, `defer`, `deny` or `ask`. To restrict an Agent to a list, write an allowlist: `"*": deny` plus an `allow` per capability.

## Agent MCP tools

`mcp-tools` became `mcp(server)` or `mcp(server/tool)` entries in `tools`:

```yaml
tools:
  mcp(github): allow
```

## Agent underscore spellings

`model_invocable`, `user_invocable`, `network_allow` and `network_deny` became the hyphenated `model-invocable`, `user-invocable`, `network-allow` and `network-deny`. A `network_deny` that is not renamed leaves the hosts it listed reachable.

## Agent host keys

Keys that belonged to one host moved under that host's block in `harness-overrides`:

| Retired | Now |
|---|---|
| `permission: read` or `edit` | `harness-overrides.meridian-flow.permission` |
| `permission: {...}` (a map) | `harness-overrides.opencode.permission` |
| `resident-rearm-budget` | `harness-overrides.meridian-cli.resident-rearm-budget` |
| `meridian-capabilities` | `harness-overrides.meridian-cli.capabilities` |

## Agent fanout

`fanout` is the consumer's. Put the candidates in `[settings.meridian.fanout]` of the project's `mars.toml`.

## Agent autocompact

`autocompact` and `autocompact_pct` moved onto the model alias, in the consumer's `[models.<alias>]`.

## Skill type and when_to_use

`type: principle` became `metadata.type: principle`. `when_to_use` is folded into `description`, after a blank line.

## Skill tool policy

A skill carries no tool policy of Mars's own, so `tools` and `allowed_tools` have no schema 1 meaning: delete them. `allowed-tools`, `disallowed-tools` and `disallowedTools` are Claude's keys: move them under `harness-overrides.claude`. A tool restriction for every harness belongs on the Agent that uses the skill.

## Skill invocation

`disable-model-invocation: true` became `model-invocable: false`. `invocation` and `allow_implicit_invocation` have no replacement; delete them.

## managed_root

`mars init .claude` wrote `[settings] managed_root = ".claude"` before 0.37.0, and Mars 0.37.0 read it as `targets` while no file set `targets`. Mars no longer reads it, so a project that relied on it has no targets, and the project's routing is no longer limited to the harnesses it named. The first sync removes what earlier syncs installed in `.claude/` (copied skills, MCP servers, hook entries), as `mars unlink .claude` would; your own entries stay. `mars link .claude` installs it again. Each file that still has the key warns (`field.retired`) with the `targets` to write if you still want its target. `mars link` and `mars init <target>` remove the key from `mars.toml` when they write `targets`; `mars unlink` leaves it. Replace it with the same directory in `targets`:

```toml
# before
[settings]
managed_root = ".claude"
# after
[settings]
targets = [".claude"]
```

## agent_emission and agent_copy

`[settings] agent_emission` and `[settings.meridian.agent_copy]` chose which harnesses get native agent files. `[settings.native_agents]` replaced both in Mars 0.50.0, and Mars 0.54.0 stopped reading them. A file that still has one syncs with the defaults and warns (`field.retired`) with the line to write, worked out from that file: under Meridian the next sync removes the native agent files the key asked for, and outside Meridian it writes the ones the key held back.

| What the file had | Write under `[settings]` |
|---|---|
| `agent_emission = "auto"` | nothing: delete the key |
| `agent_emission = "always"` | `native_agents = { harnesses = ["claude", "codex"], every_agent = true }`, naming each harness you use. The warning lists the ones `targets` names in that file, so add any you link in another config file (`mars.local.toml`, `~/.mars/config.toml`). If you never run Mars through Meridian, delete the key: every agent is written by default |
| `agent_emission = "never"` | `native_agents = { harnesses = [], every_agent = false }` |
| `[settings.meridian.agent_copy]` with `harnesses = ["claude"]` | `native_agents = { harnesses = ["claude"] }` |
| both `agent_emission = "never"` and `agent_copy` with `harnesses = ["claude"]` | `native_agents = { harnesses = ["claude"], every_agent = false }` |
| both `agent_emission = "always"` and `agent_copy` | the `"always"` line: `agent_copy` was ignored |
| `agent_copy` with no harnesses | nothing: delete the table |

`agent_copy` counted only when Meridian ran Mars. `harnesses` counts in a plain `mars sync` too, so with `harnesses = ["claude"]` nothing is written to `.codex/agents/`. If the two old keys were in different files (`mars.toml` and `mars.local.toml`), each file's warning knows only its own key: write one line for both in the file that should decide, using the table.

```toml
# before
[settings]
agent_emission = "never"
# after
[settings]
native_agents = { harnesses = [], every_agent = false }
```

## Cursor

Mars no longer supports Cursor: `cursor` is not a harness and `.cursor` is not a target. What a project that names it gets:

- `cursor` or `.cursor` in `[settings] targets` is warned about on every sync (`retired-target`) and not synced to. Neither copied skills nor generated files are written there, and the files earlier syncs wrote stay where they are.
- `mars link cursor` fails. `mars unlink .cursor` (or taking `.cursor` out of `targets` and syncing) removes exactly what `mars.lock` records for it: the skills, agents and hook directories Mars copied, the MCP servers it added to `.cursor/mcp.json` and the hook entries it added to `.cursor/hooks.json`. A server or hook entry you wrote, and any other file in `.cursor/`, stays. An entry you edited after Mars wrote it also stays. Both files stay even when Mars's entries were all they held (`.cursor/hooks.json` is left holding `{"version": 1}`, `.cursor/mcp.json` an empty `mcpServers`), because no lock records that Mars created them: delete them by hand.
- `cursor` as `[models.<alias>] harness`, `default_harness` or an entry of `harness_order` is a `field.retired` warning on every sync: naming it has no effect, so delete it. A sync removes what it installed in a `.cursor` that `targets` no longer names, as for any target the config does not name.
- `harness-overrides.cursor` is a retired key (`field.retired`): the block has no effect.
- `variants/cursor/` in a skill is an unknown harness variant, which Mars reports and does not read.
- A hook's `[targets.".cursor"]` table and a `cursor.json` native hook name a target that is not managed, so they are ignored like any target the project does not link.
- A `cursor` entry in `harness_order` or `provider_order` is reported and skipped.
- `harness: cursor` in an Agent profile is a retired value (`field.retired`): the Agent pins no harness. `harness = "cursor"` in a `[models.<alias>]` table is read as no harness, so the alias routes as if it named none, and a `[[show]]` or `[[hide]]` rule in `mars.curated.toml` for harness `cursor` is dropped, because it can match no model.
- `mars models --harness cursor`, `mars build launch-bundle --harness cursor` and `harnesses = ["cursor"]` in `[plugin]` are errors: `cursor` is an unknown harness name.
- `dialect = "cursor"` still reads a package laid out as a Cursor repository (`.cursor/rules/*.mdc`, `.cursor-plugin/`); the keys it rejects are dropped, since no harness reads them.

## `mars resolve`

`mars resolve` is deprecated in 0.39.0 and removed in the next minor release. Until then it works as before and warns on each run (`command.deprecated`).

It set an installed item's recorded hash to what is on disk, to mark a hand edit as resolved. After you pull a teammate's `mars.lock`, it records the edit for your machine only. A sync no longer writes conflict markers, and it replaces an edit `mars resolve` recorded on the next `mars sync`, so recording one keeps nothing. To keep a change to an installed item:

- an overlay: `[agents.<name>]` or `[skills.<name>]` in `mars.toml` ([agents](mars-toml.md#agentsname-overlay), [skills](mars-toml.md#skillsname-overlay));
- an item of your own in `.mars-src/`, which takes the place of the dependency's item of that name;
- or edit the dependency's source, and `mars override` to point at your checkout.

To clear conflict markers a legacy sync left in an installed file, run `mars sync --force` or `mars repair` ([Conflict markers in files](../troubleshooting.md#conflict-markers-in-files)).

## Values that changed

A value of a key Mars reads is checked against the keys it allows, so these are ordinary errors that list the allowed values: `approval: yolo` is now `approval: never`, and `effort: adaptive` and `effort: disabled` are now `effort: auto` and `effort: none`, in a profile and in a model policy's `override`.

## An Agent with no frontmatter

An Agent whose first line is not exactly `---` has no frontmatter, so every field takes its default and it reads as the widest Agent. Schema 1 refuses it (`frontmatter.missing`), in a package and in a project's own `.mars-src/agents`. Put two `---` lines above a body-only Agent's text, or delete the stray line above the fence.

## Tool lists in `[agents.<name>.tools]`

Mars 0.31.0 no longer reads the `allowed`, `disallowed` and `mcp` lists of
`[agents.<name>.tools]` (`allowed` and `disallowed` were deprecated in 0.29.0). A list fails the
load, in that table and in `[settings.tools]` alike, at the line of the list:

```text
error: config error: failed to parse mars.toml: TOML parse error at line 4, column 14
  |
4 | disallowed = ["bash(rm *)"]
  |              ^^^^^^^^^^^^^^
wanted string or table
```

Rewrite each list by hand as rule entries:

- `disallowed = ["k"]` becomes `k = "deny"`.
- `allowed = ["k"]` becomes `k = "allow"`. An entry replaces the same key from the profile and
  from `[settings.tools]`, which a list entry only added beside, so drop the line where a stricter
  rule for `k` exists.
- `mcp = ["server"]` becomes `"mcp(server)" = "allow"`, `"ask"` or `"deny"`, as you want it.

## `mars provide`

`mars provide` was removed in Mars 0.50.0 (deprecated in 0.41.0). A host program that used it to hand Mars its skills, hooks and MCP servers now passes the bundle directory to `mars sync --provided-root HOST@VERSION=DIR` and to lookups (`mars agents`, `mars skills`, `mars build launch-bundle`) as `--provided-root DIR`.

Upgrading a project that previously ran `mars provide` requires no manual cleanup: the next `mars sync` removes any leftover skill copies recorded in `.mars/provided.lock` that are not claimed by `mars.lock`, then deletes `.mars/provided.lock` and `.mars/provided/`. The flags are in [the CLI reference](../cli/commands.md#mars-sync).

## `--fallback-root`

`--fallback-root` on `mars agents`, `mars skills` and `mars build launch-bundle` was removed in Mars 0.50.0 (deprecated in 0.41.0). Install shared agents and skills at the [user level](../cli/user-level.md) (`mars --user add <source>`), which project syncs install and lookups outside a project read automatically.

## `MARS_CONFIG_DIR` and the Mars 0.40 config folder

`MARS_CONFIG_DIR` is read as `MARS_HOME` when that is unset, with a
warning to rename it; when both are set, `MARS_HOME` wins and the warning says to unset the old
one. Mars 0.40 kept `config.toml` and `curated.toml` in the platform config folder
(`$XDG_CONFIG_HOME/mars` or `~/.config/mars` on Linux, `~/Library/Application Support/mars` on
macOS). While `~/.mars` has no copy of a file and the old folder does, Mars reads the old one and
warns to move it; when both exist, `~/.mars` wins and the warning says the old one is ignored.
This holds only for the default folder: with `MARS_HOME` or `MARS_CONFIG_DIR` set, Mars reads
the files from that folder alone. The next minor release reads neither old name.

## Moving a home project

Before the user level, a `~/mars.toml` was how people installed for themselves. Its store is
`~/.mars/`, the folder the user level now uses. Mars no longer opens it by walk-up.

While `~/mars.toml` or `~/mars.lock` exists, home holds that project and `~/.mars` holds its
files, so the user level is not written there: every write with `--user` (`sync`, `add`,
`remove`, `upgrade`, …) fails, and a project's sync installs no user level. Passing `--root ~`
is refused (the 0.41–0.49 `--root ~` unlink window was removed in 0.50.0). Any command that
meets the home project (a walk-up that passes home, `--root ~`, a project sync, `--user doctor`,
a refused write) ends with one `home-project` warning listing the steps still left, after the
command has run; under `--json` it is in `diagnostics`. To move it:

1. Remove any old Mars-installed files from the target directories `~/mars.lock` recorded (such as
   `~/.claude`, `~/.codex`, `~/.opencode`).
2. Delete `~/mars.lock` and the old store's files in `~/.mars/` (all generated; the warning names
   them, and keeps any `config.toml`, `curated.toml`, `mars.toml` and `.mars-src/` you already
   moved in).
3. Move `~/mars.toml` to `~/.mars/mars.toml` and delete its `targets` line (or merge it into the
   `~/.mars/mars.toml` you have). A path dependency written relative to `~` must be rewritten
   relative to `~/.mars`, or as an absolute path.
4. Move `~/.mars-src/`, if you have one, to `~/.mars/.mars-src/`.
5. Run `mars --user sync`.

A file in `~/.mars` that the user `mars.lock` does not record is not the user level's: a user
sync does not delete it, and replaces it only with `mars --user sync --force` (without, it warns
that the path is taken, as in a project); lookups do not serve it, and `mars --user doctor` lists
it. The user level reads no `machine.lock` or `provided.lock` there.

## Older hook and MCP installs

**Using `[hooks]` in a package.**

- Set `requires-mars = ">=0.25.0"` in the package's [`mars.toml`](mars-toml.md). A Mars older
  than 0.25 rejects `[hooks]` and fails the whole sync, not just your hook, and
  `mars check` fails when the requirement is missing or lower, and `mars version` writes it. A path or branch
  dependency has no version to fall back on, so a too-old Mars hard-errors on it.
- A plugin package that moves an `opencode.ts` native hook into `[hooks]` loses its
  hook in the OpenCode plugin tree built by `mars build plugin`; the tree
  reports `plugin-native-hook-dropped`. Keep the `opencode.ts` native hook for
  the plugin tree until the tree can load generated hooks.
- Mars now reads a dependency's `hook.toml` leniently (see
  [Validation by origin](mcp-and-hooks.md#validation-by-origin)): an unknown key or event in a
  dependency warns instead of failing the sync. Your own project's hooks stay
  strict.
- Claude Code before 2.1.295 ignores `onFailure`, and a guard written with
  `onFailure = "block"` then fails open there.
- An OpenCode or Pi target table must name its native hook, as in
  `[targets.".opencode"]` followed by `native-hook = "opencode.ts"`. An empty table
  is now an error in your project's hooks (`hook.native-hook-required`); a
  dependency's hook with one keeps its last good install. Earlier releases read
  an empty table as `opencode.json` and installed that file as a plugin.

**From Mars 0.23 or earlier.** Those releases wrote Claude servers to
`.claude/.mcp.json` and Codex servers to `.codex/codex_mcp.json`, which neither harness
read, and recorded MCP servers and old hooks in `mars.lock` by name, without
`emitted_json`. Mars 0.25 no longer reads them or those files. It never fails the
sync over them: it forgets the records, removes nothing, and warns
(`lock-config-entries-dropped`) once, naming each entry. Delete leftovers by hand:
the entries in those two files, `.codex/codex_hooks.json`, and the `hooks` object in
`.opencode/opencode.json`.

**From Mars 0.11 or earlier.** Those releases wrote a version 2 `mars.lock`, which Mars
0.25 reads for its dependencies only (`lock-v2-dropped`): installed files count as local
content, so the first sync warns about each and `mars sync --force` adopts them,
overwriting any local edits at those paths. Syncing once with any Mars from 0.12 to 0.24
first migrates the lock cleanly.

- `.mcp.json` at the project root is new: a project that does not ignore it sees a
  new untracked file.
- When Mars removes its last entry and the MCP file holds nothing else, Mars deletes
  the file. A file with other content, including only comments, stays.
