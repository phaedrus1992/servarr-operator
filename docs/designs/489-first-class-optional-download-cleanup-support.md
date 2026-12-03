# Design: Managed download cleanup and ownership

Issue: [#489](https://github.com/phaedrus1992/servarr-operator/issues/489)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Scope and existing code

Provide optional cleanup of stale unreferenced download files. Do not add a second dangling-torrent remover: `controller/download_health.rs` already owns verify-before-remove under `apiHealthCheck.autoRemoveOrphanedTorrents`, never deleting local data. Keep its unavailable-directory and incomplete-credential safeguards. This design does not infer file absence from Transmission error text.

## Public contract

Add `spec.downloadCleanup` to a Transmission ServarrApp and the MediaStack per-app override: `enabled: false`, `mode: reportOnly | purge` (default reportOnly), `schedule: "0 3 * * *"` in UTC, `completeRetentionHours: 72`, `incompleteRetentionHours: 120`, `completeRoot` and `incompleteRoot` (required absolute paths within the configured downloads PVC). Retention must be 1–8760 hours; roots must be distinct, nonoverlapping, non-root paths. V1 supports a single downloads PVC and Transmission only. Reject unsupported clients and NFS mounts that cannot be represented by the worker's explicit volume binding rather than guessing path mappings.

Render an app-owned CronJob with `concurrencyPolicy: Forbid`, a fixed service account, no privilege escalation, read-only root filesystem, and the downloads PVC read-only in report mode. The worker image is built from this repository, pinned to the operator release. It may read only explicitly referenced credentials through mounted Secrets; do not grant namespace-wide Secret list permission. Disable removes the owned CronJob and stops owned Jobs before reporting the feature disabled. Deleting the app must not delete the downloads PVC or user data.

## Candidate selection and deletion boundary

Use a complete current Transmission snapshot including each torrent's relative file paths, not just `downloadDir`. Any referenced file or ancestor directory is protected, including paused, seeding, checking, and failed torrents. All declared clients sharing the volume must be covered; an unaccounted writer makes purge unsupported. Traversal must not follow symlinks, cross a filesystem/mount boundary, or escape either root. Use descriptor-relative file operations and reject `..`, absolute child names, unknown file types, permission errors, and mount-health failures. Old directory mtime alone is insufficient: every descendant must exceed retention and be unreferenced.

A read-then-delete check cannot be made race-free while downloaders/importers can claim paths. Consequently purge is supported only within an explicit maintenance window where the owner has quiesced **all** volume writers.

### Maintenance authorization

Add optional `maintenance` with `snapshotName`, `token` (UUID), `expiresAt` (RFC3339, at most 30 minutes after snapshot capture), and `writerRefs` (nonempty list of `{apiVersion, kind, name, uid}` for every writer Deployment/StatefulSet/Job in the same namespace).

The app-owned ConfigMap named by `snapshotName` contains schema version, owner app UID, observedGeneration, token SHA-256, capture time, normalized file/reference inventory, and phase `prepared | consuming | complete | failed`. The raw token remains in the CR, is authorization for this cleanup operation only, and is never an application credential. Cap inventory at 512 KiB and reject oversized inventories.

Preparation and consumption are separate worker invocations. Set the complete maintenance block before preparation, then run a Job from the owned CronJob template while all clients remain readable. With no snapshot at the selected name, that invocation captures inventory, binds it to the current generation and token, writes prepared, and exits without deletion. The administrator then quiesces writers and enables the admission freeze without changing this ServarrApp spec, and explicitly triggers a second Job within the 30-minute expiry. Do not wait for the next daily cron run. This avoids changing the generation merely to authorize consumption. A preexisting unowned snapshot name is a conflict, never an adoption opportunity.

Acquire the mutation Lease and atomically change prepared to consuming using resourceVersion before purge; a crash leaves consuming non-reusable and requires a fresh snapshot name and token. Any generation, UID, expiry, or token mismatch blocks the job.

Before consumption, the worker checks that all declared writer workloads are scaled to zero with no active pods before unlinking, and that no replacement writer appeared. Capture API reference state before shutdown; reject inventories older than the maintenance window or with missing clients. Recheck workload resourceVersions immediately before each bounded purge batch.

These checks detect drift but do not exclude a concurrent scaler. Therefore an administrator-maintained admission freeze must prevent new writer Pods and changes to declared writer workloads for the entire maintenance interval, including autoscalers and GitOps controllers. V1 does not install that cluster policy; purge requires that external coordinated-maintenance guarantee and is unsupported without it. A token alone is insufficient. Describe this as an operational precondition, not a proven race-free online protocol. This operational constraint must appear in docs and the CRD description; never advertise online purge as safe. Unmanaged/external writers prevent purge and leave report mode available.

The operator must not automatically scale workloads or claim that a Lease alone stops clients from writing. A shared cleanup lease prevents duplicate workers and coordinates with #420; it does not replace writer quiescence. Cleanuparr cleanup and this worker cannot be destructive owners of the same volume simultaneously. If competing ownership is detected or uncertain, report `CleanupReady=False` and perform no deletion.

## Reports and acceptance

Write an owned bounded report with candidate count, retained-reference count, invalid-path count, sample relative paths, snapshot time, and completion state. Do not put credentials, absolute server paths, or raw API bodies in Events/conditions. API, traversal, and permission failure are failed observations, never an empty reference set. A dry run describes its snapshot; live deletion must revalidate and may legitimately delete fewer candidates.

Tests cover symlinks, traversal, shared parent directories, nested recent files, missing mounts, paused/seeding references, API failure/pagination, restart, concurrent Jobs, disabled cleanup, competing Cleanuparr ownership, new writer during maintenance, stale authorization, and credential redaction. End-to-end acceptance demonstrates that only stale unreferenced files in an authorized quiesced fixture volume are purged. #791 controls retirement of the old manual job separately.
