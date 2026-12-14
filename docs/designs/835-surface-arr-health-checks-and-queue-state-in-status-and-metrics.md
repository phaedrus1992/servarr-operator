# Design: Observe arr health and queue state

Issue: [#835](https://github.com/phaedrus1992/servarr-operator/issues/835)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Existing integration and scope

`controller.rs::check_api_health` already produces `AppHealthy` using `ServarrClient::is_healthy` and separately returns update availability. Extend that path, keeping a single writer for `AppHealthy`; do not add a second independent condition producer that can overwrite failures. Reuse API-key resolution, API-health opt-in, Service URL resolution, and poll interval. Implement native clients for Sonarr/Radarr/Lidarr health+queue and Prowlarr health only. Do not assume Prowlarr or SABnzbd has an arr queue contract. Transmission gets RPC error counts without changing its existing missing-data remediation.

## Collection and status

Add typed health entries and paginated queue responses to `servarr-api`. Use v3 paths for Sonarr/Radarr/Prowlarr and v1 for Lidarr, verified against the generated clients and fixture responses. Page size is 100; deduplicate by queue-record ID; bound at 100 pages and 60 seconds per poll. Changing totals, duplicate-only nonterminal pages, malformed records, or cap exhaustion make the snapshot incomplete. Never publish partial totals as a successful zero or complete count.

A valid error health entry makes `AppHealthy=False`; successful status probe plus no health errors makes it True; a required failed health/status read makes it Unknown unless a confirmed error already establishes False. Warning entries do not imply failure but increment `status.healthWarningCount`; expose that field as an optional printer column, null/absent when unknown. Queue failures do not erase a known health error: report a separate `QueueObserved` condition. Keep `UpdateAvailable` independent. Disabled checks remove their observation fields and metric series.

Add `status.lastApiHealthAttemptTime` and `lastApiHealthSuccessTime` for cadence and freshness; do not advance `lastTransitionTime` merely because another successful poll occurred. Pending and stale conditions remain visible during throttle skips. For enabled arr observation, an unset `apiKeySecret` produces Unknown with reason `MissingApiKey`; a configured Secret that is missing, unreadable, or incomplete also yields Unknown with its public failure category. This is an explicit #835 behavior change: #525 alone preserves the old unset-reference skip, while #835 supersedes it. Both consume the same lazy per-reconcile credential cache, resolving only after throttle permits a poll.

## Metrics and sanitization

Add `servarr_operator_queue_items{namespace,app,app_type,state,status}`, `servarr_operator_transmission_torrents{namespace,app,error}`, and `servarr_operator_api_observation_success{namespace,app,source}`. State/status/error labels use closed enums with `other`; no title, queue ID, hash, URL, path, tracker, or exception text may be a label. Emit zeros for previously seen finite buckets after a successful empty snapshot; on failure retain last values and set success=0. Export last-success timestamp so alerts can exclude stale observations. Remove all owned series on deletion/disable/type change; namespace+name prevents cross-namespace collisions. Operator restart recollects rather than fabricating zeros.

Health messages are untrusted strings that may contain paths or credentials. Public conditions list bounded known source categories and counts, not raw upstream messages. Detailed raw payloads are not safe in logs either. Use the existing public-summary facilities, explicit allowlisted health categories, and a 1,024-byte condition-message cap. Documentation directs users to the app UI for full diagnostics.

## Acceptance

Test error/warning/empty health, queue pagination, duplicate IDs, malformed records, total mutation, bounded requests, missing credentials, independent update status, stale metrics, namespace collision, deletion, disable, and string redaction. Example alerts combine sustained queue counts with observation freshness; count gauges alone cannot prove an individual item has been stuck for 24 hours.

## Implementation notes

The implementation differs from the design in these points.

- The status has no `lastApiHealthAttemptTime` or `lastApiHealthSuccessTime`. The throttle uses the time of the `AppHealthy` condition, and freshness comes from the last-success metric.
- Health sources are published when the name is a class name that ends in `Check`. There is no fixed list of categories.
- A deletion that the watcher misses leaves its series until the operator restarts.
