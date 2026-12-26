# Platform state machines

The index of all machines is [state-machines/index.md](../../../.context/state-machines/index.md).

## Ephemeral staging and skill install recovery

Package staging has no durable state machine: `resolve_graph` (`src/sync/mod.rs`) allocates an
ephemeral `tempfile::TempDir` outside the project for every sync (real and dry-run), stored on
`ResolvedState.preparation`, and dropping it when `sync::execute` returns removes it automatically.
On a non-dry-run sync,
`cleanup_legacy_staging` (called in `load_config` under `.mars/sync.lock`) removes any legacy
`.mars/staging`, `.mars/.staging.pending`, or `.mars/.staging.old` directories left by older Mars
versions on a best-effort basis.

- **Skill installs have their own stage marker.** `atomic_install_dir` copies into a `tempfile`
  directory named `.tmpXXXXXX` under `.mars/skills`, puts a renamed skill's rewritten `SKILL.md`
  there, and then renames the whole directory: the write journal knows only the final bytes, so
  anything written after the rename would leave a kill's copy unrecognizable.
  `recover_interrupted_skill_installs` sweeps exactly `.tmp` plus six alphanumerics
  (`is_tempfile_name`); a different tempfile naming convention silently stops the sweep, and
  widening the test to any dot-directory deletes installed skills.
