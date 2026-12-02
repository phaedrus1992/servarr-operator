# Design: Cross-app sync failure conditions don't name which instance/kind failed

Issue: [777](https://github.com/phaedrus1992/servarr-operator/issues/777)

Target milestone: v1.5.0

Status: reviewed specification (2026-12-01)

## Purpose and current code

Give tenants actionable sync failures through existing readiness conditions. In this checkout, `sync_cross_app` serves Cleanuparr and Houndarr. Maintainerr has its own orchestration in `sync_maintainerr_servers`; changing only `SyncCounts` will not fix Maintainerr. Cover all three call sites without forcing Maintainerr's distinct Plex/Seerr/Tautulli flow into the shared arr loop.

## Result contract

Keep successful registration counts. Add a private failure record with `operation` (discover/list/register/configure/read_credentials), canonical `kind`, optional Kubernetes instance name, and tenant-safe `reason`. Count all failures with a saturating integer and retain the lexicographically smallest 20 records by `(kind, instance, operation, reason)`, replacing the largest retained record as needed. This bounded selection must not depend on discovery or completion order. The formatter emits sorted complete records within 4096 UTF-8 bytes, reserving room for an `additional failures: N` suffix. N equals total failures minus complete records actually rendered, including records omitted by either cap. Bound individual curated fields before insertion, truncate only at character boundaries, and retain duplicate failure counts.

Use Kubernetes object names from discovered inputs, not display names returned by remote apps. Namespace-qualified names may appear only where the existing sync scope already exposes that namespace to the owning tenant. Unknown upstream instance names are replaced by a fixed label. HTTP failure reasons may contain status codes but never response bodies, request URLs, headers, API keys, or arbitrary SDK Display output.

## Control flow

On list failure, record one kind-level failure and skip registration for that kind to avoid duplicates. Continue other supported kinds. On register failure, record the instance and continue. Discovery or credentials errors return a concrete public failure for the relevant operation; do not transform them into an empty successful result. Preserve existing optional-skip cases, such as absent optional Plex configuration.

Any failure yields the existing sync condition's False result and the bounded summary. Zero failures preserves normal success wording/counts. Repeated identical results produce stable text, not order-dependent status churn. Do not add a new status array, CRD field, or metrics label containing messages.

## Touchpoints and tests

Implement a private formatter/result module under `controller/`; integrate `SyncCounts`, `sync_cross_app`, and each companion sync wrapper. Reuse `SecretError::public_summary()`. `ApiError` currently has no `public_summary()`; its exhaustive `log_summary()` in `servarr-api/src/client.rs` already reduces errors to fixed categories and status codes, so use that verified sanitizer for API failures. Do not generalize this to arbitrary log summaries: Kubernetes log summaries have different guarantees. Do not serialize the failure structs publicly.

Test mixed success/failure, failed list with zero registration attempts for that kind, continue-on-error for others, all three companion conditions, discovery failure, 21+ failures, Unicode truncation, and seeded malicious response text. Permute more than 20 inputs and require identical summaries and omitted counts. Verify the total count is preserved after both entry and byte truncation. Update troubleshooting and CHANGELOG.
