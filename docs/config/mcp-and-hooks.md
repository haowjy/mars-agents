# Hooks and MCP servers

Packages and projects ship MCP servers and lifecycle hooks beside their agents and skills, and Mars
writes each one into the file every linked harness reads. This page starts with one hook and one
server synced into four harnesses, then covers each in turn. Everything after the walkthrough is
reference.

## Walkthrough: one hook and one server, four harnesses

Say you want a guard that blocks a dangerous tmux command, and a notes server that needs a secret.
In a project with `.claude`, `.codex`, `.opencode` and `.pi` linked, put them in `.mars-src/` (in a
package they go under `hooks/` and `mcp/` at the package root):

```text
.mars-src/hooks/protect-tmux-server/hook.toml
.mars-src/hooks/protect-tmux-server/run.sh
.mars-src/hooks/protect-tmux-server/context.sh
.mars-src/mcp/notes/mcp.toml
.mars-src/mcp/notes/server.js
```

```toml
# hook.toml: Claude's "hooks" object, written as TOML
[[hooks.PreToolUse]]
matcher = "Bash"

[[hooks.PreToolUse.hooks]]
type = "command"
command = 'bash "${MARS_HOOK_DIR}/run.sh"'
if = "Bash(*tmux*)"           # Claude-only filter
onFailure = "block"           # fail closed on Claude
timeout = 10

[[hooks.SessionStart]]

[[hooks.SessionStart.hooks]]
type = "command"
command = 'bash "${MARS_HOOK_DIR}/context.sh"'
timeout = 10
```

```bash
# run.sh: reads Claude's JSON on stdin; exit 2 blocks, with the reason on stderr
if grep -q kill-server <&0; then echo "no" >&2; exit 2; fi
```

```toml
# mcp.toml: the secret is named, never stored; the harness reads it at runtime
command = "node"
args = ["${MARS_MCP_DIR}/server.js"]   # Mars copies this folder into each target and fills in its path

[env]
NOTES_TOKEN = { from = "env", var = "MY_NOTES_TOKEN" }
```

```console
$ mars sync
  warning: `.codex/hooks.json` has 2 new or moved hook handler(s) (PreToolUse[0][0], SessionStart[0][0]); open Codex and run `/hooks` to review and trust them. Codex skips them until then
  warning: hook `protect-tmux-server`: `.opencode` does not run `SessionStart`: OpenCode has no per-session start hook (a plugin's setup runs once per project)
  warning: MCP server `notes`: Codex forwards `MY_NOTES_TOKEN` by name and cannot set it as `NOTES_TOKEN`; `NOTES_TOKEN` is not set for the server.
  + hooks/claude/protect-tmux-server (hook)
  + hooks/codex/protect-tmux-server (hook)
  + hooks/opencode/protect-tmux-server (hook)
  + hooks/pi/protect-tmux-server (hook)
  ~ .claude/settings.local.json (generated hook file)
  ~ .codex/hooks.json (generated hook file)
  ~ .opencode/plugins/mars-protect-tmux-server.hooks.ts (generated hook file)
  ~ .pi/extensions/mars-protect-tmux-server.hooks.ts (generated hook file)
  ~ .mcp.json (MCP servers, .claude)
  ~ .codex/config.toml (MCP servers, .codex)
  ~ .opencode/opencode.json (MCP servers, .opencode)
  ~ .pi/mcp.json (MCP servers, .pi)
```

Write it once because each harness has its own hook format and MCP file, and Mars renders the one
definition for all of them. The server landed as `env.NOTES_TOKEN = "${MY_NOTES_TOKEN}"` in
`.mcp.json` (Claude and Pi), `environment.NOTES_TOKEN = "{env:MY_NOTES_TOKEN}"` in
`.opencode/opencode.json`, and an entry in `.codex/config.toml`. The three warnings are the lesson
of the run:

- Codex runs a project's `hooks.json` only after you trust it once with `/hooks`.
- OpenCode has no session-start event, so that part of the hook is skipped there; the rest installs.
- Codex forwards an environment variable by name, so it can't map `MY_NOTES_TOKEN` to
  `NOTES_TOKEN`. Name the variable the same as the key (`NOTES_TOKEN = { from = "env", var =
  "NOTES_TOKEN" }`) and Codex gets it.

Claude's `.claude/settings.local.json` holds the hook as written, with `${MARS_HOOK_DIR}`
replaced by the installed copy:

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "bash \"/work/project/.claude/hooks/protect-tmux-server/run.sh\"",
            "if": "Bash(*tmux*)",
            "onFailure": "block",
            "timeout": 10
          }
        ]
      }
    ],
    "SessionStart": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "bash \"/work/project/.claude/hooks/protect-tmux-server/context.sh\"",
            "timeout": 10
          }
        ]
      }
    ]
  }
}
```

Codex's `.codex/hooks.json` gets the same two events with `.codex` paths. Codex
ignores `if` and `onFailure`, so the script must do that filtering itself, and
the trust warning above stays until you open `/hooks` in Codex once.

OpenCode and Pi get generated TypeScript instead of entries:
`.opencode/plugins/mars-protect-tmux-server.hooks.ts` and
`.pi/extensions/mars-protect-tmux-server.hooks.ts`. OpenCode has no
per-session-start event, so its file carries `PreToolUse` only; the warning
says so.

Each target also gets its own copy of the hook directory, which is why the
commands point at `.claude/hooks/protect-tmux-server/run.sh`,
`.codex/hooks/protect-tmux-server/run.sh` and so on. Edit the package and sync
again to update all of them.

---

*Everything below is reference: where each harness reads servers, every `mcp.toml` and `hook.toml` key, and the warnings sync prints.*

## Where servers are written

Each target gets its servers in the file its harness reads, relative to the
project root:

| Target | File | Section | Env reference |
|---|---|---|---|
| `.claude` | `.mcp.json` | `mcpServers` | `${VAR}` |
| `.codex` | `.codex/config.toml` | `[mcp_servers.<name>]` | `env_vars = ["VAR"]` |
| `.opencode` | `.opencode/opencode.json` | `mcp` | `{env:VAR}` |
| `.pi` | `.pi/mcp.json` | `mcpServers` | `${VAR}` |
| `.agy` | `.agy/mcp_config.json` | `mcpServers` | inherited (see [Antigravity](#antigravity-agy)) |

Mars edits these files in place. Other keys, other servers, and (in
`.codex/config.toml`) comments and key order survive. Stdio servers are written as
`{ "command", "args", "env" }`; OpenCode as
`{ "type": "local", "command": [...], "environment": {...} }`. Remote servers are
covered under [Remote servers](#remote-servers).

**Codex** forwards an environment variable to the server by name, so
`env_vars = ["VAR"]` covers an `env` entry whose key equals its variable. A
renamed reference (`KEY = { var = "OTHER" }`) cannot be written; sync leaves that
variable out, so the server does not get it, and warns (`mcp-lossy`) whoever wrote the
server. The text names the reader's own step: the author names the key as the variable, and the
installer sets `KEY` in the environment Codex runs in. It prints on the sync that writes the
entry, not on a sync that leaves it as it was; `--verbose` prints it every time.

**Approval and trust are the user's.** Mars writes the entry but does not
grant trust: Claude lists project `.mcp.json` servers as pending until you
approve them, and Codex and Pi read a project's MCP config only for projects you
have trusted.

**OpenCode** keeps the `mcp.<name>` form. OpenCode 2 documents `mcp.servers.<name>`
as its native shape and says the 1.x form "remains supported", while OpenCode 1
reads only `mcp.<name>`, so the older form works on both.

### Ownership

An entry is Mars's only while its content still equals what Mars last wrote
(`.mars/machine.lock` records it as `emitted_json`):

- A server the lock does not own with the same name as a package server is
  **kept**, with an `mcp-unmanaged-collision` warning. `mars sync --force` adopts it.
  An entry identical to what Mars would write is adopted without a warning, and
  `mars remove` deletes it.
- An entry Mars wrote and you then edited is kept with `mcp-divergent`; `--force`
  overwrites it.
- Removing a package (or a server) deletes only entries that still equal what
  Mars wrote; an edited one stays, with a warning.

When that leaves the file empty, Mars deletes the file only if it created it.
A file that was there before Mars wrote to it stays, in its empty form, even
if it was empty to begin with: a committed `.mcp.json` holding `{}` is still
`{}` after `mars add` and `mars remove`. The same rule holds for every config
file Mars edits in place: `.codex/config.toml`, `.opencode/opencode.json`,
`.pi/mcp.json`, the hook files and `agy`'s plugin files.
`.mars/machine.lock` records each file Mars created (`created_files`). A file
it doesn't list counts as yours and is never deleted:

- one you delete and make again, which then holds none of Mars's entries;
- one Mars created before this record existed;
- one on a machine whose `machine.lock` was lost or rewritten by an older Mars.

Delete such a file by hand if you don't want it.

Before `--force` replaces an entry, Mars saves the whole file in
[`.mars/conflicts/`](../internals/conflicts.md#saved-copies).

### Entries left by another machine

This applies to a project that [commits its tool configs](../README.md#committing-tool-configs).
Suppose a teammate committed `.codex/hooks.json` before the project set
`min_mars_version = "0.57.0"`. The file can then still hold a hook that runs
`/home/ana/project/.codex/hooks/audit/run.sh`, and nothing says whether Mars or Ana wrote it. Mars
leaves it alone, warns once (`config-entry-leftover`) and doesn't add its own `audit` beside it, so
the hook can't run twice.

- If it is an old Mars entry, run `mars sync --force`. Mars saves the file, then replaces the entry.
- If Mars installs no `audit` here any more, `--force` leaves the entry too. Delete it by hand if
  nobody needs it.

The same warning names an entry whose folder isn't in your project at all. A teammate committed a
hook or server from their own [user level](../cli/user-level.md) or host program, and on your machine
it fails: the server doesn't start, and the hook can block every tool call. Delete the entry, and ask
them to leave it out of the commit.

### Upgrading

Set `requires-mars = ">=0.25.0"` in a package that uses `[hooks]`: a Mars older than 0.25 rejects
`[hooks]` and fails the whole sync, and `mars check` fails when the requirement is missing or lower
(`mars version` writes it). An OpenCode or Pi target table must name its native hook
(`[targets.".opencode"]` with `native-hook = "opencode.ts"`); an empty one is an error in your
project's hooks (`hook.native-hook-required`). Older installs and what to delete are in
[Retired and deprecated](retired-keys.md#older-hook-and-mcp-installs).

## Tool-policy MCP references vs server definitions

Two lanes work together but serve different purposes:

| Lane | Authoring | What it does |
|---|---|---|
| **Server definitions** | `mcp/<name>/mcp.toml` in a package | Registers how to launch an MCP server in the harness's MCP config |
| **Tool-policy refs** | `tools: {mcp(server/tool): allow}` on agents | Grants or denies MCP tool access in the agent's tool policy |

Whole-server **enablement** on Codex is governed by the server-definition lane (and
`mcp_servers.enabled_tools` in harness config), not by per-tool entries in `tools:`.
Per-tool `mcp(server/tool)` grants in frontmatter still record lossiness on Codex because
MCP gating there is server-config based, not a tool-list form.

Claude agents emit projected `mcp__…` tokens in the native `tools:` allowlist and
`disallowedTools:` list; skills carry no tool policy in schema v1. Non-Claude native agent
files do not emit tool lists today. Launchers gate MCP tools from launch-bundle `tools.rules`;
its flat `tools.mcp` list contains permission names only, never the server definitions
installed by this sync lane.

## Declaring MCP Servers in a Package

Place one directory per server under `mcp/` at the package root:

```
my-package/
  mcp/
    context7/
      mcp.toml
    memory-bank/
      mcp.toml
