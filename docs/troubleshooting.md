# Fixing problems

When a sync, a launch or an agent misbehaves, work down this list. Each step reads more than the
one before, and none of the first three changes anything.

1. **`mars validate`** runs a sync without writing and reports what it would find: a file that
   breaks [schema v1](config/schema-v1.md), a skill an agent names that nothing ships, a key Mars
   doesn't read. Fix what it prints first.
2. **`mars doctor`** compares the files on disk with what Mars recorded installing here: missing, edited or misplaced
   items.
3. **`mars why <name>`** and **`mars agents show <name>`** explain one item: which dependency
   provides it, and what a launch would use (model, harness, effort, skills), including why a model
   was skipped.
4. **`mars sync`** restores what doctor found missing. **`mars repair`** rebuilds everything from
   config and dependencies, for a corrupt lock or a store in an unknown state.

For example, after deleting an installed agent by hand:

```text
$ mars doctor
  ⚠ missing in target: .claude/agents/reviewer.md
  ⚠ target divergence detected; run `mars sync` to restore missing files
$ mars sync
$ mars doctor
  ✓ all checks passed
```

`mars sync --verbose` adds the notes a default sync leaves out: keys Mars doesn't read in a
dependency and every field a target can't carry, item by item.

## Environment variables

| Variable | Effect |
|---|---|
| `MARS_HOME` | Moves the user level (`~/.mars`) |
| `MARS_CACHE_DIR` | Where fetched sources and the models catalog are cached |
| `MARS_OFFLINE` (`1`, `true`, `yes`) | Read the models catalog from disk only; start no refresh. Beats `--refresh-models` |
| `MARS_NO_UPGRADE_HINT` (`1`) | Deprecated no-op (`mars sync` no longer checks remote upgrades) |
| `MARS_MODELS_API_URL` | Fetch the catalog from this URL instead of models.dev |
| `MARS_PROBE_TIMEOUT_SECS` | How long to wait for a harness to list its models (default 5) |
| `MARS_PROBE_CACHE_TTL_SECS` | How long a harness's model listing stands before it is read again (default 60) |
| `MARS_NATIVE_HARNESS_AUTH_TIMEOUT_SECS` | How long to wait for a harness's sign-in check (default 2) |
| `MERIDIAN_MANAGED` | Set by Meridian; see [Using Mars with Meridian](with-meridian.md) |
| `MERIDIAN_VERSION` | The Meridian version a package's [`requires-meridian`](config/mars-toml.md#package-optional) is checked against. Meridian sets it; unset, nothing is checked |
| `NO_COLOR` | Any value turns off color in Mars's output |

## `mars validate`

Run it after you edit `mars.toml`, an agent or a skill. It runs a sync without writing anything and
lists what that sync would find, including warnings an unchanged `mars sync` no longer repeats:

```text
$ mars validate
  warning[missing-skill]: agent `reviewer` references missing skill `nope`; create it in /home/you/project/.mars-src/skills/nope, or remove it from the agent's `skills`

  ⚠ validate: no errors, 1 warning(s)
```

