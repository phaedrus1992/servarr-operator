# Releasing

release-please makes each release.
It reads the commit messages, keeps a release pull request open, and writes the version and the changelog there.
Nobody writes a version number or a changelog entry by hand.

## Which branch releases when

| Branch | Holds | Releases |
| --- | --- | --- |
| `main` | the current major | on the first day of each month, and on demand |
| `release/N.x` | the previous major | on each push |

Only the highest `release/N.x` branch releases.

To release `main` now, run the `Release main` workflow by hand:

```bash
gh workflow run release-main.yaml
```

A month with no releasing commit has no release pull request, and the run does nothing.

## Commit messages

Each commit message starts with a type: `type(scope): subject`.
The `commit-msg` hook and the `commit-messages` CI job refuse other subjects.
They pass a merge commit and the default subject of `git revert`.

| Type | Changelog section | Version change |
| --- | --- | --- |
| `feat` | Added | minor |
| `fix` | Fixed | patch |
| `revert` | Reverted | patch |
| `perf` | Changed | patch |
| `image` | Image Updates | patch |
| `build` | Dependencies | patch |
| `chore`, `ci`, `docs`, `refactor`, `test`, `style` | hidden | none |

On `release/N.x`, each type shows in the changelog and makes a patch release.
The default `git revert` subject releases nothing, so write `revert: subject`.
The check refuses a `Release-As` footer.

A `!` after the type, or a `BREAKING CHANGE:` footer, makes a new major.
Put the upgrade step for users in that footer.
A release branch refuses a breaking commit.

One commit can list more than one change.
Add one `type: subject` line for each further change at the end of the message body.

## What the workflows do

1. A push updates the release pull request. Each run bumps the CRD chart version there when the CRD templates changed.
2. The monthly run, the manual run, or a push to `release/N.x` waits for the CI run of the pull request, then merges it.
3. release-please then creates the `vX.Y.Z` tag and the GitHub Release.
4. The tag starts `release.yaml`, which builds the binaries and publishes the image and the Helm charts.
5. Only the highest version tag takes the `latest` image tag and the "Latest release" mark.

## When the merge stops

The merge stops when the branch got a commit during the run.
On `release/N.x`, the run for that commit merges the pull request.
On `main`, run the `Release main` workflow again.

The merge also stops when a commit is older than the last release.
release-please reads the history in commit-date order, and stops at the last release.
A commit that is dated before that release, and merged after it, is not in the changelog and does not count for the version.
The workflow run names each such commit.
Check them, then merge the release pull request by hand.
A breaking change among them needs a new commit with its `BREAKING CHANGE:` footer before that merge.
When release-please opens no pull request for such commits, the run warns.
A new commit with one `type: subject` line for each of them releases them.

release-please reads at most 5000 commits since the last release (`commit-search-depth`).
The merge stops when a branch reaches that number.

Renovate does not merge a GHCR image update of another owner on any branch.
A person merges it, because a release needs no person.

## A new major

When `main` releases major N+1, the `Release main` workflow creates `release/N.x` at the last N tag.
It copies the release workflows, scripts, and configs of `main` to that branch.
The older `release/(N-1).x` branch gets no more releases.

## Forward-merge

A push to `release/N.x` merges forward into `main`.
The merge keeps the version values, the changelog, and the release manifest of `main`.
A dependency change in `Cargo.toml`, `Cargo.lock`, or a `Chart.yaml` merges as usual.
Any other conflict stops the workflow, which prints the manual commands.

Fix a bug on `release/N.x` first when the bug exists there.

## The tokens

The release workflows use the `RELEASE_TOKEN` secret, because a tag or a merge from `GITHUB_TOKEN` starts no other workflow.
The token needs write access to contents, pull requests, issues, and workflows, and read access to actions.

The forward-merge uses its own `FORWARD_MERGE_PAT` secret.

## The CRD chart

The CRD chart (`servarr-crds`) has its own version.
release-please sets only its `appVersion`.
`scripts/bump-crd-chart-version.sh` raises that version on the release pull request when `charts/servarr-crds/templates/` changed since the last release.
`main` takes a new minor and `release/N.x` takes a patch, so the two never give one number to two charts.
A version that somebody raised by hand stays.
