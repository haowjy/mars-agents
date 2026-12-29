# mars-agents

Mars installs agent profiles and skills from git sources into each harness's own
directories (`.claude/`, `.codex/`, `.opencode/`, `.pi/`, `.agy/`), through a canonical
store in `.mars/`.

## Who It's For

- **The person installing packages.** Their project mixes hand-written agents, skills,
  hooks and MCP servers with installed ones, in the same directories.
- **The package author.** Their profile should do what it says in every harness, or they
  need to know what didn't carry over.
- **Meridian and the harnesses,** which read `.mars/` and the target files. The package
  format and what a sync writes are contracts they build on.

## Engineering

This codebase is yours: how it's built is your call, and you'll keep building on it.
Product decisions are Jimmy's.

**Choose the simpler system, not the smaller change.** When a case doesn't fit, change the
design so it does instead of adding a branch, flag or special case. Judge a choice by the
code it leaves: a bigger change, or more deletion, is the right one when less is left to
understand. Fix structural debt in the same PR, whatever its size; a found fix too large for
the PR gets its own PR now.

**Fix the root cause.** Gather the problems a probe, a review or Jimmy finds, trace each to
its cause, and fix the cause: no guard, retry or special case where the problem showed up.
Several problems often share one cause. A rare edge case with no fix at its cause can be left
as it is.

## Errors and Warnings

A problem is built as a `Diagnostic` and nothing else; its level says what the user loses if
they ignore it, and the code that finds the problem states it.

- `Error`: Mars cannot use this input, or a write or removal it was asked to make failed. The
  command fails.
- `Warning`: the user loses something (a restriction not applied, a file Mars left alone, an item
  not installed).
- `Info`: nothing is lost, and it may be intended. Printed only when asked: `mars validate`,
  `mars check` and `--verbose` ask; a default `mars sync` and a launch bundle do not.

Input Mars cannot use fails a sync before it writes anything (exit 2). A write or removal that fails
in a target does not stop the rest: the other files and targets finish, the lock is written, and the
command exits 3. `SyncReport::exit_code` decides this; JSON `ok` and every command that syncs read
it, and a command prints its success line only when it is 0. On a failure, the last line says what
the command saved in the config (`SyncReport::config_saved`), because that change stays. Every sync
reports a failed write until it succeeds; the once-only rule for losses below does not apply to it.
Where Mars chooses not to write (an unclaimed file, a kept edit), that is a `Warning` and the command
succeeds.

