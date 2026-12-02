# Design: Revisit the 4-crate split (servarr-api/servarr-crds/servarr-resources/servarr-operator)

Issue: [#652](https://github.com/phaedrus1992/servarr-operator/issues/652)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Deliverable and decision boundary

This issue produces `docs/architecture/crate-boundaries.md`, a measured architecture decision. It does not presume that the four crates should merge because cargo-hawk has exclusions. Retain the current boundaries for the release unless the report supplies concrete evidence for a separately scoped migration. One consumer is sufficient to justify a reusable boundary; counting consumers alone is not a decision rule.

## Evidence model

Use `cargo metadata` from the checked-out revision to record the actual normal, build, and dev dependency graphs, including path dependencies and features. The current CRD crate depends on `servarr-api` for `TenantSafeMessage`; do not draw the four crates as independent clean layers or ignore that edge. Use #651's export inventory for explicit consumers, signature-reachable types, and intentionally public API. Include integration-test consumers and any published-crate compatibility commitments.

Measure clean and incremental builds on the same machine, toolchain, lockfile, and profile, with three runs per comparison. Record median and range. Define incremental cases as an API implementation edit, a CRD type edit, a resource renderer edit, and operator-only wiring. Do not compare a cold baseline to a warm candidate. Candidate merging experiments belong in disposable worktrees and must not change the primary working tree.

## Alternatives and selection criteria

Compare retaining four crates, combining resources with operator, and combining API with operator. For each report compile-time coupling, test isolation, dependency direction, integration-test API access, publishing consequences, and migration cost. A viable alternative must compile all targets/features, preserve generated CRD bytes and public behavior, and have an acyclic dependency graph. Prefer retention when measured benefits are inconclusive; absence of a benchmark improvement is an acceptable finding.

The report must state one recommendation with evidence and tradeoffs. Any proposed merge must enumerate import path changes, error/type ownership changes (especially `TenantSafeMessage`), test relocation, release compatibility, and rollback strategy. Preserve cargo-hawk exclusions unless the replacement actually handles cross-crate visibility correctly.

## Acceptance

The report includes revision/toolchain identity, reproducible commands, raw timing results, dependency diagram, export inventory link, alternatives table, and decision. Mark unmeasured cases as unknown; do not turn a graph gap into evidence that an export has no consumers. No package relocation or public API removal is required to close this investigation.
