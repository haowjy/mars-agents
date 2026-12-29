# Invariants: how each is kept

The root `AGENTS.md` states these rules under Design Constraints. This page says how the
code keeps each one today, what checks it, and where it falls short. The mechanisms are
current choices, open to rewriting; the rule is what they serve.

## Your files stay yours

**How.** Mars owns a file when this machine's record, `.mars/machine.lock`, has an
installed output for it (`LockIndex::contains_installed_output`). `mars.lock` is shared, so its
records prove nothing about a file here, except one a pull delivered exactly as they say
([which file decides what](../src/lock/.context/CONTEXT.md#which-file-decides-what)). In linked
targets, a copy proceeds only with an installed checksum claim or `--force`, and a
delete needs a matching record (`src/surface_ownership/mod.rs`). MCP and hook entries
that match the desired rendering are adopted; surplus matching hook groups are removed.
Otherwise entries are removed or replaced only when recorded and unchanged (keyed entries can
also be taken over with force; `src/target/keyed_entries.rs`, `hook_file.rs`). A pre-write journal (`.mars/pending-canonical.json`) publishes
ownership to the lock before it is removed. In a linked target a skill, hook or MCP server
directory is the files its package ships: a sync writes and removes those around files the user added in the
directory and never warns about them, and the target record's checksum covers the shipped
files only (`src/target_sync/dir_copy.rs`). The copy is written file by file, so
`.mars/pending-targets.json` records, until the lock that covers the change is published, which
files each target copy was installed with (before apply replaces `.mars`) and each shipped file's
hash before and after a write or removal starts: a killed or failed target write is finished on the
next run, not read as the user's edit, and an edit made after it is still kept
(`src/target_sync/pending_targets.rs`). `.mars/ignore-rules.json` records, per installed directory
item, the ancestor `.gitignore` rules from its source tree and the list of files the package
shipped (`src/fs/ignore.rs`). Sync reads it once in `load_config`, carries updates in memory
through `target_sync`, and writes it once in `finalize`. Edit checks skip unshipped files matched
by those rules and treat changes to shipped files as user edits; target sync projects only shipped
files.
An installed file you edited is kept, with a `target-divergent` warning, until the package
changes or drops that item or `--force` asks; then the package's version wins, and Mars first
saves the edit under `<store>/conflicts/<stamp>/<target>/` (`src/conflict_saves.rs`, newest 10
folders kept) with a `conflict-overwrite` or `conflict-removed` warning. `<target>` is one
encoded folder name, so no target path leaves `<stamp>/`, and the copy never follows a symlink or
opens a non-regular file, so nothing a user put in an item hangs or wedges it. A failed save
leaves the edit in place: a `.mars/` save is made in `apply_plan` before anything is written and
stops the sync; a target or native-agent save (`TargetAction::ReplaceEdit`) skips that item. The save comes
before the target's `InFlight` entry, so a retry after a crash reads Mars's half-written copy as
`Stale`, not as an edit to save again. That holds in `.mars/`, for target directories, plain copies and
native agent files; a copy that still matches its record is Mars's own older rendering and is
rewritten silently, and an edited target copy whose package dropped it is kept (`output-kept`),
not saved. Lasting changes belong in `.mars-src/`. Rules: `docs/internals/lock-file.md`
(Canonical Ownership) and `docs/internals/conflicts.md`.

**Checked by** `tests/self_conflicts.rs`, `tests/config_entries/` (ownership, MCP and
hooks), `tests/sync_recovery.rs`, `tests/sync_behavior.rs`, and the compile-fail test
in `tests/write_capability_compile_fail.rs`: a pending-deletion record exposes no
installed checksum.

**Gaps.** The journal doesn't cover native and config outputs. A retry with the same desired
config entries adopts them, but a no-longer-desired entry with no record stays. Two ownership predicates exist on purpose
(`LockIndex` for canonical `.mars`, `surface_ownership` for linked targets); don't merge them.

## Only what it was given

**How.** Config comes from exactly three files: `mars.toml`, `mars.local.toml` and the
user `config.toml` (`src/config/user.rs`). Every read of a package's files goes through
`PackageRoot` (`src/fs/package_root.rs`): preparation, staging, hook, MCP and bootstrap discovery,
and the plugin fingerprint. A link may point anywhere inside the package root and is an error
outside it, and the open itself (`cap-std`) refuses a link swapped in after the path was checked.
A project's own `.mars-src` follows the same rule. After staging, readers see only copies, which
hold no links. A `.gitignore` that is a link is not read, as in git, because its rules are stored in
`.mars/ignore-rules.json`. A subpath can't
leave its checkout (`apply_subpath` in `src/resolve/answers.rs`). Destinations are `DestPath`s, which
reject absolute and `..` paths (`src/types.rs`). Archive extraction rejects traversal and makes
no link: each link of a fetched package is written as a copy of the file or folder it reaches in the
same archive, resolved by the archive's own entries and never through the disk
(`src/source/links.rs`), and a copy never replaces a file of the archive. The boundary there is the
repository; for a folder read live, and for `mars check`, it is the package root. A link that leaves
the repository, is absolute, reaches nothing or loops is left out, and `src/source/archive.rs` lists
it in `left-out.json` beside the files. Per-mechanism docs:
`src/package_prepare/AGENTS.md`, `src/source/AGENTS.md`,
`src/discover/.context/CONTEXT.md`.

**Checked by** `tests/local_package.rs` (package links, end to end) and unit tests: `src/source/archive.rs` (the link rule, one per way out of an archive), `src/discover/tests.rs`
(bootstrap escape), `src/resolve/tests/integration_tests.rs`, `src/types.rs`
(`dest_path_rejects_escape`), `src/cli/mod.rs` (symlinked managed root).

**Gaps.** Nothing tests end to end that a package's writes stay inside the destination.

## Private content stays private

**How.** `mars export` (`src/cli/export.rs`) serializes metadata-only structs: there is
no field a body could go in. Imported MCP server headers that name a credential are
dropped and reported as `mcp.credential-blocked`
(`crates/mars-schema/src/mcp_servers.rs`, `is_credential_variable`; a superset of what
Claude withholds). User docs: `docs/config/mcp-and-hooks.md`.

**Checked by** `tests/validate_and_export.rs`, which plants marker text in a body and
asserts the export doesn't contain it.

**Gaps.** Nothing tests the credential block. `mars export` and `mars validate` are
missing from `docs/cli/commands.md`. "Exported" also means `visibility = exported` for
hooks and MCP servers, a different concept.

## Nothing lost silently

**How.** `src/compiler/lossiness.rs` holds the contract: a dropped restriction prints one
line per project by default; a quiet loss needs a reason and prints only under
`--verbose`. Each target declares what it drops (`src/compiler/agents/lower.rs`),
and one classifier sorts tool losses for every target (`tool_loss.rs`). Rendering:
`src/diagnostic.rs`. User docs: `docs/config/agent-compilation.md`.

**Checked by** `tests/lossiness_surfacing.rs`, and the tests in `lossiness.rs` and
`diagnostic.rs`.

**Gaps.** Nothing tests the `mars build plugin` output. Nothing checks that every
lowering step records what it drops; the per-target tables are maintained by hand.
