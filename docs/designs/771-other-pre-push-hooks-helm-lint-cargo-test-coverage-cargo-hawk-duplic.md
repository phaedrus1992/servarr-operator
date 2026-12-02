# Design: Other pre-push hooks (helm-lint, cargo-test-coverage, cargo-hawk) duplicate CI checks

Issue: [#771](https://github.com/phaedrus1992/servarr-operator/issues/771)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Decision

Keep `helm-lint` at pre-push because it is already filtered to `charts/` and checks rendered chart configuration cheaply. Move `cargo-test-coverage` and `cargo-hawk` to the manual stage once their corresponding CI checks are enforced for both `main` and the target release branch. Until enforcement is confirmed, retain their pre-push stages. This is a concrete dependency on the branch-protection work tracked by #770, not permission to weaken the gate early.

## Files and semantics

Edit only the selected hook stages in `.pre-commit-config.yaml`; retain hook IDs, commands, file filters, exclusions, and coverage thresholds. Update `docs/contributing.md` and the root contributor entry point from #715 with the resulting policy and the manual commands `prek run --hook-stage manual cargo-test-coverage --all-files` and `prek run --hook-stage manual cargo-hawk --all-files` when moved.

Do not describe the existing hawk checks as identical: the local hook uses warning severity for unnecessary public surface, while `.github/workflows/ci.yaml` uses error severity. CI remains authoritative. Do not change these severities in this issue. The coverage hook must continue to call `scripts/check-coverage.sh` so aggregate and per-file floors are both checked.

## Enforcement evidence

Before removing either pre-push stage, record the actual required-check names and branch/ruleset settings, not workflow presence or comments. Confirm that a deliberately failing check prevents merge on the release branch. If settings cannot be read or the gate is absent, leave the hook in place and document that the removal is blocked by #770; do not silently claim the optimization shipped.

## Acceptance

Validate the hook YAML with the repository's config lint. Confirm `helm-lint` remains selected for a chart change and not unrelated Rust changes. Confirm both moved hooks remain manually callable. Check CI job commands retain their stricter hawk behavior and both coverage gates. Record warm local hook durations before and after to quantify the benefit without making runtime a fragile test assertion.
