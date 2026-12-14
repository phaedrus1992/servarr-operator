# Design: Detect repeated download loops

Issue: [#841](https://github.com/phaedrus1992/servarr-operator/issues/841)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Scope and fields

Add optional `spec.downloadLoopDetection` for Sonarr/Radarr/Lidarr: `enabled: false`, `pollIntervalSeconds: 900` (300–86400), `windowDays: 7` (1–30), `minimumGrabs: 3` (2–100), `reportLimit: 20` (1–100), and `tagDetectedItems: false`. Copy through MediaStack per-app overrides and reject unsupported types. Detection never deletes queues, blocklists releases, searches, or unmonitors media. Optional tagging is the only write to the arr application.

## Bounded observation algorithm

On each poll fetch the entire selected window using the app's versioned history adapter, newest first, paginated in batches of 100 until reaching the window boundary. Use a 10,000-record and 60-second budget. This intentionally replaces the earlier cursor design, which lacked a durable event store and could lose the window after restart. No history cursor is necessary; repeated polls recompute the same result. Deduplicate by history ID, sort by timestamp then ID, and count distinct grab events grouped by episode/movie/album ID. Treat a multi-episode grab as one grab per referenced episode; duplicate history rows for the same content and grab ID do not count twice. Missing identity/time, inconsistent pagination, cap exhaustion, or API failure makes the run Unknown; never advance the published successful observation.

A content item qualifies when distinct grabs reach the threshold in the closed interval `[now-window, now]`. Classification uses evidence joined by content ID and download/release identity where available: failed for grab→download failure→regrab; upgrade for import→upgrade deletion/replacement→regrab; reject for grab→import rejection→regrab. Use typed event IDs and documented structured reason fields, with pinned-version fixtures. If evidence matches multiple patterns, classify `mixed`; if it proves only repeated grabs, classify `unknown`. Free-form messages alone cannot safely prove causality. Bulk manually-marked-failed events without distinct grabs do not trigger detection.

## Report and transitions

Write one app-owned ConfigMap `<app>-download-loops` with schema version, app UID, observed generation, window boundaries, success time, total qualifying count, per-kind counts, and top N entries. Sort by grab count descending, latest grab descending, then content ID. Cap the JSON at 256 KiB, truncating evidence with explicit counts. Each entry includes content ID, bounded title, first/last grab, and at most five sanitized evidence records. Titles remain tenant-visible report data, never metric labels; exclude raw messages, credentials, URLs and filesystem paths. Store finite failure categories and selected quality/custom-format values when available. Describe unknown fields as unknown rather than zero.

Use `DownloadLoopsObserved` to distinguish successful observation from fetch failure and `DownloadLoopsHealthy=False` when loops exist. Publish `servarr_operator_looping_items{namespace,app,app_type,kind}` for failed/upgrade/reject/mixed/unknown, plus last-success timestamp and observation-success gauges as in #835. On failure retain prior report but mark it stale; never imply resolution. Delete series and owned report on disable/delete.

Persist previous active content IDs separately within the same bounded report so Events fire only for newly active items. If tracking exceeds the cap, emit one aggregate truncation Event and suppress per-item transition Events until tracking is complete; do not continually reannounce untracked IDs. Kubernetes Event delivery is best effort and may duplicate across a crash; do not promise exactly-once delivery.

## Optional tagging and acceptance

With tagging enabled, add one stable `looping` tag only to supported entity types, preserving all existing tags. Sonarr episode detection aggregates to series tagging; Radarr uses movie tagging; Lidarr album detection aggregates to artist tagging. This intentionally affects all content under that parent and must be documented. Never remove a pre-existing tag automatically. If the pinned API cannot safely read/merge/update tags, report tagging unsupported while retaining the detection result. A tag-write failure is visible and does not erase loop evidence.

Fixtures must cover repeated polls/restarts, boundaries, duplicate/multi-episode events, manual bulk cleanup, all five classifications, missing fields, partial history, data cap, deterministic report ordering, stale recovery, namespace metrics, and tag preservation. #835 supplies shared observation/metric conventions; neither issue may create an independent conflicting poll or condition writer.

## Implementation notes

The implementation differs from the design in these points.

- `tagDetectedItems` is not implemented, and the field does not exist. It has its own issue.
- Evidence holds the event type and time. It does not hold quality or custom-format values.
- A missed deletion leaves the metric series until the operator restarts.
- Disabling detection empties the report ConfigMap. It is removed with the app, so the operator needs no `delete` permission.
- One poll publishes at most 10 per-item Events and one summary.
- One poll publishes one Event for all new items, because Kubernetes merges Events that have one reason. This replaces the per-item limit above.
- The operator reads the history pages itself. The SDK types refuse a `null` in `data` and an unknown event type.
- A failure, a deletion, or an import ends a download. A later grab of the same release counts again.
- The report is written only when its findings change. `windowStart` and `windowEnd` show the read that last changed it.
- The report has no observed generation, success time, or truncation count. The status condition shows a failed read.
