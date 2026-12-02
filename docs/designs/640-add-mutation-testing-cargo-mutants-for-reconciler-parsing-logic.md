# Design: Add mutation testing (cargo-mutants) for reconciler/parsing logic

Issue: [#640](https://github.com/phaedrus1992/servarr-operator/issues/640)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Scope and execution contract

Add `.cargo/mutants.toml` and a manual workflow `.github/workflows/mutation.yaml`. The first version is opt-in through `workflow_dispatch`, with `contents: read`, no repository secrets, checkout credentials disabled, and a 90-minute job cap. It is not a required PR check. Pin the cargo-mutants release used by local and CI instructions to the same tested version; commit that literal version with the workflow rather than installing floating `latest`.

Use `examine_globs` for `crates/servarr-operator/src/controller.rs`, `crates/servarr-operator/src/controller/**/*.rs`, `crates/servarr-crds/src/v1alpha1/spec.rs`, and `crates/servarr-crds/src/v1alpha1/app_config.rs`. Exclude generated code and test-only fixture sources; do not exclude difficult production branches merely to improve the score. Confirm the selected list with `cargo mutants --list` before the expensive run. The selection must contain real mutation candidates and remain bounded after module extractions.

Run the unmodified baseline; a failing baseline aborts the run and is an infrastructure/test failure, not a surviving mutant. Set `timeout_multiplier = 5` and an explicit build timeout of 600 seconds; report timeouts separately. Use cargo-mutants' copied-workspace mode so interruption cannot leave the developer's source mutated. Preserve the workspace's locked dependencies and ordinary test selection. Do not use production clusters for mutation tests.

## Results contract

Always upload the run's output directory, logs, revision, toolchain, selected file list, and tool version even when mutants survive or the job fails. Keep CI failure visible; nonblocking means the workflow is not a required check, not `|| true`. Commit a small `docs/testing/mutation-baseline.md` inventory with counts for caught, missed, timeout, unviable, and manually verified equivalent mutants. Every equivalence claim identifies the mutation and reason. Surviving non-equivalent mutants become concrete assertion improvements; no percentage gate is added in this issue.

## Acceptance

A local documented command and the manual workflow select the same scope. A known weak assertion can produce a missed mutant and strengthening it catches that mutant. Baseline failure, timeout, and surviving-mutant runs retain artifacts. Reruns operate on clean source and disclose interrupted/incomplete results. Validate workflow YAML and the tool's configuration parser; do not require a full mutation run on every docs edit.

References: [file filtering](https://mutants.rs/skip_files.html), [timeout semantics](https://mutants.rs/timeouts.html).
