# Lock

`.mars/machine.lock` records what Mars installed on this machine and is the proof that a file is Mars's. `mars.lock` is shared through git and says which version of each package to install; someone else may have written the copy here, so its item records never prove that a file here is Mars's, with one exception (`v3/pulled.rs`). `LockFile` keeps the first two apart as `versions` and `installed`, and `v3` handles the records a version 3 `mars.lock` also holds. In a project that opted in, `mars.lock` holds the versions only (version 4). Decide what Mars may overwrite or delete from `installed` only.

The same logical item can have different bytes at the same relative path in different targets, so ownership, diff and mutation checks must use both target root and destination: an unscoped destination lookup cannot authorize a concrete target mutation.

A failed deletion retains retry authority without an installed-content claim. Older state that cannot prove ownership is dropped with a warning, never inferred. Destination comparisons stay separator-tolerant for Windows. Change lookup behavior through the read index, not the persisted schema.

See [lock contracts](.context/CONTEXT.md) and [surface ownership](../surface_ownership/.context/CONTEXT.md).
