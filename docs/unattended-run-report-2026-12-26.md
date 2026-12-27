# Unattended run report: 2026-12-26

The work is on the local branch `unattended/local-main`, from `release/2.x` at `e12320a`.
The full gate passed on the final code: format, clippy, tests, doc tests, CRD drift, Helm lint and unit tests, script tests, actionlint, zizmor and shellcheck.

## Rules of the run

- Each sprint had its own branch.
- The repository gate (format, clippy with warnings as errors, all tests) ran before each merge.
- Each sprint had a local review with up to three runs.
- Nothing was pushed and no pull request was opened during the run.
- The signer refused twice, so the commits after `1887cb9` were unsigned until the wrap-up.

## Work merged

### Cleanuparr rules, settings and bootstrap

- #1020 Share the code that the Houndarr and Cleanuparr bootstraps duplicate
- #1070 rule_ownership.rs is not in the module tree
- #1105 Cleanuparr rules: open review items of sprint 1103
- #1110 Cleanuparr forgets it made the account after a second failed pass
- #1130 Sync report gaps: notes lost on early errors, and cleanup ignores the primary rule
- #1133 Cleanuparr, Maintainerr and Prowlarr failures still read 'operation rejected by API'
- #979 Cleanuparr rules: turn off or remove rules that leave the spec
- #983 Integrate rule ownership tracking into Cleanuparr rule sync

### Houndarr

- #1019 Lost-update window of Houndarr and *arr writes is not documented
- #1025 Houndarr sync hides why it failed or dropped a mapping
- #1027 Tidy the Houndarr bootstrap module and two test modules
- #1044 Houndarr: a rename plus a URL change registers a duplicate instance
- #1050 Houndarr: tests do not catch a broken identity match or credential check
- #1056 Houndarr login and readback errors are logged as 'operation rejected by API'
- #1085 houndarr: rename with a new URL leaves the old instance unreported
- #1121 Share the Houndarr non-success response handling
- #998 Split files that are over the module budget: houndarr.rs, controller.rs, sync_steps.rs

### Syncs between apps

- #1086 maintainerr: a second Seerr or Tautulli is skipped silently
- #1116 One reconcile pass drops the Prowlarr finalizer when it adds the Seerr finalizer
- #1117 Split check_api_health, sync_maintainerr_servers and sync_bazarr_apps and test them
- #1118 A failed ServarrApp list skips a cleanup finalizer without a requeue
- #1122 Bazarr, Plex and Jellyfin syncs drop an extra instance without a report
- #1123 Maintainerr and Bazarr report a synced condition while they skip apps
- #1125 Tidy the sync and health modules after the split
- #1127 The admin sync sends an empty API key when the app has none
- #1129 Subgen sync across namespaces points the pod at a Secret it cannot read
- #1134 Split the MediaStack reconcile and sync_prowlarr_apps by concern
- #1135 Cleanup does not see a Prowlarr or Seerr of another namespace
- #1136 Replace the two Seerr server traits with one enum
- #1138 Read the sync instances of a finalizer check from a cache

### Security and input checks

- #1032 Download-loop state keys every uid-less app on an empty string
- #1033 A refused redirect doesn't say why
- #1035 Tighten the deletion-skip tests and the allowedPaths docs
- #1045 A long bootstrap retry delays the whole reconcile of an app
- #1062 Reject empty path segments in ignoredRootDirs and NfsMount.path
- #1084 webhook: PVC, NFS and MediaStack quantities are not validated
- #1109 Reject empty admin credentials in every Secret reader
- #1112 Retry-After parse accepts a leading plus sign
- #1119 A failed admin Secret read skips the checksum rollout with only a log line
- #1126 The bootstrap message for an empty admin credential does not name the Secret or the key
- #1128 The cosign verify identity accepts a signature from any ref
- #1131 Path checks: mountPath allows empty parts, and stack NFS errors name the child field
- #1132 MediaStack reconcile: refused stack loses its status, relative NFS media paths, large reconcile
- #1140 Two more calls do not follow the login rate-limit hold
- #957 Validate rendered chart manifests in CI (kubeconform, kube-linter, ct)

