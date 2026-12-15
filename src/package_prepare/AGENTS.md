# Package preparation

Filesystem adapter for `mars_schema::prepare`; schema classification, discovery, normalization and validation belong to the schema crate. Consumer filters, renames and overlays follow preparation.

`DiskTreeSource` confines reads to the authored root and latches I/O and containment errors because `TreeSource` has no error channel: take the latched error immediately after preparation. `DiskTreeSource::children` filters entries through `crate::fs::SkillContentFilter` before confinement so gitignored paths (or tooling directories inside skill folders outside git, e.g. `.venv/`) are never walked; clean git exports use `new_clean_export` so committed directories named `build/`, `dist/`, or `target/` still ship. Relative dependencies and diagnostics keep the authored root even after staging moves the content root; see [resolution](../resolve/AGENTS.md).
