# Automated Releases Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.
> Do not use superpowers:subagent-driven-development.
> Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `main` releases monthly and on demand, and the previous major releases on each push, with versions from commit messages.

**Architecture:** release-please keeps a release PR on each release branch.
Workflows decide when to merge it.
The current tag-triggered publish workflow stays.

**Tech Stack:** GitHub Actions, release-please `v17.13.1` through `googleapis/release-please-action@27f1e904f8f8f51ba798e71484ab92895a74d0dc` (`v5.0.4`), bash.

**Spec:** `docs/superpowers/specs/2026-12-24-automated-releases-design.md`

**Starts after 2.0.0 is released.** Task 1 can run earlier.

## Global Constraints

- No version number or changelog is written by hand.
- `main` releases monthly and on demand. `release/N.x` releases on each push.
- A breaking change (`type!:` or a `BREAKING CHANGE:` footer) makes a new major.
- Actions that start other workflows use a token other than `GITHUB_TOKEN`.
- Pin each action to a SHA with a version comment. Run `actionlint` and `zizmor`.
- A shell script has a `_test.sh` file, `set -euo pipefail`, and passes `shellcheck` and `shfmt`.

## Review Focus

1. A patch on `release/1.x` bumps a dependency: the version forward-merge keeps the dependency bump on `main` (Task 5).
2. The monthly job runs while the release PR has a red check: nothing merges, and the job fails (Task 3).
3. A breaking commit reaches `release/N.x`: the check refuses it (Task 1).
4. A month holds only `ci` and `docs` commits: no release, and the job passes (Task 3).
5. Two pushes reach `release/N.x` within one run: both changes get released, and no tag is made twice (Task 4).

---

### Task 1: Commit message check

**Files:**
- Create: `scripts/check-commit-messages.sh`, `scripts/check-commit-messages_test.sh`
- Modify: `.github/workflows/ci.yaml`, `.pre-commit-config.yaml` (a `commit-msg` hook)

**Interfaces:**
- Produces: `check-commit-messages.sh --range <base>..<head> [--forbid-breaking]` and `check-commit-messages.sh --file <msgfile>`. Exit 1 names each bad commit and the fix.

Accepted subjects: `^(feat|fix|perf|build|image|refactor|test|docs|ci|chore|style|revert)(\([a-z0-9._-]+\))?!?: .+`.
Merge commits and `Revert "` subjects pass.

- [ ] **Step 1:** Write tests: a good subject passes, `Update stuff` fails, a merge commit passes, `feat!: x` fails with `--forbid-breaking`, a `BREAKING CHANGE:` footer fails with `--forbid-breaking`, and an empty range passes.
- [ ] **Step 2:** Run `bash scripts/check-commit-messages_test.sh`. Expected: FAIL.
- [ ] **Step 3:** Write the script. Add the hook. Add the CI job: the range is `origin/<default>..HEAD` on a topic branch, and `--forbid-breaking` applies on a branch from `release/*`.
- [ ] **Step 4:** Run the test. Expected: PASS.
- [ ] **Step 5:** Commit `ci: refuse a commit message that release-please cannot read`.

### Task 2: release-please configuration

**Files:**
- Create: `release-please-config.json`, `release-please-config.maintenance.json`, `.release-please-manifest.json`
- Modify: `crates/servarr-operator/Cargo.toml` (remove `[package.metadata.release]`), `scripts/bump-crd-chart-version.sh` and its test, `scripts/changelog-extract.sh`, `CHANGELOG.md`
- Delete: `release.toml`

**Interfaces:**
- Produces: the two config files. `bump-crd-chart-version.sh` reads `PREV_VERSION` from the manifest of the base branch.

Both configs: one package `.`, `release-type: simple`, `include-component-in-tag: false`, and `extra-files` for `$.workspace.package.version` in `Cargo.toml`, the local packages in `Cargo.lock`, and `version` and `appVersion` of the operator chart and `appVersion` of the CRD chart.

`changelog-sections`, in order: `image` "Image Updates", `feat` "Added", `fix` "Fixed", `perf` "Changed", `build` "Dependencies". `chore`, `ci`, `docs`, `refactor`, `test`, `style` are hidden in the main config and visible in the maintenance config.
The maintenance config adds `"versioning": "always-bump-patch"`.
The manifest starts at `{".": "2.0.0"}` on `main` and at the last 1.x tag on `release/1.x`.

- [ ] **Step 1:** Add a test to `changelog-extract.sh --self-check`: it reads `## [2.1.0](https://example/compare) (2027-01-01)`.
- [ ] **Step 2:** Add tests to `bump-crd-chart-version_test.sh` for `PREV_VERSION` from the manifest.
- [ ] **Step 3:** Make the changes. Remove the `[Unreleased]` section and its two markers.
- [ ] **Step 4:** Run both tests. Expected: PASS.
- [ ] **Step 5:** Trial on a throwaway fork. Push `fix:`, `feat:`, `build:`, and `feat!:` commits, and run `release-please release-pr --dry-run`. Expected: the versions 2.0.1, 2.1.0, 2.0.1, 3.0.0, only local crates changed in `Cargo.lock`, and no stray `version.txt`. **If a check fails, stop and ask the owner.** Delete the fork afterwards.
- [ ] **Step 6:** Commit `build: configure release-please in place of cargo-release`.