```

Each `mcp.toml` specifies the server:

```toml
# mcp/context7/mcp.toml
command = "npx"
args    = ["-y", "@upstash/context7-mcp@latest"]

# Optional: restrict to specific targets (default: all targets)
targets = [".claude", ".codex"]

# Optional: control propagation to transitive consumers
# "local" (default) = only direct consumers get this server
# "exported" = propagates to transitive consumers too
visibility = "local"
```

**Env references** — if the server needs secrets, declare them symbolically.
Mars never resolves the values; harnesses substitute them at runtime:

```toml
command = "node"
args    = ["server.js"]

[env]
API_KEY   = { from = "env", var = "MY_API_KEY" }
API_TOKEN = { from = "env", var = "MY_API_TOKEN" }
```

The `from = "env"` field is the only supported kind (V0). When the named variable
isn't set in the shell that ran Mars, sync notes it as `mcp-env-missing`, an `info`
(printed with `--verbose`, `mars validate` and `mars check`), and goes on: the shell
that starts the harness may be another one, and a secret is often set only there.

**Name override** — by default the server name matches the directory name. To
use a different name:

```toml
# Directory is "my-dir", but server is registered as "custom-name"
name    = "custom-name"
command = "node"
```

**Dependency filters** — picking items from a dependency (`agents`, `skills`,
`only_skills`, `only_agents`) narrows its agents, skills and hooks, never its
MCP servers: every server a dependency makes visible to you is registered
(all of a direct dependency's servers, and only the `exported` ones of a
transitive dependency). To leave one out, write its path in the package,
`mcp/<directory>`, in `exclude`:

```toml
[dependencies.acme-agents]
url = "https://github.com/acme/agents"
exclude = ["mcp/context7"]
```

The bare name `context7` drops an agent, skill or hook called that, never a
server. If the package has only a server called that, `mars sync` warns that the
entry excludes nothing and gives the path to write.

The next `mars sync` removes the server from every target. If another package
ships a server of the same name, that one is registered instead. `exclude` can't
be combined with `agents`, `skills`, `only_skills` or `only_agents`, so an entry
that picks items gets all of the servers. A dependency that is itself a package
can exclude a server from one of its own dependencies; you still get that server
if you, or another package, take it without excluding it.

### Make a tool visible up front in Antigravity

By default, `agy` exposes MCP tools through `call_mcp_tool`. If the agent should see a tool
directly, list its raw tool name in `eager_tools`, not agy's prefixed `mcp_<server>_<tool>` form.
For example:

```toml
# mcp/context7/mcp.toml
command = "npx"
args = ["-y", "@upstash/context7-mcp@latest"]
eager_tools = ["query-docs"]
```

With `.agy` linked (`mars link agy`), run `mars sync` to set `tools.query-docs.eager` to `true`
on the server in `.agy/mcp_config.json`. A misspelled name has no effect. Other tools still load
on demand. This setting changes how tools are presented, not whether the agent is allowed to
call them. Claude, Codex, OpenCode and Pi ignore it without a warning. See
[Configure eager tools](https://antigravity.google/docs/mcp?tab=cli#configure-eager-tools).

### Remote servers

A server with `url` instead of `command` is a remote server over Streamable HTTP.
Set exactly one of the two; both or neither is a parse error naming the file.

```toml
# mcp/cloudflare/mcp.toml
url = "https://mcp.cloudflare.com/mcp"

