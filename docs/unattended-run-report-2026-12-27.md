# Unattended run report: 2026-12-27

Branch `unattended/local-main`, base `release/2.x` at `76f214d`. All commits are signed.

## Rules of the run

- One sprint branch, `feat/v2-owner-decisions`, merged into the integration branch after the gate.
- The owner decisions in the last comment of each issue were the designs.
- The live tests ran on a throwaway kind cluster on colima with its own kubeconfig file. The home cluster was not used.
- No composite issue was made, because a guard hook denied the script.

## Work merged

Owner decisions:

- #891: the Transmission RPC whitelist stays on for an app with no credentials.
- #1087: a partial `resources` block takes each absent value from the next layer.
- #1148: a sync into another namespace needs the consent annotation of that namespace.
- #1104: the app status holds a second copy of the Cleanuparr rule record.
- #760: the arm64 override of Subgen is documented.
- #988: quinn is updated past six advisories.

Live tests:

- #1144: the restore flow works against Sonarr 4.0.19.
- #974: Cleanuparr 2.11.3 bootstraps and applies its settings on a fresh install. The smoke test now asserts it.
- Jump host and file server: passed after #1155.
- Also checked on the cluster: #891, #1087, #1148, #1104 and the Subgen CPU image on arm64 (`/status` only, no transcription).

Faults that the live tests found, all fixed:

- #1150: the NetworkPolicy of each app blocked a cluster-wide operator.
- #1151: status writes restarted the reconcile at once.
- #1152: Bazarr rejected the API key of the operator.
- #1155: file server SFTP hung on a node with a high open-file limit. The image is now `1.10.0-r2`.

## Work not done

| Issue | State | Why |
| --- | --- | --- |
| #1153 | Filed, v2.1.0 | A cross-namespace sync needs NetworkPolicies that the user adds by hand. They are documented. |
| #1154 | Filed, v2.1.0 | A second backup can start before the status of the first is seen. |
| #1156 | Filed, v2.1.0 | A refused Cleanuparr account still restarts the reconcile without end. |
| #1147 | Open, v2.1.0 | Automatic Subgen image by architecture. |

## Review of the whole branch

Eleven analyzers ran in each of two runs: semgrep, silent-failure, over-engineering, variant, truth, adversarial, pattern, security, test gap, Rust, and in run 2 shell (run 1 had no shell change).

| Run | Critical | High | Medium | Low | Fixed | Declined | Deferred |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 0 | 6 | 13 | 17 | 24 | 12 | 0 |
| 2 | 0 | 2 | 30 | 24 | 23 | 31 | 2 |

Run 2 did not report fewer findings than run 1, so the review rule stopped the loop.
The branch also grew from 6 to about 17 commits between the runs, and 12 of the run 2 rows are one semgrep rule that reads nested test closures as obfuscation.
The fixes of run 2 had no further review run.
`fp-check` did not run as a skill. Each High finding was checked against the code, and each one was fixed.

One design gap is visible: throttles use `lastTransitionTime` as the time of the last check. Both review runs and the live test hit it.

Semgrep could not parse parts of `controller.rs`, `deployment.rs`, `sync_steps.rs` and `builder_tests.rs`, so those files have partial semgrep cover. Clippy, the tests and the other analyzers cover them.

## Lessons

- `kind load` under a tag that the node already has can keep the old image. Use a new tag for each build.
- A kind node enforces NetworkPolicy and has a very high open-file limit. Both found faults that no unit test or CI job found.
- Server-side apply removes a field that the same manager leaves out, so a second writer needs its own field manager.

## What you must do

1. Read the breaking changes in the changelog: the namespace consent and the Transmission whitelist.
2. Tag `v2.0.0` when you are ready. The run stops before the tag.
3. Decide whether #1151 needs a separate timestamp field for the throttles.