### Task 3: Main release workflow

**Files:**
- Create: `.github/workflows/release-main.yaml`, `scripts/merge-release-pr.sh`, `scripts/merge-release-pr_test.sh`
- Modify: `.github/workflows/release.yaml` (the error text that names `cargo-release`)

**Interfaces:**
- Produces: `merge-release-pr.sh <branch>`. It finds the open release PR of the branch, waits for its checks, and merges it at the checked head (`--match-head-commit`). No PR: exit 0 with a notice. A failed check: exit 1.

Triggers: `push` to `main` (update the PR and tag a merged one), `schedule: "0 12 1 * *"` and `workflow_dispatch` (run the script).

- [ ] **Step 1:** Write tests with a stub `gh`: no PR, green PR, red check, and a head that moved.
- [ ] **Step 2:** Run the test. Expected: FAIL.
- [ ] **Step 3:** Write the script and the workflow. The token is the secret `RELEASE_TOKEN`.
- [ ] **Step 4:** Run the test, `actionlint`, and `zizmor`. Expected: PASS.
- [ ] **Step 5:** Commit `ci: release main monthly and on demand`.

### Task 4: Maintenance release and the branch cut

**Files:**
- Create: `.github/workflows/release-maintenance.yaml`, `scripts/cut-maintenance-branch.sh`, `scripts/cut-maintenance-branch_test.sh`
- Modify: `.github/workflows/release-main.yaml`

**Interfaces:**
- Consumes: `merge-release-pr.sh`.
- Produces: `cut-maintenance-branch.sh <new-version> <previous-tag>`. When the major rose, it creates `release/<old-major>.x` at `<previous-tag>`, then commits the workflow, the scripts, and the configs from `main`, and the manifest at the old version. A branch that exists: exit 0.

`release-maintenance.yaml` runs on push to `release/*.x`, with the maintenance config and `concurrency: release-${{ github.ref }}` without cancel. It releases only when the branch is the highest `release/N.x`.

- [ ] **Step 1:** Write tests in a scratch repository: minor release cuts nothing, major release cuts the branch, a second run changes nothing.
- [ ] **Step 2:** Run the test. Expected: FAIL.
- [ ] **Step 3:** Write the script and the workflow.
- [ ] **Step 4:** Run the test, `actionlint`, and `zizmor`. Expected: PASS.
- [ ] **Step 5:** Commit `ci: release the previous major on each push`.

### Task 5: Forward-merge keeps the version values of the target

**Files:**
- Create: `scripts/resolve-release-files.sh`, `scripts/resolve-release-files_test.sh`
- Modify: `.github/workflows/forward-merge-release.yml`

**Interfaces:**
- Produces: `resolve-release-files.sh`, run during a conflicted merge. It exits 0 when no conflict stays, else 1 with the file names.

For `Cargo.toml`, `Cargo.lock`, and each `Chart.yaml`: put the target's version values into the base and source copies, then run `git merge-file` on the three.
For `CHANGELOG.md` and `.release-please-manifest.json`: keep the target copy.

- [ ] **Step 1:** Write tests in a scratch repository: a version-only conflict resolves, a dependency bump on the source side survives, a real code conflict stays.
- [ ] **Step 2:** Run the test. Expected: FAIL.
- [ ] **Step 3:** Write the script. Call it in both merge places of the workflow before the job halts.
- [ ] **Step 4:** Run the test. Expected: PASS.
- [ ] **Step 5:** Commit `ci: forward-merge across patch releases`.

### Task 6: Renovate image commits

**Files:**
- Modify: `.github/renovate.json5`

- [ ] **Step 1:** Add a package rule for `image-defaults.toml` with `semanticCommitType: "image"`.
- [ ] **Step 2:** Run `npx --yes --package renovate@<current pinned> renovate-config-validator`, as the existing hook does. Expected: PASS.
- [ ] **Step 3:** Commit `build(renovate): mark image updates for the changelog`.

### Task 7: Docs, backlog, and cutover

**Files:**
- Modify: `RELEASING.md`, `CLAUDE.md`, `CONTRIBUTING.md`, `docs/contributing.md`

- [ ] **Step 1:** Rewrite the release docs. In `CLAUDE.md`, replace the version, changelog, and milestone branch rules. State the rule: fix a bug on `release/N.x` first when it exists there.
- [ ] **Step 2:** Commit `docs: describe the automated releases`.
- [ ] **Step 3 (needs the owner):** Create the `RELEASE_TOKEN` secret with contents and pull request write access. Check that branch protection lets it merge.
- [ ] **Step 4:** Merge `release/2.x` into `main`, then delete `release/2.x`.
- [ ] **Step 5:** Copy the maintenance workflow, scripts, config, and manifest to `release/1.x`.
- [ ] **Step 6:** Create the milestone `Backlog`, move the open issues into it, and close the version milestones.
- [ ] **Step 7:** Start `release-main.yaml` by hand. Expected: a release PR or a "nothing to release" notice.