# Optional headers: a literal, or a value read from the environment.
# `prefix` (optional, literal) is written before the variable's value.
# A literal containing `${…}` or `{env:…}` is written as-is; Claude, Pi and OpenCode
# expand it at runtime, Codex does not.
headers = { "X-Region" = "us", Authorization = { from = "env", var = "DOCS_TOKEN", prefix = "Bearer " } }
```

`args` and `env` belong to `command` servers and `headers` to `url` servers; the
wrong one is ignored with an `mcp-ignored-field` warning. `${MARS_MCP_DIR}` is for `command` servers only: anywhere in a
remote server's `url` or headers (including a `prefix`) it is a parse error, because a remote server has no
directory and the token would reach the harness unreplaced. Header env refs get
the same `mcp-env-missing` check as `env`.

| Target | Remote entry | Env header |
|---|---|---|
| `.claude` | `{"type": "http", "url", "headers"}` | `prefix${VAR}` |
| `.opencode` | `{"type": "remote", "url", "headers"}` | `prefix{env:VAR}` |
| `.pi` | `{"type": "http", "url", "headers"}` | `prefix${VAR}` |
| `.agy` | `{"url", "headers"}`, literal headers only; not described by `agy`'s docs and not run | none |
| `.codex` | `url`, `http_headers`, `env_http_headers`, `bearer_token_env_var` | see below |

**Codex** reads a header from the environment whole (`env_http_headers`, no
prefix). The one prefixed form it has is `bearer_token_env_var`, which Mars writes
for `Authorization` with `prefix = "Bearer "`. Any other header with a prefix has
no Codex spelling: sync warns (`mcp-lossy`) and leaves that header out.

There is no SSE: Codex lists `type = "sse"` as Streamable HTTP, Pi rejects it,
OpenCode has no SSE transport and Claude deprecates it, so `mcp.toml` cannot ask
for it. **OAuth is the harness's**: Mars writes nothing for it, and each harness
starts its own flow the first time a server asks (Claude and Codex also need the
user to approve or log in, as for any project server).

### Importing a Claude plugin's MCP servers

A Claude plugin's servers install like any other: Mars translates the plugin's `.mcp.json`
(with or without the `mcpServers` wrapper) and `plugin.json` `mcpServers` (an inline map, a
path to a JSON file inside the plugin, or a list of those; a `plugin.json` server replaces a
`.mcp.json` server of the same name; manifest entries apply in array order) into
`mcp/<name>/mcp.toml` with `visibility = "local"`. Only a Claude plugin (one with
`.claude-plugin/plugin.json`) is imported: a bare skill tree's `.mcp.json` is usually its
contributors' own, so it is left out with one `import.mcp-not-imported` warning.

| Claude | Imported as |
|---|---|
| `command`, `args` | the same, stdio |
| `env` value exactly `${VAR}`, or a name in `env_vars` (a Mars-built plugin's same-name references) | an env reference to `VAR` |
| `type` `http` or `streamable-http`, literal `url` | a remote server |
| header that is literal, exactly `${VAR}`, or `<text>${VAR}` | a literal header, or an env header with that `prefix` |

A server Mars cannot represent is left out whole, with one warning per offending field, rather than
imported to connect differently from what the plugin declares:

| Warning | Cause |
|---|---|
| `mcp.transport-unsupported` | `sse`, `ws`, `sdk` (or any other `type`) |
| `mcp.url-without-type` | a `url` with no `type`, which Claude treats as invalid |
| `mcp.field-unsupported` | `headersHelper`, `oauth` |
| `mcp.plugin-variable` | `${CLAUDE_PLUGIN_ROOT}`, `${CLAUDE_PLUGIN_DATA}`, `${CLAUDE_PROJECT_DIR}`, `${user_config.*}` |
| `mcp.credential-blocked` | a header that sends an environment variable Claude does not send to a remote server: its cloud, registry and CI credentials, and their prefix families (Anthropic, Claude Code, AWS, Azure, Google, Vault, OpenTelemetry), matched case-insensitively. Mars refuses a superset of Claude's set, so the server would otherwise connect differently |
| `mcp.default-value` | `${VAR:-default}` |
| `mcp.interpolation-unsupported` | any other `${...}`, such as one inside `command` or `url` |
| `mcp.literal-env` | an `env` value that is not `${VAR}` |
| `mcp.name-invalid` | a name that cannot be a directory: letters, digits, `-`, `_` and `.`, starting with a letter or digit. Sync reports the same code for a server that installs its own directory (`${MARS_MCP_DIR}`) under another name |
| `mcp.invalid-server` | a malformed server |

`mcp.no-servers` marks a valid JSON file with no map of servers; `mcp.manifest-entry-unsupported` skips a `plugin.json` entry that is a `.mcpb` bundle, a URL or
a missing file, and a marketplace entry's own `mcpServers`; `mcp.field-dropped` notes a field
that does not affect how the server connects (`timeout`), and the server still imports. If the
plugin also ships an `mcp/<name>/` directory, its `mcp.toml` is used and the Claude declaration is left
out (`mcp.shadowed-by-authored`). Servers declared in an agent's frontmatter `mcpServers` are
not imported; only their names carry over (`agent.mcp-not-converted`).

### Server files (`${MARS_MCP_DIR}`)

An MCP server directory may ship the program it launches, not just `mcp.toml`:

```
mcp/echo/
  mcp.toml
  server.js
```

Name those files with `${MARS_MCP_DIR}` instead of an absolute path:

```toml
command = "node"
args    = ["${MARS_MCP_DIR}/server.js"]
```

`mars sync` installs the whole `mcp/<name>/` directory inside each target
that takes MCP servers (`.claude/mcp/echo/`, `.codex/mcp/echo/`, `.pi/mcp/echo/`,
and so on) and replaces the token in `command` and `args` with that directory's
absolute path (`/home/you/project/.claude/mcp/echo`), which works from any
subdirectory or git worktree on the machine. In a project with
`min_mars_version = "0.57.0"` the entry is instead the same on every machine: it starts the server
through `sh`, which looks for the directory from the folder the harness runs in, and your command
and arguments follow unchanged. For Pi, which reads the config only in the folder it starts in, the
path is relative (`.pi/mcp/echo`), so a git worktree needs its own `mars sync`. A target that takes no MCP servers
(`.agents`) receives no directory. The server registered under a `name` override installs
under the registered name. Executable bits are preserved. Removing the server
from the package prunes the installed directories on the next sync.

Only a server that names the token gets a directory; one whose `command` and
`args` never mention `${MARS_MCP_DIR}` registers exactly as it did before and
copies nothing. Because the registered name becomes one directory under each
target, a token-using server's name must be a single path component: a name
like `github/copilot` is skipped with a warning. A token-free server may use
any name.

Below that floor a token server's entry holds a machine path, and so does a hook's command, so don't
commit the generated target folders or `.mcp.json`; see
[what to commit](../README.md#what-each-file-is-and-what-to-commit).

If something Mars does not own already occupies an installed path, sync warns,
leaves that content untouched, and withholds the target's config entry so
nothing points at files Mars did not install. `mars sync --force` overwrites
instead. A directory Mars installed but which was edited afterwards is kept
with a `target-divergent` warning and also withholds the entry until
`mars sync --force` or `mars repair` resets it. A file of yours in it that its `.gitignore` rules
cover is not an edit: [an update keeps it, and a removal saves it
first](../internals/conflicts.md#warning).

`mars build plugin` copies a token-using server's `mcp/<name>/` into each
generated tree and maps the token to the tree's own root:
`${CLAUDE_PLUGIN_ROOT}/mcp/<name>` for the shared Claude/Codex/Grok tree,
and a runtime-resolved path under
the OpenCode package for OpenCode. An entry without the token is unchanged and
ships no directory.

The token applies to `command` and `args`. `env` values remain symbolic
`{ from = "env", var = "…" }` references; Mars never resolves their values.

## Declaring Hooks in a Package

Write a hook once, in the shape Claude Code uses for `"hooks"` in
`settings.json`, expressed as TOML. Mars installs it natively in Claude Code,
Codex, OpenCode and Pi, and translated for Antigravity. A hook directory holds `hook.toml` and the script it
runs:

```
my-package/hooks/protect-tmux-server/
  hook.toml
  run.sh
  context.sh
```

This is not the `hooks` key in an Agent's or skill's frontmatter. That key is Claude's own
setting for one agent or skill: Mars carries it unchanged in `harness-overrides.claude`, only
`.claude/` output has it, and it never reads it. A `hook.toml` is package content: Mars
validates it, renders it for each target, and records it in `.mars/machine.lock`.

```toml
# hooks/protect-tmux-server/hook.toml
visibility = "exported"       # dependencies must export hooks
order = 0                     # deterministic merge tiebreaker; default 0
skip-targets = []             # optional; targets that get no generated hooks

[[hooks.PreToolUse]]
matcher = "Bash"

[[hooks.PreToolUse.hooks]]
type = "command"
command = 'bash "${MARS_HOOK_DIR}/run.sh"'
if = "Bash(*tmux*)"           # Claude-only filter; see below
onFailure = "block"           # fail closed on Claude; see below
timeout = 10

[[hooks.SessionStart]]

