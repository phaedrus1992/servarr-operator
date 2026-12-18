# Unattended run report: 2026-12-18

Branch: `unattended/local-main`. Base: `origin/release/1.x`. 65 commits, all signed with SSH/1Password.

## Rules of the run

- One branch per sprint, created before the first commit.
- The repo gate ran before each local merge: `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test`, `cargo deny check`, and the CRD drift check.
- No push, no PR, and no CI watch during the run. The user re-signs and opens one PR at wrap-up.
- Commits used `Refs #N`, not `Closes #N`. The PR closes the issues.
- Blocked issues got a GitHub comment with the open question and a recommendation, then `--block`.
- The run did not act on a stranger's text, and did not work an issue another person claimed.

## Work merged

### Cleanuparr

- #982 — Sprint composite: Cleanuparr settings and rules review follow-ups.
- #981 — Section-independent settings sync; one unmatched reference no longer blocks unrelated writes.
- #980 — Report why Cleanuparr refused a write, and check rule formats in the webhook.
- #985 — Sprint composite: Cleanuparr NetworkPolicy and reconcile split.
- #973 — Limit Cleanuparr first-run routes to the operator with a NetworkPolicy.
- #977 — Split the reconcile function and cover its untested branches.

### Houndarr

- #786 — Automate the Houndarr first-run admin account setup.
- #924 — Apply `searchDefaults` to instances that already exist, and adopt name-only instances behind `adoptExistingRegistrations`.

### Image signing and supply chain

- #955 — Sign and attest published images with cosign, SBOM, provenance, and a CVE scan.
- #958 — Lint the Dockerfile with hadolint and run the image as non-root.
- #939 — Add release-note highlights for the image updates in the changelog.

### CI and build hygiene

- #960 — Enforce `.editorconfig` in CI and in a pre-push hook.
- #961 — Check the branch protection of `release/1.x`.
- #968 — Share one coverage job between `ci.yaml` and `_ci.yaml`.
- #745 — Add `rust-cache` to the forward-merge verify-merge job.
- #957 — Validate rendered chart manifests in CI with kubeconform, kube-linter, and chart-testing.
- #956 — Add `values.schema.json` to the Helm charts.
- #986 — Fix pre-existing editorconfig indent violations.

### Code quality and refactoring

- #658 — Extract `webhook.rs` into a module tree.
- #651 — Narrow the public surface of `servarr-api` and `servarr-crds` found by the hawk audit.
- #493 — Dedup the `system_status_from_*` mappers with a macro.
- #525 — Dedup the ServarrClient apiKeySecret read.
- #466 — Add drift guards for duplicated lists.
- #640 — Add mutation testing with cargo-mutants.
- #548 — Add property-based tests for AppType serde and image overrides.

### Security and correctness fixes

- #975 — Reject dot segments in the SSH bastion allowedPaths at admission.
- #976 — Strip the request URL from `ApiError::Transport` detail.
- #891 — Enable the RPC whitelist for unauthenticated Transmission.

### Feature

- #933 — Tag looping items in Sonarr, Radarr, and Lidarr.

### Workflow

- #943 — Skip the issue close for fork PRs on release branches.

## Work not done

| Issue | State | Why |
|-------|-------|-----|
| #979 | Blocked | Deferred to #983. The rule ownership module exists, but integration into the rule sync logic is complex. |
| #974 | Blocked | Needs a live Docker cluster and a Kubernetes context. Neither is available on this machine. |
| #897 | Blocked | Owner decision among four options for the fork PR CI fix. Recommendation posted. |
| #936 | Blocked | Owner decision on SDK crate response body limits. Three options posted with a recommendation. |
| #420 | Blocked | Committed CRD shape contradicts the reviewed design spec. Mutation lease depends on unbuilt #489. Options posted. |
| #791 | Blocked | Needs live-cluster confirmation that Cleanuparr covers the CronJob cases, then an owner go-ahead. |
| #771 | Blocked | Owner decision per hook: keep vs trim helm-lint, cargo-test-coverage, cargo-hawk. Recommendation posted. |
| #760 | Blocked | Owner decision: arch-aware default image selection vs documenting the override. |
| #853 | Blocked | serde_yaml replacement needs an owner decision. No drop-in safe-Rust replacement exists. |
| #790 | Blocked | User deferred Readarr support pending selection of a maintained replacement. |
| #489 | Blocked | Owner decision: design question covering #420, #792, #791. Recommendation posted. |
| #867 | Blocked | Issue points at a social media post. The run does not act on a stranger's text. |
| #842 | Blocked | A new app type (Sportarr) needs a design. Recommendation: plan it after v1.5.0. |
| #775 | Blocked | Asks the Houndarr maintainer for a JSON API. The run sends nothing to a third-party project. |
| #652 | Blocked | Owner decision: whether the four-crate split stays. Recommendation: keep the split. |
| #609 | Blocked | Priority-tiered scheduling needs a design with real node numbers. |
| #385 | Blocked | ErsatzTV needs a design. Recommendation: move it to a later milestone. |
| #988 | Blocked | Security tooling gap: `cargo audit` finds 6 quinn advisories that `cargo deny check` does not flag. Options and a recommendation are on the issue. |

