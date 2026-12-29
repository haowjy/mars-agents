# Source cache state machines

Package sources are cached under the global cache (`~/.cache/mars/cache`, or `MARS_CACHE_DIR`).
In both machines a cache directory is the state: its presence decides what happens next. The index
of all machines is [state-machines/index.md](../../../.context/state-machines/index.md).

## Git cache entry

A repository in the global cache, cloned and fetched (`git_cli.rs`), and the content directory
exported from it for one commit. The clone under `git/` holds objects and is never read as a
working tree; each commit's files go to their own entry under `archives/` (`<url>@<commit>`,
the same place a GitHub tarball goes), which holds the files in `tree/` and the links left out of
them in `left-out.json`, so a later fetch of another commit cannot change what an
earlier one returned. A per-entry lock is taken first, after a check that the content directory is
already there. The lock file is `<cache_name>.lock` (appending `.lock` to the full entry filename,
never `with_extension`), so repositories on the same host do not share a lock.

```mermaid
stateDiagram-v2
  [*] --> Published: content directory present
  [*] --> Locked: the per-entry lock is taken
  Locked --> Published: another run published it while this one waited
  Locked --> Absent: cache dir missing
  Locked --> Cached: cache dir present
  Absent --> Cloned: git clone, no checkout, depth 1 unless a commit is wanted, no single branch for a tag
  Cached --> CommitAvailable: clone already has commit (git rev-parse --verify)
  Cached --> Fetched: commit absent; shallow forced fetch of tags, pruned to upstream
  Fetched --> CommitAvailable: no sha wanted, or the clone has it, or fetch of the wanted sha succeeds
  Fetched --> Unshallowed: that fetch failed, then a full unshallow
  Unshallowed --> CommitAvailable
  Unshallowed --> FullFetch: the unshallow failed, then a plain fetch
  FullFetch --> CommitAvailable
  Cloned --> Fetched: a sha is wanted and the clone lacks it: same fetch-by-hash path as a warm cache
  Cloned --> CommitAvailable: no sha wanted, or the clone has it
  CommitAvailable --> Exporting: a pinned commit the clone lacks is CommitUnreachable (rev-parse --verify exits 1); else git archive, unpacked into a unique .tmp-* TempDir
  Absent --> Absent: the clone fails, or its server goes silent; what it wrote is removed
  Exporting --> Published: rename into place if absent (publish_archive_entry)
  Exporting --> CommitAvailable: export failed, TempDir dropped; the error is returned as it is, never read as a missing commit
  Published --> [*]: the content directory is returned
```

- **Cold and warm caches acquire a pinned commit the same way**: tags first, then, if the clone still lacks the sha, a fetch by hash (then unshallow, then full). Only a sha that survives that is `CommitUnreachable`; an error from every attempt stays an error. The tag fetch is `--force`: the cache mirrors the remote, so a moved tag is taken, and the resolver keeps a lock's own id.

An instance of [a lazy cache entry](../../../.context/state-machines/lazy-cache-entry.md) and of
[a lease or lock](../../../.context/state-machines/lease-or-lock.md).

- **A silent remote ends the ladder.** From `Absent`, `Cached` or any fetch, `RemoteSilent`
  (`platform/remote_git.rs`) is the result; the next rung would wait for the same server again. A
  clone that failed is removed, so the entry is `Absent` for the next run.
- **The clone's presence is treated as validity.** A process killed in the middle of `git clone`
  leaves a directory that the next run reads as `was_cached` and fetches into. Usually git repairs
  it; nothing detects the case where it does not, and nothing but a human deleting
  `~/.cache/mars/cache/git/<entry>` recovers it. There is no marker for a completed clone. The
  content directory has no such problem: it appears by one rename.
- **The scratch directory is a unique `.tmp-*` `TempDir` in `archives/`.** Both `git_cli::export_commit`
  and `git::fetch_content` publish through `archive::publish_archive_entry`, so concurrent
  processes or a fallback from `archive.rs` to `git_cli.rs` never collide on a shared `.tmp` path
  and need no `archives/<key>.lock`. On error, `TempDir`'s `Drop` cleans it up automatically; a
  hard kill between export and rename leaves a `.tmp-*` directory behind.
- **The export reads the commit and nothing else in the clone.** It runs `git archive`, as GitHub
  does for its tarballs, so `.gitattributes`, `export-ignore` included, and filters come from the exported commit, and
  both ways leave out the same files. `archive.rs` unpacks both and makes no link: it writes each one
  as a copy of what it reaches in the archive, by the rule in `links.rs`, and lists the ones it can't
  copy in `left-out.json`, by path in the repository. Sync reads that list to warn about the items
  they are in (`sync/left_out.rs`). One rename publishes `tree/` and its list, so a process that finds
  one finds the other. A clone made by an older mars still
  has a working tree at some other commit; `checkout-index` in the clone read its attributes and
  wrote CRLF or LFS pointers into a commit that has neither, and the directory is permanent. Reading
  files out of `git/<entry>` instead of the content directory brings back the bug where two
  dependencies on one repository at different versions installed one version's files.
- **The content directory's name shows in paths and errors.** Its readable part comes from the
  credential-free canonical URL; the hash covers the URL as written, so a token never appears in it.
- **`not_an_option` guards every URL, tag and sha.** Removing a call lets a dependency run a
  command through `--upload-pack`.

## Archive cache entry

A GitHub tarball in the global cache: absent, extracting or published (`archive.rs`). Used as a fast path for
the `https://github.com/...` sources `github::repo` accepts. The bytes come from `https://github.com/<owner>/<repo>/archive/<sha>.tar.gz`
(`github.rs`). When GitHub's direct answer is `None` (HTTP `401`, `403` or `404`, which a private repository returns,
`429` after retries, or another failure `git` may get past), `git.rs::fetch_content` falls back to `git_cli::fetch_git_content` so the user's git
credentials are tried and `git_cli` confirms whether the commit truly doesn't exist before returning `CommitUnreachable`
(which `CliAnswers` answers `Missing` and feeds the [source version ladder](../../resolve/.context/state-machines.md)).

```mermaid
stateDiagram-v2
  [*] --> Published: cache path already present
  [*] --> Missing: cache path absent
  Missing --> Downloaded: GET the tarball via shared Agent, up to 3 tries on a timeout, dropped connection, 429 or 5xx
  Missing --> [*]: 401/403/404, 429 after retries, or another refusal git may get past, caller falls back to git_cli
  Downloaded --> Extracting: extract into unique .tmp-* TempDir (publish_archive_entry)
  Extracting --> Published: rename into place if absent
  Extracting --> [*]: extraction error, TempDir dropped
  Published --> [*]
```

An instance of [a lazy cache entry](../../../.context/state-machines/lazy-cache-entry.md) and
[an atomic replace](../../../.context/state-machines/atomic-replace.md).

- **Lock-free unique `.tmp-*` staging.** `publish_archive_entry` creates a unique `TempDir` under
  `archives/`, so concurrent processes or `archive.rs` + `git_cli.rs` fallback never collide and
  require no `archives/<key>.lock`. On error `TempDir::drop` cleans up the directory; a hard kill
  between extraction and publish leaves a `.tmp-*` directory behind.
- **Publish is "if absent", not "replace".** A second process that lost the race drops its copy
  and uses the winner's (`CachePublishResult` in `platform/fs.rs`).