[[hooks.SessionStart.hooks]]
type = "command"
command = 'bash "${MARS_HOOK_DIR}/context.sh"'
timeout = 10
```

```bash
# hooks/protect-tmux-server/run.sh: reads Claude's JSON on stdin
if grep -q 'kill-server' <&0; then
  echo "tmux kill-server would kill every session on this machine" >&2
  exit 2                      # exit 2 = block, with the reason on stderr
fi
```

`[hooks]` is Claude's `"hooks"` object. Each `[[hooks.<Event>]]` is one matcher
group; each `[[hooks.<Event>.hooks]]` is one handler in it. Event and field
names are Claude's, camelCase included (`onFailure`, `statusMessage`). A Claude
hooks JSON converts to this TOML and back mechanically. The one exception is
JSON `null`, which TOML cannot hold: drop it.

A hook needs `[hooks]`, a [target table](#native-hooks), or both. Mars
copies the whole directory to `<target>/hooks/<name>/` for each target that
receives the hook, so the scripts sit beside the generated entry.

**Events.** The event set is Claude's. An event Mars does not know is an error
in your own project's hooks. A hook may set `unchecked = true` at the top level
to let unknown events through to Claude only; the other targets report them
skipped. A dependency's unknown events are skipped with a warning (see
[Validation by origin](#validation-by-origin)).

**Handlers.** Mars knows `type`, `command`, `timeout`, `if`, `onFailure`,
`statusMessage` and `async`, and passes any other handler or matcher-group field
to Claude. The other targets get only what their parser accepts. A handler whose
`type` a target cannot run is left out on that target and reported: Codex runs
`command` and `mcp_tool`; OpenCode and Pi run `command` only.

Two handler fields are range-checked once, for every target: `timeout` is a
number of seconds above 0 and at most 2147483, and `onFailure` is `block` or
`continue`. A hook with a handler outside these rules fails as a whole
(`hook.handler`); [Validation by origin](#validation-by-origin) says what that
does for your project's hooks and for a dependency's.

### Which harness gets what

"Seen" means the row was observed working on that version. "Docs" means read
from the harness's documentation or source, not run. Versions: Claude Code
2.1.312, Codex 0.164.0, OpenCode 2.2.0, Pi 1.4.0.

| Event | Claude Code | Codex | OpenCode | Pi |
|---|---|---|---|---|
| `PreToolUse` | seen | seen | seen (`execute.before`) | seen (`tool_call`) |
| `PostToolUse` | docs | docs | seen (`execute.after`) | seen (`tool_result`) |
| `PostToolUseFailure` | docs | not rendered: Codex fires `PostToolUse` instead | partial: a shell that exits non-zero reports success, so the hook runs for tool errors only | seen, including a failing shell |
| `UserPromptSubmit` | docs | docs | seen; a block shows a generic error, not your reason | seen; a block is silent in print mode |
| `SessionStart` | docs | docs | skipped: no per-session hook | seen; `startup`, `resume`, and `new` (reported to your script as `clear`) |
| `Stop` | docs | docs | skipped | seen (keep going) |
| `PreCompact` | docs | docs | runs, its answer ignored (seen); a group with a matcher is skipped | seen (block cancels) |
| `PostCompact` | docs | docs | skipped | seen |
| `SessionEnd` | docs | seen | skipped | seen |
| `PermissionRequest` | docs | docs | seen, but only when the permission is `ask` (see below) | skipped: no permission system |
| `SubagentStart`, `SubagentStop` | docs | docs | skipped | skipped |
| `Notification` and the other Claude events | docs | skipped | skipped | skipped |

OpenCode's `PermissionRequest` hook runs only when the permission is `ask`, as
Claude shows the hook only before a dialog. Set `permission: {shell: "ask"}` in
`opencode.json` to see it; under `--auto` or an `allow` rule OpenCode never asks,
so the hook does not run. Pi reports `new` to your script as `clear`; its `reload`
and `fork` reasons pass through unchanged and match no Claude `source`. Pi can emit
`session_start` twice when a session is replaced; Mars runs your script once per
session id. An OpenCode `PreCompact` event carries no `trigger`, so a group with a
real matcher cannot be tested and is left out.

A target that cannot render an event reports `hook-event-skipped` at sync.
Codex leaves out a matcher group whose
matcher its regex engine cannot compile, such as one with look-around
(`(?!…)`), and reports it; Claude's JavaScript regex accepts those.

On OpenCode and Pi the matcher tests the tool name in Claude's spelling. Mars
translates the native names and inputs:

| Claude | OpenCode 2.2.0 | Pi 1.4.0 | Input your script sees |
|---|---|---|---|
| `Bash` | `shell` | `bash` | `tool_input.command` |
| `Read` | `read` | `read` | `tool_input.file_path` (absolute) |
| `Write` | `write` | `write` | `file_path`, `content` |
| `Edit` | `edit` | `edit` | `file_path`, `old_string`, `new_string` |
| `Edit` | `patch` | — | `command` (the patch text, no `file_path`) |

Other tools keep their native name, so a `*` matcher still sees them. Pi's
`powershell` tool is not mapped. On Codex, `apply_patch` is reported as
`Write`/`Edit`, and `tool_input.command` holds the patch text, not a
`file_path` (Codex 0.164.0); OpenCode's `patch` tool arrives the same way, as
`Edit`. An `Edit|Write` hook on Codex or OpenCode must parse the patch.

### What a script may answer

A script reads Claude's JSON on stdin: `hook_event_name`, `session_id`, `cwd`
and the event's own fields (`tool_name`, `tool_input`, `prompt`, `source`,
`stop_hook_active`). Exit 0 with no output means no decision. Exit 2 with a
reason on stderr is the event's blocking answer.

Anything printed as JSON on stdout (with exit 0) must use only these fields,
which every target understands:

| Event | Portable answers |
|---|---|
| `PreToolUse` | exit 2, or `hookSpecificOutput.permissionDecision: "deny"` with `permissionDecisionReason` |
| `PostToolUse`, `PostToolUseFailure` | `hookSpecificOutput.additionalContext` |
| `UserPromptSubmit` | exit 2, or `decision: "block"` with `reason`; `hookSpecificOutput.additionalContext` |
| `SessionStart` | `hookSpecificOutput.additionalContext` |
| `Stop` | exit 2, or `decision: "block"` with `reason` (keep going) |
| `PreCompact` | exit 2 (block) |
| `PermissionRequest` | `hookSpecificOutput.decision.behavior: "allow"` or `"deny"` with `message` |
| `SessionEnd`, `PostCompact`, others | none; the hook runs only |

Stay inside this table. Codex parses every answer strictly: one field it does
not know (`sessionTitle`, `updatedToolOutput`, `additionalContext` on `Stop`)
makes it drop the whole answer and run the action (Codex 0.164.0). Mars cannot
check what a script prints at runtime. Answers outside the table work on Claude,
and on Codex where Codex has them, but Mars does not translate them for OpenCode
and Pi.

### `if`, `onFailure`, and failing open

`if` is a best-effort filter in Claude's permission-rule syntax
(`Bash(git *)`). Claude applies it to tool events only; on any other event,
Claude never runs a handler that has `if`, and `mars check` warns. Codex ignores
`if` and runs the script on every `matcher` match, so the script must decide for
itself. OpenCode and Pi leave out an `if` on a non-tool event, as Claude never
runs such a handler, and report it. On tool events they evaluate a superset of Claude's check: the tool must
match and every literal part of the glob must appear in the command or path, so
the script never runs less often than on Claude. A handler with no `timeout`
gets Claude's default for its event: 600 seconds, except `UserPromptSubmit` (30)
and `SessionEnd` (1.5). Set `timeout` explicitly on a guard. A handler with
`async = true` has no timeout, as on Claude. On Windows a timeout kills `bash`
and its children with `taskkill`; a background job that outlived `bash` is not
killed.

`onFailure = "block"` turns a failure (cannot start, timeout, an exit other than
0 or 2) into the event's blocking answer. The default, `"continue"`, lets the
action run. Where it works:

| Harness | A script that crashes or times out |
|---|---|
| Claude Code 2.1.312 | blocks with `onFailure = "block"`, otherwise runs the action. Claude before 2.1.295 ignores the field and fails open |
| Codex 0.164.0 | always runs the action: no `onFailure`, and a timeout fails open |
| OpenCode 2.2.0, Pi 1.4.0 | blocks with `onFailure = "block"`, including a timeout |

If a guard must hold, do not rely on a crash to stop the action: on Codex, only
an explicit exit 2 or a `deny` answer blocks.

### Tokens

Mars replaces these in every command:

- `${MARS_HOOK_DIR}`: the installed hook directory, as an absolute path or as something that yields
  it when the hook runs (below).
- `${MARS_HOOK_TARGET}`: the target root the entry is written for: `.claude`,
  `.codex`, `.opencode`, `.pi` or `.agy`. In a `mars build plugin` Claude tree, which
  several harnesses read, it is `plugin`.

Quote the path in the command (`bash "${MARS_HOOK_DIR}/run.sh"`) so a project
path with spaces works. Mars adds no shell or quoting wrapper.

In a project with `min_mars_version = "0.57.0"`, the files people can
[commit](../README.md#committing-tool-configs) name no folder of your machine:

- **Codex:** the token in `command` becomes `$(sh -c '…' sh .codex/hooks/<name>)`, which prints the
  directory. It works bare, in double quotes and in single quotes. In or after a here-document,
  backquotes or `$'…'`, Mars writes the absolute path and warns (`hook-machine-path`); move such a
  command into a script in the hook's folder.
- **OpenCode and Pi:** the generated `.ts` file finds the directory from its own location when it
  loads.
- **Claude and Antigravity:** still the absolute path. Claude's goes in
  `.claude/settings.local.json`, which is a file for one machine.

If a harness starts in a folder from which the hook can't be found, the command gets a path under
`/not-installed/` and fails as it does for any missing script.

### Choosing targets: `skip-targets`

A hook with `[hooks]` goes to every managed target that can render at least one
of its events, except the targets in `skip-targets`. Entries must be target
roots such as `".codex"`. A skipped target gets no generated entries and no
`hook-event-skipped` reports. `skip-targets` turns off only the generated
entries: a [native hook](#native-hooks) for that target still installs.

```toml
skip-targets = [".codex"]   # [hooks] generates nothing for Codex
```

### Native hooks

`[hooks]` and native hooks can live in one hook. A native hook is the
harness-native file for one target, declared in a target table:

```
my-package/hooks/audit/
  hook.toml
  claude.json
  codex.json
  opencode.ts
  pi.ts
  run.sh
