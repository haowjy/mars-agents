# Workflow Release Model

## Normal CI

`ci.yml` runs on pull requests and pushes to `main`.

- PRs get a non-blocking release-label warning.
- The shared full gate is `scripts/preflight.sh full`.
- The local pre-push hook runs the same full gate before branch pushes.

## PR Body Gate

`pr-body.yml` runs on pull requests: it fires on open, edit, synchronize, reopen,
ready-for-review and label changes. Its changelog step skips drafts; it runs
`python3 scripts/changelog-notes.py validate` on the PR body's `## Changelog`
section, then compares the branch's `CHANGELOG.md` with the base branch's copy:

- A missing or malformed `## Changelog` section fails, naming the line.
- The PR adding content under `## [Unreleased]` fails; removing it passes.
- The PR adding a release heading (`## [X]`, including a second
  `## [Unreleased]`) fails; a typo fix inside a released section passes.

Its `release-branch` job runs on drafts too: a PR to `main` labeled `release:minor` or
`release:major` fails unless its head is a `release/*` branch. Those labels cut a release
on merge, so only a release branch's PR carries them.

The gate is a PR lint: `main` has no required checks, by the owner's choice, so a
red gate warns and doesn't block the merge. A bad body that merges anyway fails
the release's collect step, which names the PR (see the remedy below).

## Auto-Release

`release-on-main.yml` runs on every push to `main` (including merged PR commits),
but it only creates a release when the pushed commit is associated with a PR
that has a `release:*` label.

- `release:patch` or `release:stable` creates the next stable patch release.
- `release:rc` creates the next RC release (`vX.Y.Z-rc.N`).
- `release:skip` skips release.
- Any other `release:*` label defaults to RC release (safe default) and logs a notice.
- If labels conflict (for example `release:stable` + `release:rc`, or stable + unknown `release:*`), RC wins as the safe default.
- Missing `release:*` label defaults to a prerelease (RC).
- Direct pushes to `main` skip release because there is no PR label to inspect.
- `release:skip` in the pushed head commit message also skips release.
- The workflow queries associated PRs via GitHub API and fails immediately if that API call fails.
- PR selection is deterministic: prefer merged PRs targeting `main` whose `merge_commit_sha` equals the trigger SHA; if none, fall back to merged PRs targeting `main`.
- If PR selection remains ambiguous (more than one merged candidate), the workflow fails instead of guessing labels.
- Labels are read only from the selected merged PR.
- Duplicate guard is release-kind aware: a trigger skips when an RC or stable release already carries it, either through its `Release-Trigger` trailer or as an ancestor of a later first-parent `release: v` commit; stable skips only when a stable release carries it (so an RC can still be promoted to stable).
- Release commits include `Release-Trigger: <trigger-sha>` in the commit body for exact trigger tracking.

When release is enabled, the workflow:

1. Computes the next version from `v*` tags.
2. Collects the `## Changelog` section of every merged PR since the last
   `release: v` commit (`scripts/collect-release-notes.sh`) and dry-runs the
   renderer, so a missing or malformed section fails in seconds. The walk is one
   `gh` call per first-parent commit, capped at 200 commits; above the cap it
   fails rather than drop notes.
3. Runs `scripts/preflight.sh full`.
4. Bumps Cargo, PyPI, and npm package versions.
5. Renders the collected notes into `CHANGELOG.md` under
   `## [X.Y.Z] - YYYY-MM-DD` (`scripts/changelog-notes.py render`), replacing
   the `[Unreleased]` promotion. `[Unreleased]` stays an empty anchor; content
   under it fails the render.
6. Commits `release: vX.Y.Z` or `release: vX.Y.Z-rc.N`.
7. Creates and pushes `vX.Y.Z` or `vX.Y.Z-rc.N`.
8. Starts `release.yml` for that tag (`gh workflow run release.yml -f tag=…`).
   Every push uses the workflow token, and a tag it pushes starts no workflow,
   so the job dispatches the publish itself. No personal token is needed.

`release-on-main.yml` only creates release commits/tags and starts `release.yml`.
`release.yml` is the only publish workflow identity, for both auto-release tags
(dispatched with the tag) and manual backfill tags (started by the tag push). npm trusted publishing allows one trusted workflow per package, so all
publish paths converge on `.github/workflows/release.yml`. Its GitHub Release
job extracts the tag's `## [X.Y.Z]` section as the release body, so the notes a
contributor writes in the PR body are the release notes.

