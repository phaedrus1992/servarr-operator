# Mutation testing baseline

This file records the cargo-mutants baseline for the reconciler and the CRD-parsing modules.
It is the inventory that issue #640 asked for: what the first run caught, what it missed, what timed out, what did not compile, and which surviving mutants were checked by hand and set aside as equivalent.
The baseline is a reference point, not a gate.
No merge waits on a mutation score.

The design is in `docs/designs/640-add-mutation-testing-cargo-mutants-for-reconciler-parsing-logic.md`.

## Scope

Mutation testing runs over the files listed in `.cargo/mutants.toml`, under `examine_globs`:

- `crates/servarr-operator/src/controller.rs`
- `crates/servarr-operator/src/controller/**/*.rs`
- `crates/servarr-crds/src/v1alpha1/spec.rs`
- `crates/servarr-crds/src/v1alpha1/app_config.rs`

These are the highest-risk paths: the reconcile loop and the CRD parsing and default logic.
A line-coverage test can pass while a vacuous assertion hides behind it.
Mutation testing asks a different question: if a line of production logic changes, does any test notice?

The full workspace is out of scope.
A whole-workspace run is slow and mostly redundant once these modules are covered.
Test-only sources (`*_tests.rs`) are not in the list, and cargo-mutants does not mutate `#[cfg(test)]` code, so they stay out of the run without an exclude entry.

The scope selects 1256 mutants at the pinned tool version.

## How the scope is chosen

The scope lives in one place, `.cargo/mutants.toml`.
The local runner and the CI workflow both read it, so they select the same files.

The command-line `--file` (`-f`) flag and the config's `examine_globs` are combined as a union.
A `-f` flag adds files to the set.
It does not narrow the set.
To run a subset, use `--exclude`, or edit the config.

A glob that contains a slash matches the whole path.
A glob without a slash matches the file name at any depth.
In both forms `*` does not cross a path separator.
So `controller/**/*.rs` matches the files under the `controller/` directory, and `controller.rs` matches only that one file.

## How to run it

Locally, from the repository root:

```bash
scripts/mutation-test.sh
```

The script passes `--build-timeout 600`, which is a command-line flag and not a config key.
It writes results to `mutants.out/` by default.
Use `-o DIR` to write to `DIR/mutants.out` instead.
Any other argument is passed through to cargo-mutants, so `scripts/mutation-test.sh --baseline skip` skips the unmutated baseline check.

In CI, run the **Mutation Testing** workflow (`.github/workflows/mutation.yaml`).
It is opt-in through `workflow_dispatch` and on a weekly schedule.
It is not a required check, so a surviving mutant turns the job red without blocking a merge.

The tool version is pinned to 27.1.0 in both the script and the workflow.
A new cargo-mutants release can change how mutants are generated, which invalidates a baseline comparison.
Bump the version deliberately, then re-triage the baseline.

## Reading the results

Each run writes a `mutants.out/` directory.
The files that matter:

- `caught.txt` — mutants a test caught. This is the good result.
- `missed.txt` — mutants that survived, because no test noticed the change.
- `timeout.txt` — mutants that ran past the timeout.
- `unviable.txt` — mutants that did not compile, so no test could run on them.
- `outcomes.json` — the full structured result, one entry per mutant.

A mutant that survives is not automatically a bug.
Some mutations do not change observable behavior, and those are equivalent mutants.
The next section records which survivors were checked by hand.

## Baseline inventory

The local baseline covers the CRD parsing subset, `spec.rs` and `app_config.rs`.
That subset selects 36 mutants at cargo-mutants 27.1.0.
The full scope adds the controller and selects 1256 mutants.
The full scope runs through the CI workflow, and its baseline is pending the first workflow run.

The table shows the first run and the run after the survivors were fixed.

| Outcome | First run | After fixing | Notes |
| --- | --- | --- | --- |
| Caught | 12 | 32 | A test failed on the mutant. |
| Missed (survived) | 20 | 0 | All 20 were real test gaps, fixed below. |
| Timeout | 0 | 0 | None ran past `timeout_multiplier` (5x baseline). |
| Unviable | 4 | 4 | Did not compile. Not a test gap. |
| Total | 36 | 36 | |

No survivor in the first run was equivalent.
Each of the 20 was a real gap in the test suite, and a new test now catches it.
The gap-fix table below names the test for each group.

### Unviable mutants

An unviable mutant does not compile, so it is not a test gap.
The CRD subset has four, all at `spec.rs:186`, the `AppType::schema_name` body.
cargo-mutants replaces the body with `Cow::Borrowed("")` and three other `Cow` forms.
The file names the type only as `std::borrow::Cow` in the signature, with no `use` import.
So the bare `Cow` path in the replacement fails with `E0433`, cannot find type `Cow`.
The four are identical in both runs and need no action.

