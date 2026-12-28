# Pull requests and releases

Read `.github/PULL_REQUEST_TEMPLATE.md` and fill every section. **Always set a `release:*` label before merging** — no label defaults to a prerelease (RC).

**Write the changelog entry in the PR body's `## Changelog` section, never in
`CHANGELOG.md`.** The release job renders that section into `CHANGELOG.md` under the new
version heading and publishes it as the GitHub Release body; one writer is what keeps two
branches from conflicting on the file. CI validates the section when the body or branch
changes, and `pr-body.yml` refuses a PR that adds content under `## [Unreleased]` or a
release heading to `CHANGELOG.md`. Check it locally with
`python3 scripts/changelog-notes.py validate --notes-file pr-body.md`.

The bump tracks breakage, not size: a change that does not break existing behaviour is a patch,
however much it adds.

| Label | Effect |
|---|---|
| `release:patch` / `release:stable` | Stable patch bump: features and fixes that break nothing |
| `release:minor` | Minor bump: breaks existing behaviour, config, or on-disk state |
| `release:major` | Major bump: breaks existing behaviour, config, or on-disk state |
| `release:rc` | Prerelease |
| `release:skip` | No release |

**Minor and major releases collect on `release/v<X>.<Y>.0`.** Every PR merged to `main`
with `release:minor`/`release:major` cuts its own release, so a minor or major change goes
to the open release branch (create it from `main` if none is open), and only that branch's
PR to `main` carries the label. Patch-level changes merge to `main` on their own. Follow
meridian-cli's [release-branch procedure](https://github.com/haowjy/meridian-cli/blob/main/docs/releasing.md#minor-and-major-releases-collect-on-a-release-branch)
for the steps: part PRs, the combined changelog, and who merges what.

A draft release PR isn't ready to review. Mark it ready once every change on it has landed, its
whole-change review is resolved and CI is green. Then ask Jimmy whether to release: other minor
or major changes may still be headed for the branch, so never decide on your own that yours is
the last. Once he says so, the agent leading the release merges it to `main` itself. Jimmy
already approved each change that crosses a boundary before it started, so the merge needs no
second approval.

## Releasing

CI-owned. Never manually `git tag` or edit version numbers. PR with `release:*` label lands on `main` → CI bumps version, renders changelog, commits, tags, and publishes to PyPI/npm/crates.io.

Approval for a big change is Jimmy's own words, quoted in its issue or PR; another
agent's report of it doesn't count. Before a merge, CI
is green, the regressions the change could cause are exercised on the real system (`/testing`), and the PR body is reread
against the final diff, with evidence from the commit being merged. A big fix or refactor
also needs an independent review. A merge can release, so take the label with care:
`release:patch` publishes to users, and a change with no user effect takes `release:skip`.

**A release run that lost a job.** Nothing is published until every build has succeeded. When
GitHub drops a build ("The job was not acquired by Runner of type hosted"), run
`gh run rerun <run-id> --failed`: it repeats that build, then publishes everywhere. The same
command finishes a run whose publish job failed; the channels that already have the version
are left as they are.

**A release run GitHub will not finish.** When `release.yml` fails on GitHub's side (artifact
upload errors during an incident) and the run then stays `in_progress`, it can be neither
cancelled nor re-run, and its tag is published nowhere. Do not move the tag. Merge the next
patch PR with `release:patch`: CI cuts the next version from the same `main`, and that release
carries everything the lost one had. Say in that PR's `## Changelog` which version it stands
in for. `v0.30.0` is such a tag: 0.30.1 is its first published build.

**Direct push ≠ release.** A push to `main` triggers a release only when the pushed commit is the merge of a PR labeled `release:*`. `release-on-main.yml` looks up the trigger commit's PR (`/commits/{sha}/pulls`); finding none, it sets `should_release=false` and runs CI only — no bump, no tag. Docs and other no-ceremony work can go straight to `main`.

`CHANGELOG.md` `[Unreleased]` is only an empty anchor. The release collects PR
notes since the last `release: v` commit, including skipped or failed releases.

**Note:** `mars version` is for prompt packages only. For mars-agents itself, use the CI release flow. See `.github/workflows/README.md` for the step order, the manual backfill path, and the remedy when a merged PR body fails the notes gate.
