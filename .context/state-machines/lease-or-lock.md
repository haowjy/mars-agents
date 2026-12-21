# A lease or lock

Work that one process at a time may do, where the holder can die. Every instance in Mars uses an
OS advisory lock (`FileLock`), so the kernel releases it immediately when the holder exits or dies.

```mermaid
stateDiagram-v2
  [*] --> Free
  Free --> Held: acquire or try_acquire succeeds
  Held --> Free: the holder finishes and drops the lock
  Held --> Free: the process dies and the kernel releases it
  Free --> Contended: try_acquire finds it held
  Contended --> [*]: the caller skips its work
```

The rules that go wrong in practice:

- **An OS lock needs no recovery code.** The lock file is never deleted, and "the file exists" does
  not mean the lock is held. A read-only open can make NFS refuse the lock, so the file is opened
  read and write.
- **A non-blocking acquire must be able to tell "held" from "cannot open".** Reporting an unopenable
  file as contention skips the work forever.
- **A preview takes an existing lock and never creates one**, so a dry run in a project never
  synced sees no writer and leaves no file.
- **A lock is named by what it protects.** The git cache lock appends `.lock` to the full
  repository cache name (`git/<repo>.lock`, never `with_extension`), so distinct repositories on
  the same host clone and fetch concurrently.

## Instances

| Machine | The lock |
|---|---|
| [`.mars/sync.lock`](../../src/fs/.context/state-machines.md) | OS lock for the whole sync, held by a keepalive field |
| [Plugin output tree](../../src/build/.context/state-machines.md) | OS lock per output identity, in the global cache |
| [Model catalog refresh lock](../../src/models/.context/state-machines.md) | `.models-cache.lock`, taken with `try_acquire` by background refresh and `acquire` by foreground refresh |
| [Probe cache](../../src/models/probes/.context/state-machines.md) | one OS lock per harness, taken with `try_acquire` by the background trigger |
| [Git cache entry](../../src/source/.context/state-machines.md) | per-repo OS lock (`git/<repo>.lock`) beside the clone |
| `.git/mars-exclude.lock` (`src/sync/exclude.rs`) | OS lock in the git common dir serializing `info/exclude` updates |
