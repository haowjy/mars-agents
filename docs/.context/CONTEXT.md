# User docs: rationale that doesn't belong on a task page

The pages under `docs/` (outside `dev/` and `internals/`) teach tasks and hold reference rows. Why
the product is shaped as it is lives here and in each source directory's `.context/`.

## Why the docs say what they say

- **Resolve first, then act.** If resolution fails anywhere, nothing on disk changes. Every
  "this fails the sync and changes nothing" claim in the docs rests on this.
- **Writes are atomic** (tmp then rename) for config, lock and installed files, so a killed
  `mars sync` leaves the previous state, and `mars repair` is a forced sync, not a special path.
- **The lock is the authority on what Mars owns.** Mars overwrites or deletes only paths it
  recorded; that is why `.claude/` can hold your own files and why `--force` is a deliberate act.
  A config entry identical to what sync would write is taken over; extra matching merge hook
  groups are removed.
- **Intent comes from flags and arguments, not heuristics.** A target Mars creates only because you
  linked it, a filter that replaces rather than adds: both follow from this.
- **A lost restriction is shown by default; every other lost field needs `--verbose`.** A
  restriction a harness can't carry (`bash(git push *)` on `.claude`) changes what an agent can do,
  so the sync prints it. See `src/compiler/.context/`.

## Where removed text went

The audit in the 0.42.1 docs rewrite moved these out of the user pages:

| Was in | Now |
|---|---|
| model catalog refresh claims, backoff and worker details | `src/models/.context/state-machines.md` |
| the `mars-schema` fixture corpus, and why the contract is published as data | `crates/mars-schema/.context/fixtures.md` |
| Windows notes for hook commands, agent file names, path separators | this file, below |
| history ("before 0.31", "from Mars 0.23") | `docs/config/retired-keys.md`, and `CHANGELOG.md` |

## Windows notes

Windows is not a supported platform, so no user page covers it. The behavior that exists:

- A native hook file owns its whole command string, shell and quoting included. Mars substitutes
  the absolute `${MARS_HOOK_DIR}` with `/` separators (so JSON and TypeScript literals stay
  escape-safe) and does not synthesize a Windows command branch.
- A portable project's Codex, Claude and OpenCode entries that need `sh` to find a directory are
  written with absolute paths on Windows. The form other machines write is computed too, so an equal
  entry in a pulled file counts as recorded and is replaced, not added to.
- Agent names are checked against Windows filename rules on every platform: characters
  `: * ? < > | " / \` and the reserved device names (`CON`, `PRN`, `NUL`, `COM1`-`COM9`,
  `LPT1`-`LPT9`) skip the agent with an error, so a package stays portable.
- Config entries and lock provenance treat `/` and `\` as equal when matching paths.
- `mars cache info --json` escapes backslashes in path values.