```

```toml
# hooks/audit/hook.toml
name = "audit"              # optional; defaults to the directory name
visibility = "exported"
order = 10

[targets.".claude"]
native-hook = "claude.json"    # default filename when the hook has no [hooks]

[targets.".codex"]
native-hook = "codex.json"
```

`fragment`, the earlier name of `native-hook`, was removed in 0.28. A target table that
sets it is invalid, whether or not `native-hook` is also set. Your own hook fails the sync
with `field.removed`; rename the key to `native-hook`, or delete the `fragment` line when
`native-hook` is already set. A dependency's hook is kept as the last sync installed it, with
a warning (`hook-invalid-kept`); the package must make the same fix.

How native hooks combine with `[hooks]`:

- **Claude and Codex (merge targets).** A native hook replaces the generated
  entries only for the events it declares; the other events still render from
  `[hooks]`. A native hook that declares an event as an empty array
  (`"PreToolUse": []`) turns that event off on that target. Sync reports
  `hook-native-overrides` with `--verbose`.
- **OpenCode and Pi (file targets).** Mars cannot read events out of a
  TypeScript file, so the native hook installs beside the generated file
  (`mars-<name>.ts` next to `mars-<name>.hooks.ts`) and sync reports
  `hook-native-beside-generated` with `--verbose`. To replace the generated hook there, put
  that target in `skip-targets`. Hook names may not end in `.hooks`.
- When a hook has `[hooks]`, every target table must name `native-hook`
  explicitly; an empty table is an error, because it would pick up a leftover
  `claude.json`. A hook without `[hooks]` keeps the old rule: the tables select
  targets, and an empty table on a merge target means `<target>.json`. An OpenCode
  or Pi table always names its `native-hook`: it is a TypeScript file, and
  `opencode.json` would otherwise be installed as a plugin.

Each native hook is the harness's native event-keyed object—the value that its
documentation places under `"hooks"`. Mars preserves every entry field and
only merges arrays by event:

```json
{
  "PreToolUse": [
    {
      "matcher": "Bash|Agent",
      "hooks": [
        {
          "type": "command",
          "command": "bash \"${MARS_HOOK_DIR}/run.sh\"",
          "timeout": 30
        }
      ]
    }
  ]
}
```

The quoted command form matters when a project path contains spaces. Authors
own the complete command string; Mars does not add a shell or quoting wrapper.
It textually replaces every `${MARS_HOOK_DIR}` occurrence in every JSON string
with the absolute installed directory, such as
`/work/project/.claude/hooks/audit`. A native hook may omit the placeholder.

With `min_mars_version = "0.57.0"`, a Codex handler's `command` follows
[the rule for tokens](#tokens) instead, and `commandWindows` gets the path from the project root. Any
other string, such as `statusMessage`, and a native `.ts` file keep the absolute path, with a
`hook-machine-path` warning. In a `.ts` file, use `import.meta.url` to find the folder:

```ts
import { fileURLToPath } from "node:url";
const dir = fileURLToPath(new URL("../hooks/audit", import.meta.url));
```

For copy-paste convenience, Mars also accepts a full documented wrapper and
unwraps `hooks` when the only sibling keys are `version` and/or `description`:

```json
{
  "description": "audit hooks",
  "hooks": { "SessionStart": [] }
}
```

A hook with no `[hooks]` goes only to the targets with a declared table. Mars
copies the whole authored
directory to `<target>/hooks/<name>/`; `hook.toml` and native hook files remain
there as inert package metadata. Merge-mode destinations are Claude
`settings.local.json` and Codex `hooks.json`.

If something Mars does not own already occupies `<target>/hooks/<name>/`, sync
warns, leaves that content untouched, and withholds the target's hook entry so
nothing points at files Mars did not install. `mars sync --force` overwrites
instead. A directory Mars installed but which was edited afterwards is kept
with a `target-divergent` warning and also withholds the entry until
`mars sync --force` or `mars repair` resets it. A file of yours in it that its `.gitignore` rules
cover is not an edit: [an update keeps it, and a removal saves it
first](../internals/conflicts.md#warning).

Mars validates only the merge contract:

1. the native hook is valid JSON;
2. its top-level event names appear in the target allowlist;
3. every event value is an array.

Nested matcher, handler, timeout, and harness-specific fields pass through
unchanged in a native hook. Claude currently has 29 known events. Codex's allowlist holds the 11 events it shares with Claude (`SessionStart`,
`UserPromptSubmit`, `PreToolUse`, `PermissionRequest`, `PostToolUse`,
`PreCompact`, `PostCompact`, `SubagentStart`, `SubagentStop`, `Stop`,
`SessionEnd`) plus its own `PreModelRequest`, `PostModelRequest` and
`Interrupt`, which pass in a Codex native hook only with `unchecked = true`. `SessionEnd` fires on Codex 0.164.0;
it did not fire on 0.144.4.
To use a newly shipped native event before Mars updates its
allowlist, opt in on that target:

```toml
[targets.".claude"]
unchecked = true
```

Mars warns and passes unknown keys when `unchecked = true`; without it, the
error lists valid events. All native hook parsing and validation happens before
Mars mutates the canonical store or any target config.

### OpenCode and Pi file hooks

OpenCode and Pi consume opaque files rather than JSON event maps. Point their
target table at any native hook filename (a `.ts` file is expected); Mars performs
textual `${MARS_HOOK_DIR}` substitution and places it under a managed name:

```toml
[targets.".opencode"]
native-hook = "opencode.ts"

[targets.".pi"]
native-hook = "pi.ts"
```

Self-contained OpenCode plugin hook for `mars build plugin`:

```ts
import { spawnSync } from "node:child_process"

const SCRIPT = "${MARS_HOOK_DIR}/run.sh"

