# Build state machines

`src/build` answers questions about a package before a sync runs: a plugin build
(`mars build plugin`), a launch bundle (`mars build launch-bundle`) and the prompt a launch
carries. Most of it is one straight pass; the state is two filesystem lifecycles a plugin build
leaves in the package, and one lookup. The launch policy is in
[policy](../policy/.context/state-machines.md). The index of all machines is
[state-machines/index.md](../../../.context/state-machines/index.md).

## Plugin output tree

The directory `mars build plugin` writes (`[plugin].dir` or `--out`), identified by the
`.mars-plugin.json` marker inside it. Defined in `plugin/output.rs`.

- `TreeState` is `missing`, `empty` (a directory with no entries), `owned` (non-empty and the
  marker parses) or `unowned` (a symlink, not a directory, or non-empty without a readable
  marker). `classify_tree` is the only classifier.
- The siblings `.<name>.mars-new` (staging) and `.<name>.mars-old` (rollback) are named in
  `OutputPaths::new` and are not states in the code.
- `stage` takes the lock, recovers, classifies and refuses an unowned output, creates
  `.mars-new`; the caller writes the trees and hashes the files into the marker
  (`plugin/mod.rs`); `publish_staged_tree_inner` requires `.mars-old` absent, renames the output
  aside, renames staging in, restores on failure and removes the rollback copy. A missing output
  is a plain rename.

```mermaid
stateDiagram-v2
  [*] --> missing
  [*] --> empty
  [*] --> owned
  [*] --> unowned
  missing --> staging: stage creates a .mars-new sibling
  empty --> staging: stage also creates it
  owned --> staging: recovery first drops a leftover .mars-new
  unowned --> refused: no sentinel, symlink, plain file, or package root
  staging --> missing: build or validation fails, .mars-new removed
  staging --> swapping: publish with output present
  staging --> owned: publish with output missing
  swapping --> owned: new tree in place, .mars-old removed
  swapping --> rolled_back: second rename fails, .mars-old restored
  rolled_back --> owned
  swapping --> interrupted: killed after output is moved aside
  interrupted --> owned: recover restores .mars-old over a missing output
  interrupted --> owned: recover drops .mars-old when output is owned
  interrupted --> ambiguous: both paths present and unowned
  ambiguous --> [*]: error, both paths preserved
  refused --> [*]: error, nothing written
```

An instance of [an atomic replace](../../../.context/state-machines/atomic-replace.md), of
[a marker a crash leaves](../../../.context/state-machines/crash-marker.md) and of
[a lease or lock](../../../.context/state-machines/lease-or-lock.md).

- **The lock is per output identity, in the global cache** (`plugin-output-locks`), not in the
  output. It is an OS lock on a cache file, so two `mars build plugin` runs on one directory
  serialize and the lock never outlives the process.
- **A kill between the two renames leaves the output missing and `.mars-old` holding the previous
  tree.** Recovery restores it and deletes the staged tree, so the build re-runs rather than
  resuming. A kill after the second rename leaves `.mars-old`, and recovery deletes it. Any other
  combination is refused with both paths preserved. `Drop` removes the staging directory
  best-effort, and a later run under the lock retries that before reading anything.
- Recovery runs inside `stage` and in `mars version` (`cli/version.rs`), so a plain build after an
  interrupted run recovers only as a side effect of staging.
- The marker persists `schema_version`, `mars_version`, `version`, `inputs_hash`, `dependencies`,
  `files`, `root_files`, `root_files_previous` and `root_directories`. Nothing else about a build
  survives.
- **Wrong edits**: writing the marker before hashing the tree (a hash then describes a tree that
  changed); creating `.mars-new` without `create_dir` (a leftover directory is silently reused and
  merged into); dropping the `.mars-old` requirement in publish (two rollback copies, and recovery
  cannot tell which is newer); publishing by copying instead of renaming.
- `PluginDirectoryState` in `plugin/inspect.rs` (`missing`, `unowned`, `unchanged`, `changed`)
  describes the same directory with other words, and `inspect_output` maps one onto the other.

## Generated root files

