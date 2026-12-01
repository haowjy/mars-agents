# Fixing problems

When a sync, a launch or an agent misbehaves, work down this list. Each step reads more than the
one before, and none of the first three changes anything.

1. **`mars validate`** runs a sync without writing and reports what it would find: a file that
   breaks [schema v1](config/schema-v1.md), a skill an agent names that nothing ships, a key Mars
   doesn't read. Fix what it prints first.
2. **`mars doctor`** compares the files on disk with `mars.lock`: missing, edited or misplaced
   items, and a `.mars/` that isn't ignored.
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
  ⚠ .mars/ is not in .gitignore — add `.mars/` to your .gitignore to avoid committing cached data
```

`mars sync --verbose` adds the notes a default sync leaves out: keys Mars doesn't read in a
dependency and every field a target can't carry, item by item.

## Environment variables

| Variable | Effect |
|---|---|
| `MARS_HOME` | Moves the user level (`~/.mars`) |
| `MARS_CACHE_DIR` | Where fetched sources and the models catalog are cached |
| `MARS_OFFLINE` (`1`, `true`, `yes`) | Read the models catalog from disk only; start no refresh. Beats `--refresh-models` |
| `MARS_NO_UPGRADE_HINT` (`1`) | Leave out the upgrade hint that `mars sync` prints |
| `MARS_MODELS_API_URL` | Fetch the catalog from this URL instead of models.dev |
| `MARS_PROBE_TIMEOUT_SECS` | How long to wait for a harness to list its models (default 5) |
| `MARS_PROBE_CACHE_TTL_SECS` | How long a harness's model listing stands before it is read again (default 60) |
| `MARS_NATIVE_HARNESS_AUTH_TIMEOUT_SECS` | How long to wait for a harness's sign-in check (default 2) |
| `MERIDIAN_MANAGED` | Set by Meridian; see [Using Mars with Meridian](with-meridian.md) |

## `mars doctor`

The primary diagnostic tool. It reports all detected issues at once.

```bash
mars doctor
```

### What it checks

| Area | What's validated |
|---|---|
| Config | `mars.toml` parses without errors |
| Lock file | `mars.lock` parses without errors |
| File integrity | Every locked item exists on disk |
| Conflict markers | Agent files don't contain `<<<<<<<` / `>>>>>>>` |
| Config-lock consistency | Every dependency in config has a lock entry |
| Legacy item symlinks | Symlinked agents and skills in `.mars/` are reported for normalization |
| Repository hygiene | `.mars/` gitignore coverage and an unconfigured legacy `.agents/` tree that has content (an empty one is not reported) |
| Target divergence | Each locked item's target copy matches lock checksum |

### Exit codes

| Code | Meaning |
|---|---|
| 0 | All checks passed |
| 2 | Issues found (printed to stderr) |

### Example output

```
  agents/coder.md has unresolved conflict markers
  dependency `dev` is in config but not in lock — run `mars sync`
  legacy symlinked agent `coder` detected in managed dir — run `mars sync` to normalize to copied content