export default {
  id: "audit",
  setup(ctx) {
    ;(async () => {
      for await (const event of ctx.event.subscribe()) {
        if (event.type === "session.execution.succeeded") {
          spawnSync("bash", [SCRIPT], { cwd: ctx.location.directory })
        }
      }
    })()
  },
}
```

OpenCode native hooks must use a default `{ id, setup }` export. Mars warns when a native hook has no
recognizable default export but still installs it; plugin builds isolate each native hook so one load
or setup failure does not block later hooks. Mars places synced native hooks at
`.opencode/plugins/mars-<name>.ts`.

These placed native hooks are managed target outputs. Mars preserves an existing
file at that path during ordinary sync when the lock holds no installed-content
claim for it; use `mars sync --force` to adopt it. Mars also preserves later edits during ordinary sync and removes a
native hook only when the lock owns that exact target path.

Self-contained Pi extension:

```ts
import type { ExtensionAPI } from "@mariozechner/pi-coding-agent"

const SCRIPT = "${MARS_HOOK_DIR}/run.sh"

export default function (pi: ExtensionAPI) {
  pi.on("tool_call", async () => {
    await pi.exec("bash", [SCRIPT])
  })
}
```

Mars places it at `.pi/extensions/mars-<name>.ts`. Generated hooks from `[hooks]`
go to `mars-<name>.hooks.ts` in the same directories. File-mode native hooks receive no
content or event validation; only file existence and substitution are checked
in preflight. `unchecked` is therefore meaningless and rejected for file-mode
targets, even when set to `false`.

### Worked examples

**One hook in four harnesses, with a Codex-only event.** Here `[hooks]`
generates entries for Claude, OpenCode and Pi, while Codex gets a native hook. `skip-targets` withholds only the generated entries, so the native hook
still installs, and `unchecked = true` admits Codex's `PreModelRequest`, an
event Mars does not render:

```toml
# hooks/guarded/hook.toml
skip-targets = [".codex"]

[[hooks.PreToolUse]]
matcher = "Bash"

[[hooks.PreToolUse.hooks]]
type = "command"
command = 'bash "${MARS_HOOK_DIR}/run.sh"'
onFailure = "block"