The common shapes in this codebase:

- Replacing a function that returns `Result<_, Error>` with `Ok(Default::default())`, where the error type has no `Default`.
- Replacing a `&&` with `||` where the two sides have different types.
- Replacing a `BoxFuture` return with a bare constructor that does not type-check.
- Replacing a body with a path whose type is not imported, as in the `Cow` case above.

These are listed in `unviable.txt`.

### Equivalent mutants

An equivalent mutant changes the code but not the observable behavior, so no test can catch it.
Each entry below names the mutation and the reason it is equivalent.
A survivor that is not on this list is a real test gap, and the fix is a stronger assertion.

None in the CRD subset.
All 20 survivors in the first run were real test gaps, and each is fixed below.
The controller scope may add equivalent mutants when the workflow first runs it.

## Weak-assertion demonstration

Issue #640 asked for one worked example: a weak assertion that lets a mutant survive, then a stronger assertion that catches it.
This section records that example so the pattern is clear for the next survivor.

The target is `ServarrApp::bootstrap_pending` in `spec.rs`.
It decides whether the Cleanuparr first-run bootstrap is still pending, and the operator uses it to restrict ingress (#973).

```rust
pub fn bootstrap_pending(&self) -> bool {
    if self.spec.app != AppType::Cleanuparr || self.spec.admin_credentials.is_none() {
        return false;
    }
    let ready = self.status.as_ref().is_some_and(|status| {
        status.conditions.iter().any(|c| {
            c.condition_type == super::status::condition_types::BOOTSTRAP_READY
                && c.status == "True"
        })
    });
    !ready
}
```

The first run produced eight survivors in this function.
Each one changes a branch, and no test noticed.

| Mutant | Change | Why it survives |
| --- | --- | --- |
| `replace -> bool with true` | body becomes `true` | no test calls the function |
| `replace -> bool with false` | body becomes `false` | no test calls the function |
| `replace != with ==` (line 322) | `app != Cleanuparr` becomes `app == Cleanuparr` | the guard branch is never exercised |
| `replace \|\| with &&` (line 322) | the guard `||` becomes `&&` | the guard branch is never exercised |
| `replace == with !=` (line 327) | the condition-type check becomes `!=` | the condition scan is never exercised |
| `replace && with \|\|` (line 328) | the condition `&&` becomes `\|\|` | the condition scan is never exercised |
| `replace == with !=` (line 328) | the status check becomes `!=` | the condition scan is never exercised |
| `delete !` (line 331) | `!ready` becomes `ready` | the return value is never asserted |

The root cause is one weak assertion: no test called `bootstrap_pending` at all.
A single missing call lets all eight mutants survive.

The fix is one test, `bootstrap_pending_tracks_cleanuparr_first_run` in `spec_tests.rs`.
It builds five `ServarrApp` values and asserts the result of each branch.

| Case | Input | Expected |
| --- | --- | --- |
| Not Cleanuparr | `app: Sonarr` | `false` |
| Cleanuparr, no credentials | `admin_credentials: None` | `false` |
| Cleanuparr, credentials, no status | `status: None` | `true` |
| Cleanuparr, credentials, condition `False` | condition status `False` | `true` |
| Cleanuparr, credentials, condition `True` | condition status `True` | `false` |

The second run caught all eight mutants.
The `missed.txt` count went from 20 to 0.

### Gap-fix table

Each survivor group from the first run and the test that now catches it.

| Mutant group | Count | Test |
| --- | --- | --- |
| `bootstrap_pending` branches | 8 | `bootstrap_pending_tracks_cleanuparr_first_run` |
| `default_random_low` / `default_random_high` | 6 | `peer_port_config_defaults_random_range` |
| `default_sftp_chroot` | 2 | `ssh_bastion_config_defaults_sftp_chroot_to_user_home` |
| `default_settings` | 1 | `transmission_config_defaults_settings_to_an_empty_object` |
| `json_object_schema` | 1 | `transmission_settings_schema_preserves_unknown_fields` |
| `inline_schema` | 1 | `app_type_schema_is_inlined_in_spec` |
| `nullable_app_config_schema` | 1 | `app_config_schema_is_nullable` |
| Total | 20 | |

## Re-running

A re-run starts from clean source.
cargo-mutants copies the workspace to a temporary directory, applies each mutation there, and leaves the working tree untouched.
Do not edit the tree while a run is in progress.

If a run is interrupted, the `mutants.out/` directory holds the results up to that point.
Report the run as incomplete, and give the counts for the part that finished.
Do not present a partial count as a full one.
