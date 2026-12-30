# Design: automated releases without version milestones

Status: approved on 2026-12-24, not yet implemented.

## Intent

Releases happen on a regular cadence with no roadmap work.
Issue priority alone decides what is next.

## Goals

- One backlog. No version milestones.
- `main` releases each month, and also on demand.
- Commit messages decide the version. A breaking change makes a new major.
- The previous major gets a patch release for each new commit.
- A bug fix starts on the previous major branch when the bug exists there.
- Fixes on that branch merge forward to `main` automatically.

## Non-goals

- Support for more than one previous major.
- Pre-releases.

## Anti-goals

- A release that needs a hand-made version number or changelog.
- A dependency fix on the previous major that gets no release.

## Approaches

| Approach | Trade-off | Result |
| --- | --- | --- |
| Own workflow with git-cliff | Keeps `cargo-release`, but the project owns the release logic | Rejected |
| release-please | Less own code, and a release PR shows each release first | Chosen by the owner |

## Branches

| Branch | Holds | Releases |
| --- | --- | --- |
| `main` | the current major | monthly, or on demand |
| `release/N.x` | the previous major | on each push |

When `main` releases a new major N+1, the workflow cuts `release/N.x` from the last N tag.
The older `release/(N-1).x` branch gets no more releases.

## Workflows

**Main release.**
release-please keeps one release PR open on `main`.
A monthly schedule, and a manual button, merge it after its checks pass.
The merge creates the tag, and the tag starts the current publish workflow.
A month with nothing to release has no release PR, and nothing happens.

**Maintenance release.**
On each push to `release/N.x`, release-please opens its PR with the `always-bump-patch` strategy.
The workflow merges that PR when the checks pass.

**Forward-merge.**
The current workflow stays.
Each patch release changes the version files and the changelog, so those files conflict with `main` each time.
The forward-merge MUST keep the `main` value of each version field, and the `main` copy of `CHANGELOG.md` and the release manifest.
All other lines of `Cargo.toml`, `Cargo.lock`, and `Chart.yaml` merge as usual, so a dependency fix is not lost.
Any other conflict opens a PR, as today.

**Token.**
Actions that run with `GITHUB_TOKEN` do not start other workflows.
release-please MUST use a personal access token or a GitHub App token.
The repository already has `FORWARD_MERGE_PAT`. Its permissions are not checked.

The forward-merge computes its tree from git objects (`scripts/resolve-release-files.sh`).
The job that pushes the merge computes the same tree again, and refuses another one.

**Merge check.**
The merge of a release PR stops when the branch moved during the run, or when a commit is older than the last release.
release-please reads the history in commit-date order, so it misses a commit that is dated before the last release and merged after it.
A person checks such a release and merges it.

## release-please settings

- `release-type: simple`. The `rust` type and the `cargo-workspace` plugin need a version in each crate, and this workspace uses one inherited version (`src/plugins/cargo-workspace.ts:148` at `v17.13.1`).
- `extra-files` updates `Cargo.toml` (`$.workspace.package.version`), `Cargo.lock`, and both `Chart.yaml` files.
- The CRD chart keeps its own version. The current bump script runs on the release PR.
- `changelog-sections`: by default `build`, `chore`, `ci`, and `docs` commits cause no release (`src/util/filter-commits.ts`). Renovate uses `build`. `build` is visible on both kinds of branch. On `release/N.x`, every type is visible.
- Renovate commits for `image-defaults.toml` use the type `image`, with the section "Image Updates" first.

## Commit rules

- A CI check refuses a PR with a commit that is not `type(scope): subject`.
- `type!:` or a `BREAKING CHANGE:` footer makes a new major.
- `feat` makes a minor. All other releasing types make a patch.
- A breaking commit MUST put its upgrade step in the footer.

## Backlog

- All open issues move to one milestone, `Backlog`, because the issue scripts need a milestone.
- The version milestones are closed.
- Work starts from `main`, except a bug that also exists on `release/N.x`.

## Removed

`cargo-release`, `release.toml`, the hand-written changelog rules, and the `[Unreleased]` section.
The project `CLAUDE.md` and `RELEASING.md` change with them.
The hand-written upstream highlights of image updates are dropped.

## Items to check before the build

1. A trial on a fork: `extra-files` updates `Cargo.lock` for the local crates only.
2. `main` finds its last release correctly after a forward-merge brings in patch tags.
3. `scripts/changelog-extract.sh` reads the headings that release-please writes.
4. Branch protection lets the token merge a release PR.

## Cutover

The read-only file server is a breaking change, so it ships in 2.0.0 (owner's choice, 2026-12-24).

1. Finish the file server (#1060) and Cleanuparr rule ownership (#979, #983, #1070) on `release/2.x`.
2. Release 2.0.0 with the current process.
3. Merge `release/2.x` into `main`, then delete `release/2.x`. The workflow creates that name again at 3.0.0.
4. Turn on the new workflows. `release/1.x` is the maintenance branch.
5. Move all other open issues to `Backlog`.

Only the two items in step 1 hold back 2.0.0. No other open issue does.