Warnings leave the exit code at 0. In CI, `mars validate --strict` turns them into errors and exits
1. It does not list restrictions a harness's agent file can't carry:
[`mars sync --verbose`](agent-settings.md#what-each-harness-enforces) does.

## `mars doctor`

`mars doctor` checks what is on disk against `.mars/machine.lock`, this machine's record, and reports every problem at once. It
prints to stdout. A `⚠` line is a warning and leaves the exit code at 0; a `✗` line is an error and
makes it 2, so `mars doctor || exit 1` in CI fails only on errors, not on missing files:

```text
$ mars doctor
  ⚠ missing in target: .claude/agents/reviewer.md
  ⚠ target divergence detected; run `mars sync` to restore missing files
  ✗ dependency `extra` is in config but not in lock — run `mars sync`

  2 warning(s)
  1 error(s)
$ echo $?
2
```

What it checks, and its `--json` output, are in [`mars doctor`](cli/commands.md#mars-doctor).

### Target divergence

Doctor checks each managed target directory against the lock's expected checksums. It sorts each item by why the comparison failed:

| Report | Meaning | Fix |
|---|---|---|
| `divergent in target: ... (local modifications)` | The item exists and its content differs from what Mars installed | An edited native agent or skill (`... kept until the package changes them`): `mars sync` keeps your edit until a package update to that item replaces it, so move a change you want to keep into `.mars-src/`. An edited hook (`... sync keeps them`): `mars sync --force` resets it, and it resets every diverged item in the project |
| `unfinished write in target: ...` | A sync was interrupted while it wrote or removed this skill's files ([interrupted target writes](internals/conflicts.md#interrupted-target-writes)) | `mars sync` finishes it; nothing of yours is replaced |
| `missing in target: ...` | The item is gone | `mars sync` restores it |
| `wrong kind of file in target: ...` | A file sits where Mars installed a directory, a directory where it installed a file, or a symlink to nothing is there | Move or delete it, then `mars sync`. `--force` cannot replace a directory with a file |
| `could not check target item: ... (<reason>)` | Mars could not read the item to compare (for example a permission error) | Fix the cause the message names, then run `mars doctor` again |

A generated hook file (`mars-<name>.ts` or `mars-<name>.hooks.ts` under `.pi/extensions/` or `.opencode/plugins/`) is one file, and the lock records its plain file hash.

## `mars repair`

When `mars sync` can't fix the state, `mars repair` runs one forced sync that rebuilds the managed
files from config and dependencies, and replaces a corrupt `mars.lock` or `.mars/machine.lock`. It overwrites local
modifications to managed files, saving each first ([Getting an edit back](#getting-an-edit-back)),
and fixes no config error. Details are in
[`mars repair`](cli/commands.md#mars-repair).

## Common Problems

### "no mars.toml found"

The project root is the nearest folder, going up from where you run `mars`, that holds `mars.toml`.
A `.git` folder doesn't stop the search: a repository nested inside a Mars project finds the outer
project's `mars.toml`, and `mars add` there edits it. The error reads:

```text
error: config error: no mars.toml found from /tmp/work/x to filesystem root. Run `mars init` to start a project here, or `mars --user <command>` to use your user level.
```

- Run `mars init` in the folder to start a project there
- Use `--root <path>` to start the search elsewhere when it picks the wrong project

### "source `X` has both `url` and `path`"

Each dependency must have exactly one source type. Edit `mars.toml` to keep only `url` or `path`.

### "only_skills and only_agents are mutually exclusive"

Invalid filter combination. A dependency can restrict to skills-only or agents-only, not both. Pick one or remove both for all items.

### "lock file corrupt: failed to parse"

Run:

```bash
mars repair
```

The error names the file: `mars.lock`, or `.mars/machine.lock`, this machine's record of what Mars
installed. If `mars.lock` holds git conflict markers, resolve the merge instead, or repair chooses
every version again. Repair rebuilds the corrupt file from config and dependencies. It preserves the corrupt lock
bytes until a complete run succeeds, so a recovery halt or other failure
leaves the original evidence on disk.

### "is lock version N, written by a newer Mars"

Someone on this project uses a newer Mars. Update yours, then run the command again. `mars repair`
gives the same error and changes nothing.

### "mars.lock is version 4 ... but mars.toml has no `min_mars_version`"

The project [shares only versions](config/mars-toml.md#share-marslock-between-machines), which the
floor in `mars.toml` turns on, and the floor was removed or lowered. Put the line the error names back
under `[settings]`. Nothing is written until then.

### "this machine was last synced by a Mars older than 0.56.12"

You pulled a `mars.lock` that holds only versions, and your last sync recorded what it installed only
in the old `mars.lock`. Without that record Mars can't tell its files from yours, so it stops and
changes nothing. Give it the old file for one sync:

```bash
git checkout ORIG_HEAD -- mars.lock   # or the last commit where it says `version = 3`
mars sync
git checkout HEAD -- mars.lock
mars sync
```

Or run `mars sync --force`, which installs everything again. It saves the edited files it replaces in
`.mars/conflicts/`, and leaves items your packages no longer ship for you to delete.

### `lock-behind`: "mars.lock is behind mars.toml"

`mars.toml` asks for something `mars.lock` doesn't have, and this machine can't work out what the file
should say. The sync installed what it could and left `mars.lock` alone. The warning says why:

- **"without the `[overrides]` in mars.local.toml the dependencies could not be resolved":** the
  package you override can't be read from where `mars.toml` says it is, and the warning ends with the
  error. Make that source reachable and run `mars sync`, or let a teammate who can reach it do so,
  and commit `mars.lock`.
- **"at a commit that is gone":** the package's repository no longer has the locked commit. Run the
  `mars upgrade` the warning names and commit `mars.lock`.

### "source `X` collides with 1 unmanaged path"

A managed item would overwrite a file that Mars doesn't own: your own copy, or a file Mars wrote and lost track of (a reset lock, an older Mars). One line per source lists the paths. Options:
- Move the unmanaged file out of `.mars/` and sync again; an agent, skill or bootstrap doc you want to keep goes in `.mars-src/`, where it shadows the package's
- Rename the managed item: `mars rename agents/conflict.md agents/other-name.md`
- `mars sync --force` replaces every colliding path in the project and replaces local edits to managed items (saving them, see [Getting an edit back](#getting-an-edit-back)), so preview it with `mars sync --force --diff` (it cannot replace a directory where a file goes, and does not apply to a local hook). Use `--force` only for deliberate adoption; repair does not run a special collision-removal retry loop

### Getting an edit back

A sync that replaces a file you edited, because its package changed it or you ran
`mars sync --force` or `mars repair`, saves your version first and names the folder:

```
warning: target `.claude` has 1 item with local modifications — overwriting with upstream: `skills/planning`. Your edited copy is saved in .mars/conflicts/20261208T101500Z/.claude/; lasting changes belong in `.mars-src/`
```

The folder mirrors the target, so compare the two copies and carry over what you want:

```bash
diff -r .mars/conflicts/20261208T101500Z/.claude/skills/planning .claude/skills/planning
```

A change you edit into an installed copy lasts only until the package changes it. To keep it,
put your version in `.mars-src/` (for example `.mars-src/skills/planning/`), where it shadows the
package's. Mars keeps the newest 10 folders in `.mars/conflicts/` (`~/.mars/conflicts/` at the
user level) and deletes older ones as it saves new ones. Details: [Saved copies](internals/conflicts.md#saved-copies).

### Missing files on disk

If `mars doctor` reports missing files:

```bash
mars sync      # Reinstall from dependencies
# or
mars repair    # Full rebuild if sync doesn't fix it
```

### Conflict markers in files

A sync never writes conflict markers, so these come from a hand edit or an older Mars. A plain
`mars sync` keeps them, as it keeps any edit to an installed file. To replace the file with the
package's copy:

```bash
mars sync --force     # or: mars repair
```

Both reset every edited file in the project, and save each edited copy first
([Getting an edit back](#getting-an-edit-back)). A package update to that agent or skill replaces
the file too; an edited hook stays until one of those two commands.

### Link points to wrong target

```bash
mars unlink .claude          # Remove old link
mars link .claude            # Re-create correct link
```

If link fails with an unmanaged collision (hand-written file at a path Mars wants to manage):

```bash
mars link .claude --force    # Adopt the file and record it as Mars's
```

### "override `X` references a dependency not in the resolved project graph"

`mars.local.toml` overrides a name that no dependency has, yours or a package's. Either:
- Add the dependency to `mars.toml`
- Remove the stale override from `mars.local.toml`

### GitHub times out, or your network needs a proxy

Mars asks GitHub directly for a public repository's versions and files, and uses `git` for private
repositories, SSH URLs and other hosts. When GitHub doesn't answer, Mars tries three times and then
stops:

```text
error: HTTP error: https://github.com/acme/agents.git/git-upload-pack — 0: timeout: connect
```

Run the command again if the connection was only slow. If your network reaches GitHub through a
proxy, tell Mars in either of the ways git already understands:

```bash
export HTTPS_PROXY=http://proxy.example.com:8080
# or, to have Mars use git for GitHub too:
git config --global http.proxy http://proxy.example.com:8080
```

Mars also leaves GitHub to `git` when `url.<base>.insteadOf` in your git config rewrites the
repository's URL, so a mirror or an SSH rewrite is used for public packages as well.

### A package source stops answering

Mars stops waiting for a git server that has sent nothing for 60 seconds, so a dead server, a
hotel's login page or a stuck proxy ends the command instead of hanging it:

```text
error: source error: git.example.com/team/agents: the server stopped answering (no answer for 60 seconds). Check your connection, VPN or proxy, then run the command again; see troubleshooting.md (section "A package source stops answering")
```

Only silence counts. A large first download over a slow connection finishes, however long it takes,
and so does a command where you take your time over a password, a passphrase or a security key.
While Mars waits, a terminal shows which source it is waiting for, and Ctrl-C stops it.

In a project whose `mars.lock` [holds only versions](config/mars-toml.md#share-marslock-between-machines),
`mars sync` also asks for the original of a package you override, until it has fetched it once. If
that server never answers, each sync waits 10 seconds and then goes on without it.

To see whether the server answers at all, ask it with git, as Mars does:

```bash
git ls-remote https://git.example.com/team/agents.git
```

If your server needs longer to start answering, or you want to give up sooner, set git's own limit
for it. Mars uses yours for HTTP and HTTPS once the connection is made:

```bash
git config --global http.lowSpeedLimit 1    # bytes per second
git config --global http.lowSpeedTime 180   # seconds below that before giving up
```

A `git://` URL has no such limit; use HTTPS or SSH.

For SSH, Mars adds `ConnectTimeout`, `ServerAliveInterval` and `ServerAliveCountMax` to the `ssh`
command. Values you put in git's `core.sshCommand` or `GIT_SSH_COMMAND` win over them; ones in
`~/.ssh/config` don't. If you set git to use another SSH program, such as PuTTY's `plink`, set the
time limit in that program.

### Cache taking too much space

```bash
mars cache info     # See disk usage
mars cache clean    # Remove all cached sources
```

The cache is rebuilt automatically on the next sync.

### Stale lock after dependency changes

If you edited `mars.toml` manually:

```bash
mars sync    # Re-resolve and update lock
```

If `mars sync` fails with frozen mode in CI:

```bash
# Locally:
mars sync          # Update lock
git add mars.lock
git commit -m "Update lock file"
```

### A hook does not fire

Run `mars sync` and read its warnings (with `--json`, the `diagnostics[]` array). Each code
below has its full account in
[What sync reports](config/mcp-and-hooks.md#what-sync-reports).

| What you see | Cause and fix |
|---|---|
| Hook works on Claude but not on Codex | Codex runs `.codex/hooks.json` only in a trusted project. Trust the project once in Codex. See [Ordering and Codex trust](config/mcp-and-hooks.md#ordering-and-codex-trust) |
| `codex-hooks-need-trust` | A sync added or moved a handler in `.codex/hooks.json`. Codex skips it, silently, until you review it in `/hooks`. Adding a hook ahead of an existing one moves the later one too |
| `hook-event-skipped` | The target has no counterpart for an event, handler type or matcher. The hook's other events still install. The table in [Which harness gets what](config/mcp-and-hooks.md#which-harness-gets-what) shows what each harness runs |
| `field.removed` (`fragment`) | A `hook.toml` target table uses `fragment`, the old name of `native-hook`, removed in 0.28; use `native-hook`, or delete `fragment` when `native-hook` is set. For a dependency's hook, see `hook-invalid-kept` below |
| `hook-invalid-kept` | A dependency's `hook.toml` failed validation under this Mars. Mars keeps that hook as the last sync installed it, or installs nothing if there was none. Update Mars, or ask the package for a fix |
| `mars sync` prints a warning or error that names `hooks/<name>` in the target, or the folder around it: `target-unmanaged-collision`, `target-divergent`, `target-sync-error` or `target-sync-failed` in `--json` | The hook's directory was not installed into that target, so Mars wrote no config entry for it. Fix the path the line names, then sync again. See [what each code means](config/mcp-and-hooks.md#what-sync-reports) |
| The hook is on neither warning list and still does nothing | Check the target is linked (`mars link`) and not in the hook's `skip-targets` |
| `mars sync` fails on a package's `hook.toml` | The package uses `[hooks]` and your Mars is older than 0.25. Update Mars |