```

### Target divergence

Doctor checks each managed target directory against the lock's expected checksums. It sorts each item by why the comparison failed:

| Report | Meaning | Fix |
|---|---|---|
| `divergent in target: ... (local modifications)` | The item exists and its content differs from what Mars installed | An edited native agent or skill (`... the next sync overwrites them`): plain `mars sync` overwrites your edit, so copy it into the source first. An edited hook (`... sync keeps them`): `mars sync --force` resets it, and it resets every diverged item in the project |
| `missing in target: ...` | The item is gone | `mars sync` restores it |
| `wrong kind of file in target: ...` | A file sits where Mars installed a directory, a directory where it installed a file, or a symlink to nothing is there | Move or delete it, then `mars sync`. `--force` cannot replace a directory with a file |
| `could not check target item: ... (<reason>)` | Mars could not read the item to compare (for example a permission error) | Fix the cause the message names, then run `mars doctor` again |

A generated hook file (`mars-<name>.ts` or `mars-<name>.hooks.ts` under `.pi/extensions/` or `.opencode/plugins/`) is one file, and the lock records its plain file hash.

## `mars repair`

When things are broken beyond what `mars sync` can fix.

```bash
mars repair
```

### What it does

1. Loads the lock file. If corrupt, treats it as empty in memory and warns while preserving the on-disk bytes.
2. Runs one forced sync (`--force` mode) to rebuild managed files from config and dependencies.
3. Replaces a corrupt lock only if the complete pipeline reaches atomic finalization. Unreadable removed-schema hooks cause a recovery halt before materialization.

### When to use

- Lock file is corrupt (parse errors)
- Files were manually deleted or moved
- Managed root is in an inconsistent state
- `mars sync` reports errors that don't resolve

### What it doesn't do

- Fix config errors (you need to fix `mars.toml` manually)
- Recover deleted sources (the git cache may need to re-fetch)
- Preserve local modifications (forced sync overwrites everything)

## Common Problems

### "no mars.toml found"

Mars auto-detects from the current directory, then maps the managed root back to the project root (directory containing `mars.toml`), stopping at the nearest `.git` boundary. Solutions:

- Run `mars init` to create the config
- Use `--root <path>` to point directly at the project root (the directory holding `mars.toml`) when auto-detection picks the wrong location
- Make sure you're inside the git repository that contains the project root

### "dependency `X` has both `url` and `path`"

Each dependency must have exactly one source type. Edit `mars.toml` to keep only `url` or `path`.

### "only_skills and only_agents are mutually exclusive"

Invalid filter combination. A dependency can restrict to skills-only or agents-only, not both. Pick one or remove both for all items.

### "lock file error" / "failed to parse mars.lock"

The lock file is corrupt. Run:

```bash
mars repair
```

Repair rebuilds from config and dependencies. It preserves the corrupt lock
bytes until a complete run succeeds, so a recovery halt or other failure
leaves the original evidence on disk.

### "collides with unmanaged path"

A managed item would overwrite a file that Mars doesn't own: your own copy, or a file Mars wrote and lost track of (a reset lock, an older Mars). One line per source lists the paths. Options:
- Move the unmanaged file out of `.mars/` and sync again; an agent, skill or bootstrap doc you want to keep goes in `.mars-src/`, where it shadows the package's
- Rename the managed item: `mars rename agents/conflict.md agents/other-name.md`
- `mars sync --force` replaces every colliding path in the project and discards local edits to managed items, so preview it with `mars sync --force --diff` (it cannot replace a directory where a file goes, and does not apply to a local hook). Use `--force` only for deliberate adoption; repair does not run a special collision-removal retry loop

### Missing files on disk

If `mars doctor` reports missing files:

```bash
mars sync      # Reinstall from dependencies
# or
mars repair    # Full rebuild if sync doesn't fix it
```

### Conflict markers in files

Current sync behavior is source-wins: `mars sync` overwrites local modifications with upstream content rather than producing conflict markers. Conflict markers in managed files would only come from manual edits or legacy state from an older mars version.

If conflict markers are present, run `mars sync` to reinstall the source, or keep a change with an overlay ([`mars resolve`](config/retired-keys.md#mars-resolve) is deprecated). Until `mars resolve` is removed, it still clears the markers after you edit them out:

```bash
mars resolve                     # Resolve all
mars resolve agents/coder.md    # Resolve specific file
```

### Link points to wrong target

```bash
mars unlink .claude          # Remove old link
mars link .claude            # Re-create correct link
```

If link fails with an unmanaged collision (hand-written file at a path Mars wants to manage):

```bash
mars link .claude --force    # Adopt collision and record ownership in mars.lock
```

### "override `X` references a dependency not in mars.toml"

The `mars.local.toml` has an override for a dependency that doesn't exist in config. Either:
- Add the dependency to `mars.toml`
- Remove the stale override from `mars.local.toml`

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
| `hook-not-installed` | Mars withheld the hook's config entry because its directory was not installed into that target (an unmanaged or edited copy sits at the path the warning names). Resolve that path, then sync again |
| The hook is on neither warning list and still does nothing | Check the target is linked (`mars link`) and not in the hook's `skip-targets` |
| `mars sync` fails on a package's `hook.toml` | The package uses `[hooks]` and your Mars is older than 0.25. Update Mars |