Reruns are idempotent by trigger marker:
- If the release tag already exists for the trigger, rerun does not recreate it.
- If the release commit exists but the expected tag is missing (partial success), rerun recreates/pushes the tag and starts `release.yml` for it.
- If the tag exists but `release.yml` never ran for it, start it by hand:
  `gh workflow run release.yml --ref main -f tag=vX.Y.Z`.

If a merged PR's `## Changelog` section is missing or malformed, the collect
step fails before the preflight and names the PR: edit that merged PR body and
re-run the failed job. If the failure is content under `## [Unreleased]` (an old
branch's entry), move that text into the merged PR body, delete it from
`CHANGELOG.md` with a direct push to `main` (direct pushes release nothing), then
re-run the failed job. A range above the 200-commit cap needs a manual release
that carries the notes itself:

```bash
scripts/manually-release.sh patch --no-collect --notes-file notes.md --push
```

A missing or empty `## [X.Y.Z]` section fails only the `GitHub Release` job:
npm, PyPI, and crates.io publish from the build artifacts in their own jobs, so
they can be live already while the GitHub Release and its binaries are missing.
Fix the section with a direct push to `main` (direct pushes release nothing),
then re-run only the failed `GitHub Release` job; its release upsert is
idempotent. That job reads the tag's `CHANGELOG.md`, so the tagged commit must
carry the fix: a tag left on a sectionless release commit needs a new release,
not a re-run.

## Build Jobs

`release.yml` builds everything first, and each publish job (PyPI, npm, crates.io, GitHub
Release) waits for the provenance check and every build. A lost build therefore publishes
nothing. Re-run it with `gh run rerun <run-id> --failed`: that repeats the lost build and the
publish jobs it held back, which use the files the other builds already uploaded. A new
build job goes in the `every-build` list on `pypi-publish`, which the other three reuse.

One job, `build-macos`, makes both Mac binaries and both Mac wheels. GitHub drops a job that
gets no machine within about 15 minutes, and Mac machines run short, so a release asks for
one. It runs on an Intel Mac because GitHub dropped far more of our ARM Mac jobs; the ARM
files are cross-built and are not run before they are published.

The job compiles once per target, both at the same time. maturin builds the wheel, and the
binary that npm and the GitHub Release ship is taken out of that wheel, so all three carry the
same file.

## User docs in the packages

`scripts/stage-user-docs.sh DEST` copies `docs/` without `dev/` and `internals/`. `release.yml`
runs it before each wheel and sdist build (into `wheel-data/data/share/mars-agents/docs`, which
`pyproject.toml` names as maturin's `data` directory) and before each npm platform publish (into
the package's `docs/`, listed in its `files`). The binary finds the folder beside itself or at
`../share/mars-agents/docs`. A new place that builds a wheel or packs an npm platform package
stages the docs first.

## Manual Backfill

`release.yml` also runs on manual `v*` tag pushes, and on a manual dispatch
with a `tag` input naming an existing tag.

Manual tags must point at a valid release commit (stable or RC):

- Cargo and npm versions match the semver tag version.
- Every `npm/@meridian-flow/mars-agents*/package.json` has matching `version` and `optionalDependencies` values for the tag version.
- pyproject version matches PyPI form (`X.Y.Z` stable, `X.Y.ZrcN` for `X.Y.Z-rc.N` tags).
- `CHANGELOG.md` has the semver-tag release section (`## [X.Y.Z] - ...` or `## [X.Y.Z-rc.N] - ...`).
- Commit subject is `release: v<tag-version>`.
- The tagged commit is reachable from the default branch.

Use `scripts/manually-release.sh` for stable manual/backfill release commits. It
collects merged PR notes by default (same walk as CI, so it needs an
authenticated `gh`), takes an optional `--notes-file PATH` rendered after them,
runs the shared preflight, updates versions and renders the changelog, creates
the release commit, and tags the result. `--no-collect` releases from
`--notes-file` alone and then the file must carry every merged PR's notes since
the last release.

`scripts/manually-release.sh` does **not** create RC release commits. Manual RC
backfill requires a pre-existing valid RC release commit and an RC tag push
(`vX.Y.Z-rc.N`) that satisfies `release.yml` provenance checks.