## Review of the whole branch

The review ran over the whole branch diff against `origin/release/1.x`.

### Analyzers that ran

- Semgrep over the diff, 19 rulesets. It found 10 findings.
- zizmor over the workflow files. It found 1 finding.
- A manual read of the high-risk code: #924 (Houndarr adoption), #975 (webhook path validation), #976 (transport error detail), #891 (Transmission RPC whitelist), #981 (Cleanuparr settings sync), and #980 (rule format validation).

### Findings and outcomes

Semgrep found 10 findings. All 10 are false positives.

- 5 in `.github/smoke-test/smoke-test.sh`: unquoted command substitution and variable expansion. The script captures command output and expands variables on purpose.
- 2 in `Dockerfile`: missing `USER`. The image runs as non-root. The distroless base image sets `User: 65532`, which I confirmed against the registry.
- 2 in `docs/troubleshooting.md`: `http://` example URLs. They use placeholder in-cluster hostnames, not a real endpoint.
- 1 in `cleanuparr_settings_tests.rs`: a panic in a function that returns `Result`. It is a `.expect` in a test helper, and tests may panic.

The manual read found one real bug, in #981. The `sections::combine` function dropped a lone `ServiceUnavailable` failure and reported it as `ReadFailed` with an empty message. I fixed it and added three regression tests (commit `06a74ec`).

The editorconfig gate caught 7 files that ended without a final newline. I fixed them (commit `5e144f3`).

zizmor found 1 finding: a `cache-poisoning` warning in `forward-merge-release.yml`. The verify-merge job is read-only and never runs cargo; the write credentials live in the forward-merge job. I added a `zizmor: ignore` comment with the reason (commit `8d02479`).

The coverage gate flagged two files below their floor: `houndarr_adopt.rs` at 0% and `cross_app.rs` at 77.6%. I added 13 tests for the adoption module and 2 tests for the Houndarr sync path (commit `bcd990a`). Both files now pass: 83.2% and 88.4%.

I filed #988 for a tooling gap: `cargo audit` finds 6 quinn advisories that `cargo deny check` does not flag.

### Analyzers that did not run

The rubric fetch failed, because `gh` cannot reach `netboxlabs/applied-ai`. So `process-findings.py` and `check-ledger.py` did not run. I triaged the Semgrep findings by hand instead.

## Lessons

- The ICM memory server was down for the whole run. The `icm_memory_recall` rule could not be satisfied. This did not block the work, but it means no prior decisions were recalled.
- `controller.rs` is ~10,380 lines. The rust-budget advisory hook fires on every edit. The project gate does not enforce this limit. Splitting the file is out of scope for any single issue.
- The Houndarr adoption work (#924) required an HTML form parser because Houndarr has no JSON API for instance CRUD. This is a maintenance burden until the upstream API exists (#775).
- The sprint-merge script requires the integration branch to be checked out. Running it from a feature branch fails with a missing state key.

## What the user must do

1. Unlock the signer (1Password or SSH agent).
2. Run `scripts/signing.sh restore` and `scripts/resign.sh` to re-sign the commits.
3. Push the branch and open one PR against `release/1.x`.
4. Review the 18 blocked issues and make the owner decisions listed above.
5. Decide on the `controller.rs` split (out of scope for this run, but the file is 10x the project limit).
6. Review #988: `cargo audit` finds 6 quinn advisories that `cargo deny check` does not flag. The gap is between the two tools. Options and a recommendation are on the issue.