One path `mars build plugin` writes beside the output directory, inside the package root:
`.claude-plugin/marketplace.json` or an npm `package.json`
(`mars_schema::plugin_metadata::GENERATED_ROOT_FILES`). The record is the marker's `root_files`
(what this build wrote) and `root_files_previous` (what its bytes replaced). Defined by
`PluginRootFileState` in `plugin/inspect.rs` and by `plugin/root_files.rs`.
A catalog's bytes depend on `[package].version` only when `[plugin].marketplace-repository` is
set (the Claude entry's `ref` is `v<version>`); the sentinel's `inputs_hash` leaves the version out, so
a version change alone shows as a changed root file, not as stale inputs.
`root_file_state` computes the state over the union of expected, recorded and previous paths.
`changed` means "present but not the hash Mars recorded"; `previous_build` means "holds the bytes
this publication is about to replace", which is not an edit.

```mermaid
stateDiagram-v2
  [*] --> absent
  [*] --> unrecorded: some file is there, no sentinel names it
  [*] --> recorded_unchanged: bytes equal the sentinel hash
  [*] --> recorded_changed: bytes differ from the sentinel hash
  [*] --> previous_build: bytes equal a root_files_previous hash
  absent --> recorded_unchanged: build writes it
  recorded_unchanged --> absent: no selected harness needs it and delete is allowed
  recorded_unchanged --> recorded_unchanged: byte-identical, not rewritten
  recorded_unchanged --> previous_build: tree swapped, root rewrite not yet done
  previous_build --> recorded_unchanged: next build rewrites it
  previous_build --> absent: no longer needed, delete allowed
  recorded_changed --> refused: edited, and the new bytes differ from what is there
  unrecorded --> refused: not Mars's file
  refused --> [*]: error before any write
```

An instance of [an ownership record](../../../.context/state-machines/ownership-record.md) and of
[a marker a crash leaves](../../../.context/state-machines/crash-marker.md).

- `plan` decides writes, deletes and directory deletes, and refuses before anything is written if
  `allows_write` or `allows_delete` say no. `apply` writes with `atomic_write_if_changed`, then
  deletes, then removes empty catalog directories, rechecking ownership each time because the tree
  swap already happened. A recorded directory that no root file of this build lands in is retired:
  it stays in `root_directories` while it exists, so a kill before its removal is retried, and is
  removed only when empty.
- **A kill between the tree swap and the root-file write leaves `previous_build` bytes** at a path
  the new marker already lists in `root_files`. `root_files_previous` makes the next build treat
  those bytes as its own instead of a hand edit. Only paths whose bytes really change are recorded
  there, which lets a retired path stop being claimed once its bytes move on.
- `root_files_previous` and the retired directories are cleared by rewriting the marker once the
  root files are written (`StagedPlugin::clear_recovery_records`), so one build leaves the stable
  marker; if that is skipped, the next build rewrites it.
- Only hashes persist, never the intended content. `--out` builds record nothing and touch no root
  file.
- **Wrong edits**: writing root files before the tree swap (a kill leaves new root files pointing
  at an old tree); recording every write in `root_files_previous` instead of only replaced ones
  (a byte-identical rebuild becomes "previous", and a later build can delete a file it should
  keep); letting `allows_write` accept a hash that is neither the desired one nor a recorded one
  (a user edit is overwritten); leaving a retired directory recorded after the build that removes
  it (the next build writes a different marker, and a hook that rebuilds and compares refuses the
  commit).
- The ownership decision is made in three places that each reread the file and compare:
  `allows_write`, `allows_delete` and `Plan`'s loop.

## Plugin publication order

One `mars build plugin` run's progress across two filesystem locations, in
`StagedPluginBuild::publish` (`plugin/mod.rs`); the comment there is the whole machine.

```mermaid
stateDiagram-v2
  [*] --> staged
  staged --> tree_published: rename swap, sentinel attached
  tree_published --> roots_written: root files written or deleted
  roots_written --> settled: recovery records cleared
  staged --> abandoned: publish or staging error, .mars-new removed
  tree_published --> resumable: killed before root files
  resumable --> roots_written: next build reads previous_build and writes
  roots_written --> resumable: killed before the sentinel rewrite
  settled --> [*]
  abandoned --> [*]
```

- **Order is the rule.** The first step is one rename swap, so it completes or restores the previous
  tree, and a failure leaves the package's root files untouched. The second step is not atomic
  across paths, which is why `root_files_previous` exists. The third is a single atomic marker
  write. Reversing steps 2 and 3 makes an interrupted build look complete; reversing 1 and 2 makes
  a failed swap leave new root files over an old tree.
- **Step 3 must not depend on anything that can fail independently of step 2**, or the record stays
  stale forever.
- Between steps only the marker persists; the plan is in memory.

## Skill resolution in a launch

One skill of the launch's lists, which `apply_agent_lists` has already expanded: the profile's, `--skill`'s, and
what the loaded ones bring in. A skill that can't be read brings in nothing. `SkillLoadOutcome` and `AvailableSkillOutcome` are in
`prompt.rs`; `compile_prompt_surface` drives `load_skill_document` and `resolve_available_skill`.

```mermaid
stateDiagram-v2
  [*] --> requested
  requested --> missing: no SKILL.md at that name
  requested --> loaded: base file parses
  requested --> missing: base frontmatter invalid, or a file fails to read
  loaded --> loaded_variant: the harness variant replaces the body, frontmatter from the base
  loaded --> loaded: a variant that is not valid UTF-8 or YAML is not used, with a warning
  loaded_variant --> [*]
  loaded --> [*]
  requested --> available: listed as available only, never loaded
  available --> [*]
  missing --> [*]: named in the bundle's missing list
```

- **A variant replaces the body, never the frontmatter.** The profile stays the base file's.
  `compiler::variants::select_skill` makes the choice, here as for installed copies.
- **Missing is a list in the bundle, not an error.** A load error and a missing file land in the same
  place, one with a warning.
- `loaded_variant` is not visible in the output: `source_path` is the base either way.