### CI, build and chart

- #1043 Add LCOV coverage for Python
- #1047 gen-fork-ci.py: close two parsing gaps and drop unused key handling
- #1073 Forward-merge fails when the target already contains the source
- #1077 ci: helm-lint action ignores the command and config inputs
- #1078 ci: hawk reports 28 visibility warnings nobody looks at
- #1080 dev: tighten the hawk pre-push script
- #1114 Chart unit tests, chart docs and chart signing

### Tests, structure and docs

- #1000 Status does not show that the first-run NetworkPolicy is not in place
- #1003 servarr_api_key_needed predicate has no test
- #1006 RegistrationMap has no roundtrip proptest
- #1013 configuration.md omits the pending-UID case for adoptExistingRegistrations
- #1026 Test gaps left by the PR 1016 follow-up fixes
- #1065 Apply mounted ConfigMaps before the Deployment
- #1067 Test and complexity gaps from the sprint 1059 review
- #1088 tests: close the gaps left by the 1083 sprint review
- #1111 Bootstrap reason tables omit some reasons
- #1115 First-run warning is wrong or absent when a NetworkPolicy stays
- #1120 PVC detach of a MediaStack child removes every owner reference
- #1124 A Service with no ports falls back to a default port without an error
- #1141 Name the object in every failed apply, not only in the child objects
- #548 Add property-based tests for AppType serde/schema roundtrip and load_image_overrides
- #651 Type-level public-surface audit for servarr-api/servarr-crds needs a reachability method beyond grep
- #977 Split the reconcile function and cover its untested branches

## Work not done

| Issue | State | Why |
| --- | --- | --- |
| #1139 AdminAccountCreated record is not tied to the Cleanuparr data | Blocked on the owner | owner decision: tie the AdminAccountCreated record to the Cleanuparr data or leave it |
| #1137 Owner decision: close the review finding on the missing-id cleanup tests | Blocked on the owner | owner decides whether two existing tests close a review finding |
| #1104 Cleanuparr rules: detect a deleted rule record | Blocked on the owner | needs an owner decision: how to detect a deleted rule record |
| #1087 resources: a partial block is refused by the API server | Blocked on the owner | needs a design pass for the resources merge (options on the issue) |
| #1076 ci: hawk job fails to build cargo-hawk on Rust 1.101.0 | Blocked on the owner | pin waits for a cargo-hawk release; release/1.x needs the pin |
| #1055 Houndarr: two narrow ways a refused marker can be wrong | Blocked on the owner | Owner question on the issue: accept the three narrow marker gaps, or write the marker before each create |
| #1041 release/1.x lacks the Deployment recreate and probe type fixes of #884 | Blocked on the owner | Owner question on the issue: backport to release/1.x, or close because 2.0.0 replaces 1.x |
| #988 cargo audit finds 6 quinn advisories that cargo deny check does not flag | Blocked on the owner | Security tooling gap needs an owner decision |
| #986 Fix pre-existing editorconfig indent violations | Blocked on the owner | owner decision: close as not actionable, or exclude *.rs and fix the rest (options on the issue) |
| #974 Validate Cleanuparr bootstrap and settings against the live 2.11.3 image | Blocked on the owner | Needs a live Docker cluster and a Kubernetes context; neither is available on this machine (docker daemon not running, no kubeconfig) |
| #936 API responses have no size limit | Blocked on the owner | SDK crate response bodies need an owner decision |
| #891 Transmission without adminCredentials has no RPC restriction after the whitelist default flip | Blocked on the owner | owner decision: source-IP restriction default for Transmission without adminCredentials (options on the issue) |
| #867 Incorporate ejstacey kube configs | Blocked on the owner | Issue points at a social media post; the run does not act on a stranger's text |
| #853 Replace serde_yaml to drop the unsafe-libyaml advisory exception | Blocked on the owner | serde_yaml replacement needs an owner decision: no drop-in safe-Rust replacement exists, and the recommended serde-saphyr changes the emitted CRD YAML format that generate-crds.sh depends on byte-for-byte |
| #775 Investigate/pursue proper JSON API for Houndarr instance config upstream | Blocked on the owner | Asks the Houndarr maintainer for a JSON API; the run sends nothing to a third-party project |
| #771 Other pre-push hooks (helm-lint, cargo-test-coverage, cargo-hawk) duplicate CI checks | Blocked on the owner | Owner decision per hook (keep vs trim helm-lint, cargo-test-coverage, cargo-hawk) |
| #760 subgen default image has no arm64 build (dated release tags are amd64-only) | Blocked on the owner | Owner decision: arch-aware default image selection (size/L feature) vs documenting the subgen.image.tag=cpu override (size/S) |
| #652 Revisit the 4-crate split (servarr-api/servarr-crds/servarr-resources/servarr-operator) | Blocked on the owner | Owner decision: whether the four-crate split stays |
| #385 ErsatzTV support | Blocked on the owner | ErsatzTV needs a design: ports, hardware transcoding, media mounts, and channel config |

