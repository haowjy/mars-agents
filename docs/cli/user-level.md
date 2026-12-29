# Installing for yourself

Some agents and skills you want in every repository you open (a note-taking skill, your own
reviewer) and not in any repository's `mars.toml`. Install them at the **user level**:

```bash
mars --user add acme/my-skills        # from any folder; or a local path
```

```text
  + agents/reviewer.md (agent)

  installed   1 new items
  projects install the change on their next `mars sync`
```

Then run `mars sync` in any project. The user-level items land in that project's targets:

```text
$ cd ~/code/my-app && mars sync
  + agents/reviewer.md (agent)
  + .claude/agents/reviewer.md (native agent)
```

Nothing is added to the project's `mars.toml` or `mars.lock`, and Mars lists the new files in the
repository's `.git/info/exclude`, so `git add -A` leaves them out:

```text
/.claude/agents/reviewer.md
```

The reason to do it this way: the project stays yours and your teammates' to define, while your own
tools follow you. A user-level sync writes only `~/.mars` and never touches `~/.claude`, so no
harness reads your items outside a project that has synced them.

**The project wins.** If the project's `.mars-src/` provides an agent or skill with the same name,
your copy is not installed there, and `mars list` shows it under NOT INSTALLED HERE with the
reason. The project's packages beat your installed packages too, but not your own items in
`~/.mars/.mars-src/`, which rank just below the project's own
([rank order](commands.md#mars-sync)).

**Update** with `mars --user upgrade`; each project installs the change on its next sync. A
project's own `mars upgrade` leaves the user level alone. **Remove** with `mars --user remove`.
Your own items, written by hand, go in `~/.mars/.mars-src/`, the same as in a project
([Your own agents](../project-items.md)).

The rest of this page is the reference: where the files are, which root each command uses, and
exactly what a project sync installs and keeps out of git.

## Where its files are

The user level is one folder, `~/.mars`, on Linux, macOS and Windows. `MARS_HOME` moves it; a
relative `MARS_HOME` is taken from the working directory, and a relative `HOME` is ignored.

| File | What it is |
|---|---|
| `~/.mars/mars.toml` | The user level's manifest: a project `mars.toml` (`[dependencies]`, `[local-dependencies]`, `[settings]`, …) with no `targets` |
| `~/.mars/mars.lock` | Its lock: the version of each package and what Mars installed ([format](../internals/lock-file.md#format)) |
| `~/.mars/.mars-src/` | Your own items, written by hand, as in a project's `.mars-src/` (items only; any `[dependencies]` in a `mars.toml` here does nothing) |
| `~/.mars/config.toml` | The settings layer beneath every root, the user level included ([User config](../config/mars-toml.md#user-config)) |
| `~/.mars/curated.toml` | The user tier of `mars models list` curation ([Curated model rules](../config/choosing-models.md#curated-model-rules-the-file-format)) |
| `~/.mars/skills/`, `agents/`, … | The store: what a project keeps in `.mars/`, directly in the folder |

The source cache stays where it was (`MARS_CACHE_DIR`, else the platform cache folder).

No `init` step exists. With neither `mars.toml` nor `.mars-src/` the user level is empty. A
`.mars-src/` alone is enough: `mars --user sync` installs its items and writes `mars.lock`, and
`mars --user add` creates `mars.toml` when a dependency is added. A `targets` or `managed_root` key in the user `mars.toml` or `mars.local.toml`
is an error.

## Choosing the root

- `--user` uses the user level. It cannot be combined with `--root`.
- Inside `~/.mars` (or below it), every command uses the user level, as if `--user` were given;
  a command `--user` refuses is refused there too.
- Commands that only read installed items (`build launch-bundle`, `agents` other than `agents set`, `skills`,
  `models` other than `models alias`, `list`, `why`) use the nearest project, and the user level when no project
  encloses the working directory.
- Commands that write (`sync`, `add`, `remove`, `upgrade`, `models alias`, `agents set`, …) use the nearest project. With
  none they fail and name `--user`: a write to the user level is always asked for. Under
  `--json` the error code is `project_not_found`. `models alias` and `agents set` also take `--user-config`, which writes
  `~/.mars/config.toml` (the file every project reads) and still needs a root to check agent names against.
- `--user` works with `sync`, `add`, `remove`, `upgrade`, `outdated`, `list`, `why`,
  `rename`, `override`, `adopt`, `repair`, `doctor`, `validate`, `agents`, `skills`,
  `models`, `resolve`, `export` and `build launch-bundle`. It is refused, with the reason, by
  `init`, `link`, `unlink` (the user level has no targets), and `version`, `check` and `build plugin` (they author a package).

The user level never restricts routing: it has no `targets`, so every harness is allowed.

Every `--json` output that is an object carries the root it used:

```json
{"root": {"kind": "project", "path": "/home/me/repo"}}
{"root": {"kind": "user", "path": "/home/me/.mars"}}
```

`mars outdated --json` and `mars list --status --json` print a top-level array, which has no
place for the key; their shape is unchanged.

## In a project

Each `mars sync` in a project installs the user level beside the project's own packages, into
the project's targets:

- One dependency `_user-<name>` per entry of the user `[dependencies]`, at the exact version
  the user `mars.lock` records, read from the shared source cache. A project sync never
  resolves the user level again, so `mars upgrade` in a project leaves it alone: `mars --user
  upgrade` moves it, and each project installs the change on its next sync. A user
  dependency's own dependencies come in as `_user-<name>` too, so they never merge with the
  project's.
- `_user-self`: your `~/.mars/.mars-src/`. It contributes items only: any `[dependencies]` in a `mars.toml` inside `.mars-src/` does nothing (declare user dependencies in `~/.mars/mars.toml`).
- Hooks and MCP servers come in as well. The user store holds only agents and skills (it has
  no targets), so a project installs those from the source.

A user level that has never been synced, or whose lock or manifest Mars cannot read, adds
nothing, and the sync warns with what to run. So does a user dependency whose manifest entry
changed since the last `mars --user sync`. A user dependency whose pinned commit is not in the
cache is fetched at that commit; offline, the project sync fails and changes nothing.

**The project wins.** An agent, skill, hook or MCP server the project's `.mars-src` provides is
not installed from the user level. One the project's packages provide is not installed from a
user-level package, though your own `~/.mars/.mars-src` item still wins over it. A file Mars did not write sitting at a
target path (`.claude/skills/foo`) leaves only that one path untouched, with a warning naming
`mars adopt <path>`. The sync warns once, when the record is new, one line per source and reason:
`2 items from upkg (user level) are not installed here: skill `foo`, agent `bar`. For each: `base`
also provides it. Under `[dependencies.upkg]` in the user level's mars.toml, `rename` it to keep both,
or `exclude` it to silence this`. When the project's packages install the same content, you lose nothing, so only
`mars sync --verbose` says it. `mars list` shows them under NOT INSTALLED HERE (`yielded` in
`--json`), and `mars why <name>` gives the reason. Between two user-level packages the same
[order](../packages.md#when-two-packages-ship-the-same-name) picks one as in a project, after an item
in your `~/.mars/.mars-src`.

**Records stay on this machine.** Everything from the user level is recorded in
`.mars/machine.lock`, never in `mars.lock`, including what it did not install and why. Remove an item from the user level and the next
project sync removes it from the project.

**Commits stay clean.** Mars writes `.mars/.gitignore` (`*`) so git ignores `.mars/` (including
`machine.lock`) automatically without touching the repository's `.gitignore`. In a git
work tree, the paths Mars writes outside `.mars/` for user-level items (and for a host's content
and for targets only `mars.local.toml` names) are listed in a block Mars owns in the repository's
`info/exclude`, so `git add -A` leaves them out, unless git already tracks them ([Committing target
folders](#committing-target-folders)). That includes a config file (`.mcp.json`,
`.codex/hooks.json`, …) that holds only machine-local entries. Each work tree of a repository has
its own block, keyed by its path; lines outside the blocks are yours and stay.

**Shared config files.** User-level and host hooks and MCP servers are written into shared config
files (`.mcp.json`, `.codex/config.toml`, `.claude/settings.local.json`, …) alongside the
project's own entries, whether or not git tracks or ignores the file. Removing a user-level item
removes only its entry and leaves the project's entries untouched.

**No literal credentials in project config files.** A user-level or host remote MCP server whose
`headers` hold a literal string is not installed into a project at all, since the token would be
written into the project's `.mcp.json` or `.codex/config.toml`. For example, with this
`~/.mars/.mars-src/mcp/docs/mcp.toml`:

```toml
url = "https://api.example.com/mcp"
headers = { Authorization = "Bearer sk-live-1234" }
```

a project sync installs nothing for `docs` and warns once:

```text
  warning: 2 items from user level are not installed here: MCP server `docs` on `.claude`, MCP server `docs` on `.codex`. For each: header `Authorization` has a literal value; use `{ from = "env", var = "VAR" }` (or with `prefix = "Bearer "`) so credentials stay out of project config files
```

Name the environment variable instead; each harness reads it when it starts the server, and only
the variable's name is written:

```toml
url = "https://api.example.com/mcp"
headers = { Authorization = { from = "env", var = "DOCS_TOKEN", prefix = "Bearer " } }
```

```text
$ mars sync
  ~ .mcp.json (MCP servers, .claude)
  ~ .codex/config.toml (MCP servers, .codex)

  updated     2 config files
```

`.mcp.json` gets `"Authorization": "Bearer ${DOCS_TOKEN}"` and `.codex/config.toml` gets
`bearer_token_env_var = "DOCS_TOKEN"`. Until then, `mars list` shows the server under NOT
INSTALLED HERE and `mars why docs` gives the reason. A project package's or the project's own
server with a literal header is the project's to commit and is installed as written. The check
covers `headers` only: a token in a server's `url` or `args` is written as it stands, so pass it
in a header or an `env` entry instead.

Git reads one `info/exclude` for all work trees of a repository, so a path one work tree's
block lists is hidden from `git add` in every other work tree too (`git add -f` still adds it).
Projects in one repository share a work tree's block. A sync adds and removes the lines of its own
project, and also removes any line whose file or folder is gone; if another project still wants it,
that project's next sync puts both back. A folder whose name has a line break, or is not UTF-8,
cannot be listed, and the sync warns `exclude-unlisted`. Without git there is nothing to write.

A directory outside every project installs nothing; lookups there read the user store. A
lookup serves only what the user `mars.lock` records: a file in `~/.mars` it does not record (one
an old home project left there, say) is not the user level's.

With no absolute `HOME` and no `MARS_HOME`, the user folder cannot be located: project commands
run with no user config and no user level (an `info` note under `--verbose`), and `--user` fails.
A lookup outside a project then has no user level to read: it runs in the working directory, finds
nothing installed there, and reports `{"kind": "project", "path": "<working directory>"}` as its
root.

## Skills only you have

A project's agent can use a skill from your user level, and it works for you. Anyone else who
opens the project doesn't have the skill, so `mars sync` warns:

```
agent `editor` uses skill `outlining`, which only your my-skills (user level) supplies; anyone else runs the agent without it. Add the skill to this project, or remove it from the agent's `skills`
```

Add the package that ships it to the project's `mars.toml`, or put the skill in its `.mars-src/`.
The warning shows when the agent or the skill is installed or changes; `mars validate` always lists it. In a
package you publish, `mars check` and `mars version` fail on the same reference, because they never
look at your user level.

## Committing target folders

Before Mars 0.50, a sync did not install a user-level or host item whose target path git tracks,
or into an unignored shared config file that also held the project's entries, and said so once.
From 0.50 it writes the winning copy to every managed target path and shared config file, tracked
or not (except a user-level or host remote MCP server with a literal `headers` value, which is
skipped so credentials stay out of project config files). Mars still lists the paths it writes for
this machine in `.git/info/exclude` (including a config file that holds only machine-local
entries), which keeps untracked files out of `git status`, but git ignores exclude rules for
tracked files. So if your repository commits target folders such as `.claude/agents/` or shared
config files such as `.mcp.json`, a sync can leave tracked files modified in `git status`.

- The recommended setup is to ignore generated target folders and commit `mars.toml`, `mars.lock`,
  and `.mars-src/` instead ([what to commit](../README.md#what-each-file-is-and-what-to-commit)).
- If the project [commits its tool configs](../README.md#committing-tool-configs), leave your own
  user-level and host entries out of the commit (`git add -p`). They fail for a teammate who doesn't
  have them.
- To keep a host built-in out of a project so the project's package copy wins instead, pass
  `--exclude-provided NAME` to `mars sync`.
- To keep the project's own copy of an agent ahead of both user-level and host items, put it in
  `.mars-src/agents/<name>.md`. Editing the copy Mars wrote in the target does not do this: Mars
  keeps your edit with a warning, but the user-level or host item still wins the name.
- There is no setting or command in Mars to turn off user-level items for a single project or keep
  them out of a shared target.

## The home directory is never a project

The walk-up for `mars.toml` skips your home directory, including when it starts there, so
`cd ~ && mars sync` does not open `~/mars.toml`. `mars init` and the automatic init of
`mars add` and `mars link` refuse the home directory and `~/.mars` and name `--user`, and a
command run from home that finds no project names only `--user`.

If a `~/mars.toml` from before the user level still exists, see [Moving a home project](../config/retired-keys.md#moving-a-home-project).
