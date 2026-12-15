# Package preparation

Filesystem adapter for `mars_schema::prepare`; schema classification, discovery, normalization and validation belong to the schema crate. Consumer filters, renames and overlays follow preparation.

`DiskTreeSource` confines reads to the authored root and latches I/O and containment errors because `TreeSource` has no error channel: take the latched error immediately after preparation. `DiskTreeSource::children` filters the entries of a skill folder (any directory at or below one holding `SKILL.md`) through `crate::fs::SkillContentFilter` before confinement, so a gitignored `.venv/` is never walked; it never filters outside skill folders, so which items exist is not its call. Git runs once per tree. Clean git exports use `new_clean_export` so committed directories named `build/`, `dist/`, or `target/` still ship. Relative dependencies and diagnostics keep the authored root even after staging moves the content root; see [resolution](../resolve/AGENTS.md).
