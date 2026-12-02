# Design: No CONTRIBUTING.md

Issue: [#715](https://github.com/phaedrus1992/servarr-operator/issues/715)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Current behavior

`docs/contributing.md` already exists. The missing item is a discoverable root `CONTRIBUTING.md` and correct workflow guidance. The current detailed guide says hooks run on every commit even though `.pre-commit-config.yaml` puts them at pre-push. The original issue's size-based branch rule is superseded by `CLAUDE.md`'s milestone rule.

## Document contract

Create a short root `CONTRIBUTING.md` linking to `docs/contributing.md` for tool installation, coverage, and smoke tests. Include these rules directly:

- Choose the base from the issue milestone: `vN.x.y` targets `release/N.x`; the next major targets `main`. Feature size does not override the milestone. Confirm the affected code exists on that branch.
- Install the configured pre-push hook explicitly with `prek install --hook-type pre-push`. Explain that these checks run when pushing; the smoke test is manual and also runs in CI.
- Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, and the tests/coverage described in the detailed guide. `--all-features` here is a check command, not a release build instruction: `test-util` must not enter shipped binaries.
- Preserve merge-commit ancestry for forward merges; do not squash the release branch history.
- Write CHANGELOG entries by hand, including the repository's image-update convention. Version bumps belong to `cargo-release`; never manually edit package versions in Cargo manifests/lockfile.
- Include documentation for user-visible behavior and enough verification evidence for a reviewer to reproduce the result.

Correct the hook-stage and branch-policy statements in the detailed guide. Avoid copying the entire CI job inventory into the root file; link to the current workflow. Link the root contributor file from README. Do not alter repository settings as part of this documentation issue.

## Acceptance

Every relative link resolves. Root and detailed guides agree with `CLAUDE.md`, `.pre-commit-config.yaml`, and the workflow files. A reader can identify the base for a v1.5.0 feature (`release/1.x`) and v2.0.0 fix (`main`) without guessing based on size. Check any stated required-check policy against actual settings, or explicitly describe it as a prerequisite rather than a fact.
