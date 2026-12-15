# Unattended run report: 2026-12-14

The run used the integration branch `unattended/local-main`, based on `release/1.x`, for milestone `v1.5.0`.
All commits on the branch are signed.
Nothing from this branch is pushed.

## Rules of the run

- One branch for each sprint.
- The full gate (format, clippy with no warnings, workspace tests) passed before each local merge.
- A review of each sprint branch before its merge.
- No feature gates were necessary.
- The user ended the run after sprint 4.

## Work merged

An earlier part of the same run merged through PR 946.

Houndarr and cross-app sync:

- #921: Houndarr batch size, hourly cap, and Sonarr search mode in `searchDefaults`.
- #777: a failed sync names each instance.
- #865: a test checks that every app type has a README row and an example.
- #715: `CONTRIBUTING.md`.

Errors and names:

- #858: explicit arms for the Transmission credential fallback.
- #855: the health probe states that it ran without the admin credentials.
- #854: Kubernetes errors have named classes in tenant conditions.
- #875: an app with no name is an error.

Sync and stack robustness:

- #931: one refused child app no longer stops the `MediaStack`.
- #926: Prowlarr and Seerr sync keep a registration when an app cannot be read, and report each failure.
- #928: SDK calls have a timeout and a named error, and missed deletes remove their metrics.
- #881: the image table of the install guide is generated and checked by CI.

Transmission:

- #888: user settings go on top of the operator defaults.
- #917: user settings have effect after the image writes its own values.
- #942: the new `RpcAuthEnforced` condition.
- #886: verified fixed in a real container.
- `peerPort` now reaches the daemon. This had no issue.

## Work not done

| Issue | State | Why |
| --- | --- | --- |
| #936 | Partly done, blocked | The SDK crates read bodies with no limit. Owner decision. |
| #891 | Blocked | Owner decision on the whitelist default. |
| #867 | Blocked | Needs the configs and the goal. |
| #842, #790, #385 | Blocked | A new app type needs a design. |
| #791 | Blocked | Needs a check on the live cluster. |
| #775 | Blocked | Needs contact with an upstream maintainer. |
| #652, #609, #489 | Blocked | Needs an architecture or design decision. |
| #420 | Blocked | Scope overlaps Cleanuparr. |
| #947 | Filed, open | A failed settings re-apply is not reported. |
| #948 | Filed, open | randomOnStart breaks the fixed peer port; the webhook rejection needs a design. |
| #939, #933, #924, #919, #853, #792, #786, #785, #771, #760, #745, #658, #651, #640, #548, #525, #493, #466, #945, #943, #897, #878 | Open, not started | The run ended. |

#939 (changelog highlights) must be done before the v1.5.0 release.

## Review of the whole branch

A strict review ran over the whole branch after the last sprint merge, and its fixes merged as `3115f33`.
Five analyzers ran, all with status ok: overengineering-reviewer, property-test-gap-finder, security-audit, semgrep-scanner, and variant-bug-hunter.
silent-failure-hunter did not run.
The variant-bug-hunter searched the "unread body treated as success" pattern across the crates, which covers the same concern.
It found the two cases that matter: sabnzbd.rs:109 and tautulli.rs:43.

The merge produced 21 findings: 0 P0, 2 P1, and 19 P2.

Fixed: 17 findings, one commit each.
The P1 was the settings merge precedence in configmap/transmission.rs:52, now covered by a property test (6bbeb21) with its regression case saved (950fac7).
The other fixes cover missing ids that defaulted to 0, response bodies that were never read, a rotated API key that was never pushed, a panic in a function that returns a Result, a webhook denial matched by substring, and four property-test gaps.
The sdk.rs error-mapping layer was removed as overengineering (4a311ec).

Dismissed: 4 findings in 3 items.

- bounded_body.rs:3 — the SDK body limit is tracked by open issue #936.
- troubleshooting.md:330 and :386 — the operator builds in-cluster `http://` URLs itself, so the docs match the code.
- cross_app.rs:101 — Houndarr searchDefaults apply only at registration. This is documented at docs/configuration.md:1252-1254 and tracked by open issue #924.

Filed: #948 — randomOnStart makes Transmission pick a new port at each start, so the Service, NetworkPolicy, and host port keep a fixed port that peers cannot reach.
The docs caveat landed in f1285f8; the webhook rejection is the issue's scope.

The full gate passed on the final commit: fmt clean, clippy with no warnings, and the workspace tests all ok.

## Lessons

- `session-set` of Transmission answers `success` and ignores the authentication keys. A mock server cannot show this, and a container did.
- A test against a mock that answers `success` kept a no-op credential sync green.
- The reviews of each sprint found real defects after a green gate. Keep them.
- A change to a Transmission script needs a run against the pinned image.

## What the user must do

1. Say whether to push `unattended/local-main` and open the PR to `release/1.x`.
2. Forward-merge `release/1.x` to `main`. The automatic run failed on a conflict.
3. After the forward-merge, reopen #897, because a commit message closes it.
4. Check that #891 stays open.
5. Answer the open questions on the blocked issues.