[targets.".codex"]
native-hook = "codex.json"
unchecked = true
```

`hooks/guarded/codex.json` holds the Codex event:

```json
{
  "PreModelRequest": [
    {
      "hooks": [
        {
          "type": "command",
          "command": "bash \"${MARS_HOOK_DIR}/run.sh\""
        }
      ]
    }
  ]
}
```

Codex asks you to trust the new handler with `/hooks` once.

**A hook only one harness gets.** Without `[hooks]`, the target tables are the
whole distribution, so this hook reaches Codex and nothing else:

```toml
# hooks/codex-audit/hook.toml
[targets.".codex"]
native-hook = "codex.json"
```

**One script for every harness.** `${MARS_HOOK_TARGET}` is replaced in the
command, so pass it to the script instead of writing one command per target:

```toml
command = 'bash "${MARS_HOOK_DIR}/run.sh" "${MARS_HOOK_TARGET}"'
```

### Validation by origin

Before 0.25, `hook.toml` rejected unknown keys, so a Mars older than 0.25 fails
the whole sync on `[hooks]`. From 0.25 on, validation depends on who wrote the
hook:

- **Your project's own hooks are strict.** An unknown key, unknown event,
  invalid table or out-of-range handler `timeout` or `onFailure` is an error,
  because you can fix it. `unchecked = true` on a
  file target is an error whichever targets are selected.
- **A dependency's hooks never fail your sync.**
  - An unknown top-level key is ignored with a warning.
  - An unknown event is skipped with a warning; the hook's other events still
    render.
  - Any other validation failure keeps that hook's installed entries and files
    as they were (the last good install) and warns, naming the package and
    version (`hook-invalid-kept`). This includes a handler whose `timeout` or
    `onFailure` is out of range (`hook.handler`): the whole hook stays as it
    was, on every target and in its position, not just that handler.

A guard is therefore never removed because a newer package met an older Mars.
Unknown fields inside `[hooks]` handlers and matcher groups always pass through.

### Ordering and Codex trust

**Codex runs a project's `.codex/hooks.json` only in a trusted project.** Mars
writes the file but cannot trust the project; trust it once in Codex. For a
scripted run (Codex 0.164.0), pass the project as an inline table:

```bash
codex exec -c 'projects={"/path/to/project"={trust_level="trusted"}}' "…"
```

The dotted form `-c 'projects."/path".trust_level="trusted"'` trusts nothing on
0.164.0: Codex splits the override at every `.`, including the ones inside the
quoted path. `--dangerously-bypass-hook-trust` skips only the handler review
below, after Codex has found the hooks, so it does not make an untrusted
project load them.

Mars sorts contributions by package depth, dependency declaration order,
`order`, and hook name, preserving each native hook array's internal order. On
a fresh install it appends the managed entries after user-authored entries.
On later syncs it keeps matching groups in place where the managed order allows
and appends the rest. This is placement, not execution order—Claude runs matching
hooks in parallel.

If `.claude/settings.local.json` or `.codex/hooks.json` still holds a package hook
after the lock is lost, run `mars sync` with the package still configured. Mars
takes over an identical matcher group and drops extra copies beyond what the
package set declares. You can then run `mars remove <dependency>` to remove the
group. A group with any difference, such as an added handler under the same
matcher, stays yours; Mars installs the package's group separately.

Within a trusted project, Codex also reviews each new or moved handler in its
`/hooks` screen and skips it until you approve (`codex-hooks-need-trust`, below).
Trust is indexed by hook file, event, and array position. Adding or
reordering managed hooks can shift indices, so Codex may silently skip affected
hooks until you re-trust them with `/hooks`. This re-trust churn is an accepted
Codex behavior; deterministic ordering minimizes it but cannot prevent it when
a new hook sorts ahead of an existing one. Seen on Codex 0.164.0: inserting a
new `PreToolUse` entry ahead of a trusted one left both skipped, silently, until
reviewed again. Mars cannot grant trust. After a sync that changes the position
or content of anything in `.codex/hooks.json`, user entries included, it warns
(`codex-hooks-need-trust`); open `/hooks` in Codex and review. A hook skipped
for lack of trust does not run, so a Codex guard is not enforced until then.

The trust hash covers the hook definition, not the referenced script contents.
Editing a script therefore runs the new code under the existing approval,
without another trust prompt. Review script changes with the same care as hook
definition changes even though Codex does not ask again.

File-mode placement ignores `order`: OpenCode and Pi load discovered filenames,
so managed plugin ordering is alphabetical by `mars-<name>.ts`. An `order`
value still affects the same hook's merge-mode targets but does not rename or
reorder its file-mode artifact.

### What sync reports

| Code | Level | When |
|---|---|---|
| `hook-event-skipped` | warning; one line per hook and target, on the sync that writes or changes the hook's entry on that target, or installs or changes a hook, or adds a target, that takes none of the hook (`--verbose` and `mars check` list every one) | an event, handler type or matcher field has no counterpart on a managed target |
| `hook-answer-unsupported` | warning; reported like `hook-event-skipped` | the event renders, but some portable answers do not carry over to that target |
| `hook-native-overrides` | info | a Claude or Codex native hook declares an event that `[hooks]` also declares |
| `hook-native-beside-generated` | info | an OpenCode or Pi native hook installs next to the generated file for the same hook |
| `hook-event-unchecked` | warning | `unchecked = true` passes an unknown event through to a target |
| `hook-native-contract` | warning | an OpenCode or Pi native hook lacks the expected default export; it installs anyway |
| `hook-native-hook` | warning or error | a native hook could not be read or rendered in a plugin build (an error for the project's own hook, a warning for a dependency's) |
| `field.removed` | error | your own hook's target table sets `fragment`, removed in 0.28; use `native-hook`, or delete `fragment` when `native-hook` is set. For a dependency's hook the same fault is reported as `hook-invalid-kept` |
| `hook.native-hook-required` | error | a file target, or any target of a hook with `[hooks]`, does not name its `native-hook` |
| `hook.native-hook-path` | error | a `native-hook` path is not a plain relative path inside the hook directory |
| `hook.handler` | error | your own hook has a handler `timeout` outside 0 to 2147483 seconds, or an `onFailure` other than `block` or `continue`. For a dependency's hook the same fault is reported as `hook-invalid-kept` |
| `hook-invalid-kept` | warning | a dependency's hook failed validation; its last good install stays, or nothing installs if none exists. The line names the installer's way out: `mars upgrade <source>` for a release (`mars --user upgrade <name>` for a user-level one, updating the host for a host's), or the folder a path source is fixed in |
| `codex-hooks-need-trust` | warning | `.codex/hooks.json` has new or moved handlers Codex will want reviewed |
| `plugin-native-hook-dropped` | warning | `mars build plugin`: a hook's entries do not reach a tree |
| `plugin-agy-translated-hooks` | warning | `mars build plugin`: translated `[hooks]` are left out of the `agy` plugin tree because they need `mars` at runtime; add `[targets.".agy"]` to ship them |

`mars sync` and `mars upgrade` print `info` lines only with `--verbose`; warnings
and errors always print. Other commands that run a sync (`add`, `remove`, `rename`,
`repair`, `override`, `adopt`) print no `info` lines. With `--json`, every diagnostic
appears in `diagnostics[]`.

A hook whose directory was not installed into a target gets no config entry there, and no line of
its own. The line that says why names the directory, `hooks/<name>` in that target, or the folder
around it that is in the way. It is among the warnings and errors `mars sync` prints before its
summary; `--json` puts it in `diagnostics[]` with its code:

- `target-unmanaged-collision` (warning): a file Mars did not install is at that path.
- `target-divergent` (warning): you edited the installed copy, so Mars kept yours.
- `target-sync-error` (error, exit 3): Mars could not write the directory.
- `target-sync-failed` (error, exit 3): Mars could not write to the target at all.

### Plugin builds

`mars build plugin` renders `[hooks]` through the same code. The Claude tree,
which Claude, Codex and Grok read, gets a `hooks/hooks.json` reduced to what
Codex can parse, with drops reported. The OpenCode tree gets the same generated
adapter `mars sync` writes, in the hook's directory, loaded by `index.mjs` beside any
OpenCode native hook; `${MARS_HOOK_TARGET}` is `.opencode` there. The Antigravity tree gets a root `hooks.json` keyed by hook name for native Antigravity hooks
(`[targets.".agy"]`), with relative hook directories and `${MARS_HOOK_TARGET}` set to `.agy`.
Translated `[hooks]` need `mars` at runtime and are left out of the `agy` plugin tree with a
`plugin-agy-translated-hooks` warning (they still translate on `mars sync` to `.agy`). For each hook that gets nothing in a tree (no native hook for it, and `[hooks]`
render nothing there), the build reports `plugin-native-hook-dropped`, naming the harnesses that
won't get it. A native hook for another target also reports it.

### Antigravity (`agy`)

`mars link agy` adds the target `.agy`. `agy` reads nothing from `.agy/` by itself, so
Mars writes it as an `agy` **plugin** and adds one entry to the project's `.agents/plugins.json`:

```
.agents/plugins.json     {"entries": [..., {"path": ".agy"}]}   Mars's entry, after yours
.agy/plugin.json         {"name": "mars-<project>", "version": "1.0.0"}   <project> is the directory name, as [a-z0-9-]
.agy/skills/<name>/      as for every target
.agy/agents/<name>.md    see agent-compilation.md
.agy/hooks.json          one top-level key per hook
.agy/hooks/<name>/       the hook's directory
.agy/hooks/mars-<name>.hooks.json   a translated hook's data, beside the directory
.agy/mcp_config.json     {"mcpServers": {...}}
.agy/mcp/<name>/         a server's directory, when it uses `${MARS_MCP_DIR}`
```

Mars owns the pointer entry, the manifest keys, each hook and each MCP server **by key**, in
files you may also edit, with the rules MCP servers have above: an entry equal to what Mars
recorded is Mars's; one you edited is kept with a warning (`plugin-pointer-divergent`, ...) until
`--force`; one Mars did not write collides unless identical, and an identical one, such as an
existing `{"path": ".agy"}`, is adopted. Other entries of `plugins.json` and their order stay.
A `plugins.json` that is not a JSON object with an `entries` array fails the sync before anything
is written, as a bad `.mcp.json` does. A file Mars created is deleted when its change leaves it
empty, and so is `.agents/` when that empties it, so `mars unlink .agy` leaves no app folder
behind; a `plugins.json` you had first stays ([ownership](#ownership)). Mars writes no
`.gitignore`: ignoring `.agy/` and committing `.agents/plugins.json` is the usual choice (a pointer to a missing `.agy` is silent to `agy`). `plugin.json` carries a
`version` because `agy plugin validate --strict` warns on a plugin without one.

**Provided by a host.** When a host such as Meridian passes a bundle to [`mars sync --provided-root`](../cli/commands.md#mars-sync), its skills, hooks and MCP servers are installed here because plugin-hosted sessions need native files for them. They go through the same readers and keyed entries as a package's. Their records are in `.mars/machine.lock`, not `mars.lock`. Project own (`.mars-src`) and user-level own (`~/.mars/.mars-src`) win over the host; the host wins over project packages and user-level packages (the same order as every other kind). To see why an item was skipped, run `mars validate` (look for `info[provided-shadowed]`) or `mars sync --verbose`.

**Skills.** Linking `.agents` too puts the neutral copy and the `agy` copy of each skill in front
of `agy` under one name; Mars warns (`deprecated-agents-target`) and says to run
`mars unlink .agents`. With no harness that reads `.agents/skills` linked, the same code is
an `info` that only notes `.agents` is deprecated.

**MCP servers.** `agy` starts a server with `.agy/` as its working directory, passes it `agy`'s
own environment, and substitutes `${PLUGIN_ROOT}` in `args` and `env`; it was not shown to do so
in `command`. So `${MARS_MCP_DIR}` becomes `${PLUGIN_ROOT}/mcp/<name>` in `args` and the
installed project path in `command`, as for every harness: an absolute path such as
`/home/me/proj/.agy/mcp/<name>/server.sh`, which `.agy/` (ignored, like `hooks.json`) can hold
because it is machine-local. `<name>` here and the key in `mcp_config.json` are the server's name in the
form [`mcp(...)` rules](agent-profiles.md#ask-scopes-and-tool-names) use, with `_` for a dot, a space or any other
character except letters, digits, `_` and `-`: `dot.srv` is `dot_srv`. That way a rule finds the server by name. Every
other harness's file keeps the real name. After an upgrade, the next sync moves an entry an older Mars wrote under the
real name; one you edited stays, with a warning, beside the new one. A `command` the author wrote as a path of their own (`./server.sh`)
is relative to the project root for every other harness, but `agy` runs it from `.agy/`, so Mars
writes it one level up (`../server.sh`); a bare name (`node`) stays. An `env` entry that passes a variable through under its own
name is left out: the server inherits it. A renamed one (`KEY = { var = "OTHER" }`) has no
spelling: `agy` sets env only from plugin `variables`, and declaring one turns the whole plugin
off until the user fills it in, so Mars leaves it out and warns (`mcp-lossy`). A remote server's `url` and literal headers are
written as Claude's are; env headers are left out the same way.
`agy` starts one server per process, during the first prompted turn. In two probes (TUI and
ACP, `agy` 1.5.13) the model could not use a plugin server's tools on the first prompt and could
from the second; whether that is timing or the prompts' wording is not yet known. Every `agy`
agent reaches every server, whatever its `tools` list says.

**Hooks.** `.agy/hooks.json` is `{"<hook-name>": {"enabled"?: bool, "<Event>": [...]}}`.
A native hook for the target (`[targets.".agy"]`, default file `agy.json`) holds one hook's value,
installed under the hook's name. `${MARS_HOOK_DIR}` becomes `hooks/<name>`, relative to the
working directory `agy` gives a hook command (`.agy/`). The events are `SessionStart`,
`PreInvocation`, `PostInvocation`, `Stop` (handler objects) and `PreToolUse`, `PostToolUse`
(`{matcher, hooks}` groups).

A portable `[hooks]` table is **translated**: `agy`'s events, payloads and replies are not
Claude's, so each `hooks.json` handler runs `mars hook run` (hidden; `agy` calls it, you do not)
on the hook's data file, `hooks/mars-<name>.hooks.json`. The runner reads `agy`'s payload,
builds Claude's (`tool_name` and `tool_input` through the tool and argument tables in
`mars_schema::hooks::agy`, `session_id`, `cwd`, `transcript_path`), runs the hook's
commands with Claude's matcher, `if`, timeout and exit-code rules (the same as the generated
TypeScript for OpenCode and Pi; `crates/mars-schema/fixtures/hook-vectors.json` pins the two),
and answers in the form `agy` reads for that event. The hook's commands run with the `cwd` `agy`
reports (the project), and `${MARS_HOOK_DIR}` is the hook's directory. A command runs as on the
TypeScript targets: one deadline covers the shell's exit and its pipes closing, then the
shell's process group is killed (so a background job cannot outlast the timeout); an `async`
handler gets its whole stdin and no stdout or stderr, and is left running when the runner
returns. On Windows the shell is Git's `bash` (found as `core.ts` finds it, never WSL's
`System32\bash.exe`); that path is written but never run.

The command runs `mars` the way the sync was run. Under Meridian (`MERIDIAN_MANAGED=1`, which
`meridian mars` and every session Meridian launches set) it is `meridian mars hook run ...`, so
it follows the `meridian` on `PATH` instead of the venv whose `mars` happened to run the sync.
Otherwise it names the `mars` that ran the sync by absolute path, as invoked when that is a
link to the running binary (a Homebrew `bin/mars` rather than its versioned cellar, which an
upgrade removes), so `hooks.json` is machine-local (the same reason Claude's hooks go to
`settings.local.json`): moving the binary needs a `mars sync`. On Windows `agy` runs `cmd /c`
and the command is a `cmd` form of the same guard, written but never run. A guard in front of
the command settles a missing program (`meridian` not on `PATH`, or a `mars` path that is gone)
by the hook's failure rule, with a message on stderr: exit 0 leaves the call alone, and exit 1
blocks it when a handler of a blocking event (`PreToolUse`, `UserPromptSubmit`, `Stop`) has
`onFailure = "block"`. Under Meridian the `mars` that reads the hook's data file
is the one bundled with the `meridian` on `PATH`, not the one that wrote it, so the runner reads
every data file version up to its own. A data file newer than the runner reads is settled the
same way, with a message on stderr saying to upgrade the `meridian` on `PATH`.

| Claude event | `agy` event | What carries over |
|---|---|---|
| `PreToolUse` | `PreToolUse` | `deny`, `ask`, `allow` and `updatedInput` (as `overwrite`, the top-level keys the hook changed) answers and exit 2; no opinion is empty output, which leaves the call to `agy`'s own permission flow. `additionalContext` is dropped. An `edit_file` call making several edits reaches the hook as `edits` (`old_string`, `new_string` per edit) plus `old_string` and `new_string` joining every edit's text by newlines, so an `Edit` guard that reads `new_string` sees each hunk; to rewrite such a call, change `edits`: a changed `old_string` or `new_string` alone cannot be applied, and the call is denied |
| `PostToolUse`, `PostToolUseFailure` | `PostToolUse` | `agy` passes no tool output and reads no answer: the hook runs, its answers are dropped; the failure event is the call's `error` being set |
| `SessionStart` | `SessionStart` | context becomes a system message; `agy` fires it once per conversation, on its first prompt rather than when the TUI opens, and not on resume, so `source` is always `startup` |
| `Stop` | `Stop` | a `block` answer keeps the agent going (`decision: continue`), including a failing hook's `onFailure = "block"`; `stop_hook_active` is true from the turn's second Stop (`executionNum` above 0), because `agy`'s `continuationActive` is false on every Stop |
| `UserPromptSubmit` | `PreInvocation` | runs on the first invocation of a prompt (`invocationNum` 0); a `block` answer ends the turn with the reason as an error message; context becomes a system message |

Any other Claude event is skipped and reported. Sync reports (`hook-answer-unsupported`) each
translated event whose answers or firing do not fully carry over, and a matcher the runner's
regular-expression engine cannot compile (look-around and backreferences, which Claude's can).
`agy` timeouts are the sum of the Claude timeouts of an event's handlers plus a second, since
the runner runs them in turn and must outlive its last kill. A tool matcher that names plain
Claude tools is narrowed to `agy`'s names for them; any other is `*`, and the runner applies
Claude's matcher either way. `agy` 1.6.4 has no `Glob` or `Grep` tool (it searches through
`run_command`): a matcher naming them keeps the 1.5.x names (`find_by_name`, `grep_search`) and
sync warns (`hook-answer-unsupported`) that it fires only on those older releases. To guard
searches on 1.6.4, match `Bash` and inspect `tool_input.command`.

### Ownership and removal

For each `hook:<Event>:<name>` key, `.mars/machine.lock` stores the exact emitted entry
array after path substitution. Before writing replacements, Mars removes
structurally equal entries from the current config. User-edited entries no
longer match and are preserved; user-authored entries and unrelated config are
always untouched. Event keys emptied by Mars are pruned. A hook file Mars
created is deleted once that leaves it empty; one you had first stays, as an MCP
file does ([ownership](#ownership)).

For file-mode targets, the hook item's output list records the exact target
root, placed `mars-<name>.ts` path, and installed checksum. Removal deletes
only that exact lock-owned output and leaves every other plugin or extension
untouched.

Removal matches recorded entries only. What Mars does with records from before 0.12 is in
[Retired and deprecated](retired-keys.md#older-hook-and-mcp-installs).

## Collision Resolution

When two packages declare an MCP server or hook with the same name for the same target, Mars
installs one and leaves the other out, in the order it uses for
[agents and skills](../packages.md#when-two-packages-ship-the-same-name): the project's own, then
the package nearest the project, then the first in `mars.toml`, then the package
whose name sorts first. The full order, with the user level and a host, is under
[`mars sync`](../cli/commands.md#mars-sync).

Each target is decided alone. If two packages offer `context7` to `.claude` and only one of them
offers it to `.codex`, `.codex` gets it from that one, whichever wins in `.claude`. A hook's identity is
its name, whatever its events, because a target holds one `hooks/<name>/` directory.

On `.agy`, two servers whose names differ only in characters [Mars writes as `_`](#antigravity-agy) (`dot.srv` and
`dot_srv`) are one name too, so one is left out there and both install elsewhere. One package that ships both can't
install on `.agy`: the sync fails and changes nothing until one is renamed, excluded, or kept off `.agy` with its
`targets`.

The first sync that leaves one out warns, and later syncs stay quiet unless the reason changes:

```
warning: MCP server `context7` on `.claude` from acme-agents is not installed here: `meridian-base` also provides it. Under `[dependencies.acme-agents]` in mars.toml, write `exclude = ["mcp/context7"]` to leave it out of every target and silence this
```

**Choosing yourself.** Put your own copy in the project's `.mars-src/`, and it is installed
instead of every package's. For the server above:

```
.mars-src/mcp/context7/mcp.toml
```

To use the other package's copy, or to silence the warning, leave out the one you don't want with
`exclude` on its dependency: `["mcp/<directory>"]` for a server, `["<name>"]` for a hook. Hooks and MCP servers can't be renamed.

## Stale Config Entry Cleanup

Mars tracks which config entries it installed, attributed to their source
package, in `.mars/machine.lock`. On every `mars sync`:

- If a package is removed from `mars.toml`, its MCP servers and hooks are
  removed from all target config files.
- If a package is updated and no longer declares a server or hook that was
  previously present, that entry is removed.
- If a local (`_self`) entry is removed from `mcp/` or `hooks/`, it is removed
  from target config files.

**Dry run** — `mars sync --diff` lists each config file it would change. With `--verbose` it also
names the stale entries it would remove:

```
info[stale-config-entry]: would remove stale config entries from `.claude`:
  mcp:context7, hook:tool.pre:audit
```

On a normal `mars sync`, successful removal emits an info diagnostic:

```
info[stale-config-entry]: removed stale config entries from `.claude`:
  mcp:context7, hook:tool.pre:audit
```