Two things make a problem a `Warning`, and either is enough. **Behaviour differs:** what is
installed does less than the package declares (a restriction a target cannot carry, a hook or
item Mars could not install, an MCP key it cannot set, an agent's missing skill). Whoever wrote
the item, a loss is a `Warning`: the person running agents is the one who gets the behaviour, so
a dependency's loss is not `Info`. **The user can act:** the project's own item that is wrong but
changes nothing yet. Only when behaviour is unchanged does the owner decide (`Owner` in
`diagnostic.rs`): schema advice about a dependency's item is `Info` to the installer, because only
its author can fix it, and a `Warning` to the author in `mars check` and `mars validate`.

A loss is news once: it is reported by the sync that makes the lock record it concerns new or
different, and an unchanged sync is silent. Each loss names its record (`lock::RecordRef`: an
item, an output, a config entry, or every item of a source) when it is found, and
`DiagnosticCollector::settle` decides all of them in `finalize`, by comparing the lock the sync
read with the one it wrote: there is no other release rule. `--verbose`, `mars check` and
`mars validate` list every loss each time. A hook that a managed target takes none of writes
nothing there; its record is the lock item `hook/<name>@<target>` with no outputs, which
`InstalledRecords::finish` keeps because the sync resolved it. A loss therefore concerns one (hook,
target) record, and a target linked later is news for itself only. A sync that fails before it writes the lock has changed no
record, so the next sync reports the losses it held. A text meant for an installer names the installer's own fix, from who can change the
item (`ResolvedNode::owner`, by the source's layer and whether it is read from a folder; the
project's own items are `Owner::Own`): edit the folder the project's items, a path source or the
user level's `.mars-src` is read from, `diagnostic::newer_release` for a release
(`mars upgrade <source>`, `mars --user upgrade <name>` for the user level's, updating the host for
a host's), or set the variable. One cause is one line: findings that arise once per item share a
`warn_each` group, and what follows from an item that was not installed is not reported again.

`Diagnostic::shown` and `output::print_diagnostics` are the whole policy: no reader prints, and
no reader decides whether its problem is shown. Reducing what users see means changing a site
from `Warning` to `Info`, or deleting it.

Mars has no code about a key it does not read: no per-key advice, no deprecation note for a key
that is gone. What happens to one is what its table does with any key it has no use for
(`crates/mars-schema/AGENTS.md`). The one exception is `mars_schema::retired`, a single table of
keys Mars moved off, each with a link to the docs that say how to fix it; a reader that meets one
emits `field.retired` as a Warning, because the user loses what it set. Nothing else names an old
key. The one other place that names a key from outside is a translator from another format
(`claude/`, `harness_overrides`, `set_aside`).

## Design Constraints

- Mars overwrites or deletes only what it installed and recorded, and leaves anything else
  alone, because people keep their own files beside installed ones (inside an installed skill's
  directory too). A target config entry identical to what Mars would write is adopted on sync;
  extra identical groups in a merge hook file are removed. It warns only where leaving a file alone holds back something it was asked to
  do, such as an unclaimed file where an item should install.
- Packages come from other people's repositories: Mars reads only the sources and config it
  was given, and a package can't read outside its root or write outside the destination.
- Exported metadata carries no agent or skill bodies, and an imported MCP server gets no
  credential Claude would withhold.
- A lost restriction that changes what an agent can do is shown by default, and every other
  field a harness can't express shows under `--verbose`.
- Resolve first, then act: if resolution fails anywhere, nothing on disk changes.
- Config, lock and installed files are written atomically (tmp+rename).
- Windows is first-class: no POSIX-only assumptions.
- No VCS dependency: find the project by walking `Path::parent()`, not by `.git`.
- The builtin model aliases (`opus`, `sonnet`, `haiku`, `codex`, `gpt`, `gemini`) appear
  only when neither packages nor the project's config provide any.
- `.claude`, `.codex` and `.opencode` are first-class targets. `.cursor` is retired: a sync
  writes nothing to it and warns while it is a target, and `mars unlink .cursor` removes what earlier syncs recorded there
  (`mars_schema::retired::RETIRED_TARGETS`). `.pi` is still being designed. `.agy` (Agy) is a plugin directory that `.agents/plugins.json` points at, not a copy of `.mars/`: its files are written by key (`src/target/AGENTS.md`).
- Comments only for what the code can't show and a wrong edit would break silently; no
  decision IDs.
- A state machine's code and its diagram change in the same commit. Every machine, with the
  patterns they share, is indexed at [.context/state-machines/index.md](.context/state-machines/index.md).

How the code keeps the first four today, what checks them and where it falls short:
[.context/invariants.md](.context/invariants.md).

## Commands

Run `scripts/setup-hooks.sh` once after cloning. `scripts/preflight.sh fast` checks
formatting; `scripts/preflight.sh full` adds clippy (`-D warnings`), the tests, the
`mars-schema` tests, a release build and the checks below. `cargo xtask check` runs all three in
seconds. They live in `xtask/`, which uses only the standard library so that it builds in about a
second: add no dependency to it.

- `cargo xtask check-layers`: which crate or `src/` module may use which, and that `mars-schema`
  stays free of host I/O. The rules are in `xtask/src/layers.rs`: a new top-level module needs a
  layer there, and its two lists of old exceptions only shrink. Break a new upward import instead
  of adding it. `--edges` lists each import between modules and where it is made.
- `cargo xtask check-context`: links and headings in tracked Markdown, and paths or Rust names in
  `AGENTS.md` and `.context/` that the branch removed. `--base <ref>` compares with another commit
  than `origin/main`.
- `cargo xtask check-specs`: each `*.spec.json` names a Quint spec and the Rust items it models. It
  fails when either changed since the approval. Read the spec against the change, then run
  `cargo xtask spec-approve <name>`. Only a checkout with specs needs Quint: `$QUINT_BIN`, else
  `quint` on `PATH`, else the pinned version through `npx`.

Inside a Meridian session, pass the checkout explicitly: `meridian -C
"$MERIDIAN_TASK_DIR" mars sync`. This repo has no work or KB context of its own: run
`meridian work` from the product the change serves (`~/gitrepos/meridian-cli` for Mars
and prompt infrastructure).

## Shared Checkout

Other agents and Jimmy work here at the same time. Leave changes you didn't make, even
ones that look wrong, and report them. The primary checkout stays on `main`: change
branches only in a worktree (`../mars-agents.worktrees/<slug>`, passed to spawns as
`--task-dir`). Each area's `AGENTS.md` holds the rules that guard it; read it before
changing that area.

## Disk

A Rust build here leaves 2–17 GB of `target/`, and every project on this machine shares one
disk. Delete the build output you made before you report, whatever your role:

- A copy you built outside a worktree (a baseline checkout or a scratch project under `/tmp`,
  a `CARGO_TARGET_DIR`, an older release built to compare against) goes when your report is
  written. Name in the report anything you left and why.
- A worktree whose branch has merged goes with `wt remove <branch>`, which takes its
  `target/` with it; `wt step prune` from the repo root removes every merged, clean worktree.
- A worktree you are done building in while its PR waits on review or CI can run
  `cargo clean`: Kache keeps the compiled crates, so the next build restores them.

Leave worktrees with uncommitted or unmerged work, and build directories another running
agent is using. Whoever spawns agents here checks for their leftovers when each one returns.

## Docs

**User docs teach the task.** Each page under `docs/` (outside `docs/dev/`, `docs/internals/`,
and `docs/atlas/`) shows how to do what a reader came to do, with a working example, and says
why they would do it that way. A reference row listing a key is not enough on its own. A change
in behavior updates the doc that teaches it, in the same change.

[docs/atlas/index.html](docs/atlas/index.html) is the interactive HTML architecture atlas of the
codebase; update it when modules, pipelines, or state machines change.

## Merging and Releasing

A fix restores intended behavior; changing what users are meant to see is a feature.
Docs-only changes and tiny, obvious bug fixes go straight to `main`. Everything else goes
through a PR, which you merge yourself once it meets the checks in
[docs/dev/releasing.md](docs/dev/releasing.md). A change that crosses a boundary others
depend on (CLI commands, flags or output, `mars.toml` or `mars.lock`, the package format,
what a sync writes into a target) needs his approval before it starts.

CI tags and publishes releases: never tag, edit version numbers, or push with
`--no-verify`. Before opening a PR or merging, read
[docs/dev/releasing.md](docs/dev/releasing.md).
