# Design: Detect and remediate stalled Transmission downloads

Issue: [#420](https://github.com/phaedrus1992/servarr-operator/issues/420)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Existing behavior and scope

`TransmissionClient` already implements `torrent_get`, `torrent_verify`, and `torrent_remove`. `controller/download_health.rs` already detects missing data and `download_health/remediate.rs` verifies before removing entries with `DeleteLocalData::No`. That path requires `apiHealthCheck.autoRemoveOrphanedTorrents`; it must retain its credential, hash, unavailable-directory, and unknown-progress safeguards. This feature adds stalled-download detection, not a replacement missing-data detector.

## API and defaults

Add optional `spec.appConfig.transmission.stalledDownloads` with `enabled: false`, `mode: reportOnly | remove` (default reportOnly), `pollIntervalSeconds: 300` (60–86400), `idleThresholdSeconds: 86400` (minimum 3600), `metadataThresholdSeconds: 3600` (minimum 600), `removeUnmatched: false`, and `deleteLocalData: false`. Copy the typed fields through MediaStack app overrides. Reject the block on other app types. `apiHealthCheck.autoRemoveOrphanedTorrents` does not authorize this feature's removals or local-data deletion.

Poll from reconcile using a dedicated last-attempt timestamp, not a condition transition timestamp. Reuse the resolved Transmission access result; incomplete credentials fail closed. Add the RPC fields `metadataPercentComplete`, `rateDownload`, `peersConnected`, `addedDate`, and `activityDate` to the typed response as optional values. Missing or invalid values make that item ineligible for action.

## Detection and state

Key observations by app UID and normalized torrent hash, never numeric RPC ID. Metadata candidates have metadata progress below 1, no download rate and no peers. Ordinary candidates have complete metadata, progress below 1, zero rate and peers, and are downloading or queued to download. User-stopped, verifying, complete, and seeding torrents are excluded. Tracker error strings cannot authorize deletion.

Persist candidate observations in an app-owned ConfigMap named `<app>-stalled-download-state`: schema version, app UID, config generation, hash, first observed time, last observed time, and last progress. Cap at 1,000 entries/256 KiB; overflow yields Unknown and no destructive actions for that pass. A change in progress, an active sample, a poll failure, clock reversal, a gap over two poll intervals, or policy generation change resets the relevant observation window. Require at least two successful samples and elapsed threshold. This establishes sustained observed inactivity, not proof that a torrent can never finish.

## Action and coordination

Report-only mode performs no verify, delete, blocklist, or redownload operation. Before any live action, refetch the candidate by hash and reevaluate all exclusions. List all pages of queues for participating same-namespace Sonarr/Radarr/Lidarr instances and match normalized `downloadId`. An API failure, truncated listing, malformed download ID, or ambiguous multi-instance ownership blocks that candidate; never fall back to direct removal after an arr failure.

For one unambiguous arr owner, use its versioned queue-delete adapter with blocklist and redownload semantics. The adapter must demonstrate the pinned app's local-data deletion behavior: `removeFromClient=true` may delete data, so it is permitted only when `deleteLocalData=true`. With false, report the candidate and explain that safe keep-data remediation is unsupported unless the adapter provides a tested sequence preserving that guarantee. For unmatched torrents, direct removal requires both `removeUnmatched=true` and mode remove, with `DeleteLocalData` matching the flag. Take a per-app mutation lease shared with the existing missing-data path and #489. If Cleanuparr manages cleanup for the same client, refuse automatic stalled cleanup and report the ownership conflict.

After timeout or uncertain write outcome, relist before any retry. Do not issue a second destructive action based only on local state. Emit `StalledDownloadsHealthy` and count-only Events; list bounded IDs and reasons in the diagnostic state, with no names, paths, credentials, or tracker strings in conditions.

## Acceptance cases

Test continuous idle versus interrupted progress, metadata timeout, user pause, seeding, missing fields, clock changes, restart/state recovery, cap overflow, hash reuse versus numeric-ID reuse, incomplete credentials, paginated/failed/ambiguous arr lookup, and uncertain mutation outcomes. Assert zero mutating calls in report-only mode and no accidental data deletion when `deleteLocalData=false`. Existing missing-data regression tests must still pass.