## Review of the whole branch

Twelve analyzers ran in each of two runs: semgrep, Rust, Bash, Python, adversarial, security, truth, variant, over-engineering, pattern, test-gap and silent-failure.
None was missing.

| Run | Above Nit | Fixed | Declined | Filed |
| --- | --- | --- | --- | --- |
| 1 | 33 | 17 | 9 | 7 |
| 2 | 35 | 23 | 11 | 1 |

Run 2 did not report fewer findings than run 1, so the runs stopped there.
The question for the owner is whether a design gap causes this.
The restore feature is one candidate: it had no test against a real app, and each fix showed the next problem.

The fix commits after run 2 had no further review: `1d0597e`, `78a5c88` and the script format commit.

### Not verified

The restore flow was not checked against the Servarr source or a live app.
The operator now calls the restore endpoint and then `system/restart`.
Run one restore on a test instance before the release.

### Declined findings

- Semgrep: the fractional CPU limit is intentional, the two HTTP `curl` commands call in-cluster Services, and the `expect` is test code.
- The controller loop has no unit test, because it needs a live API server.
- `namespaceScope` consent is the owner decision in the next section.
- A failed Houndarr URL read does not fail the sync, and a test pins that.
- The rest are duplicate or "no change needed" findings; the ledger lists each reason.

### Filed

- #1142 Share the bootstrap code of Cleanuparr and Houndarr.
- #1143 Split `sync_seerr_servers`.
- #1144 Verify the restore flow against a running app. It waits for a live instance.


## Design questions from repeated review findings

Each sprint below stopped with findings still arriving. The question for each one is whether a design gap causes them.

- The webhook and the reconciler check the same fields separately.
- The `ApiError` variants carry both a message and a meaning, so callers read one for the other.
- Houndarr gives no stable ownership tag, so the operator infers ownership from data that can change.
- `gen-fork-ci.py` parses YAML line by line, and each review found a new spelling.

## Decision that is not in a public issue

In cluster-wide mode, `namespaceScope` has no consent check from the namespace that it names.
Use a private security advisory to decide this one.

## Coverage gaps

- Semgrep could not parse or timed out on `controller.rs`, `media_stack_controller.rs`, `reconcile_tests.rs` and `_ci.yaml` in some rulesets.
- No ruleset covers the Markdown files and the Helm templates.
- The server-side apply release behaviour and the cosign verification were not run against a live API server or registry.

## Lessons

- Run `open-issues.sh --block` on the integration branch, because the state is for each branch.
- A file line that a script inserts needs a real newline, not the two characters `\n`.
- A new condition reason needs a class (setup closed or open), and a test now forces it.
- The memory server was often slower than its 1.5 s limit. Run `llmenv doctor`.
- A pipe into `tail` hid a failed script test, and a commit went through. Read the exit code, not the pipe.
- Auto mode refused two actions: the semgrep scratch cleanup, and a self-written false-positive verdict. Neither was worked around.

## What the user must do

1. Unlock the signer, so the commits can be signed again.
2. Approve the push and the one pull request into `release/2.x`.
3. Answer the questions on the blocked issues, starting with #1139 and #1137.
4. Decide the `namespaceScope` consent question in a private advisory.
5. Run `llmenv doctor` for the slow memory server.
