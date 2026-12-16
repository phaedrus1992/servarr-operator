# Design: Manage Cleanuparr feature settings

Issue: [#792](https://github.com/phaedrus1992/servarr-operator/issues/792)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Public configuration and compatibility

Add `AppConfig::Cleanuparr(CleanuparrConfig)` in `app_config.rs`. Its camelCase fields are `queueCleanerEnabled`, `downloadCleanerEnabled`, `orphanedFilesEnabled`, and `contentBlockerEnabled`, all true within an explicitly supplied config object. Add `blocklistUrl` with the issue's strict-list default `https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist`; accept only that exact URL or `https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist_permissive` in v1. Reject all other values, including URL-equivalent encodings, queries, credentials, fragments, or arbitrary hosts. This avoids granting tenants a server-side URL fetch through Cleanuparr; a DNS name or HTTPS scheme alone does not prevent private-network access. These two fixed upstream resources are administrator-approved network destinations; expanding this set requires a new security review of redirect and DNS/private-address policy. Document the upstream list as a mutable external policy, not a pinned safety guarantee.

Absent `appConfig.cleanuparr` means unmanaged settings for existing CRs. Do not add an OpenAPI default that materializes the object on old resources. New examples and creation templates supply `{}` explicitly, so new deployments enable all four areas by default. This is the concrete boundary between new defaults and existing UI-managed installs. Explicit false always wins. Extend webhook AppType/AppConfig validation and regenerate CRDs.

## Prerequisites and writes

Settings reconciliation requires authenticated Cleanuparr (#785), working arr registrations, and successful download-client registration/test (#793). Do not enable destructive features until required clients and paths are ready. Existing missing-data cleanup, #420, #489, and an unsuspended legacy CronJob must not act as simultaneous destructive owners of the same client/volume. A detected conflict produces `CleanuparrConfigReady=False` with no enabling writes.

Use the verified Cleanuparr v2.10.11 adapters: GET/PUT `/api/configuration/queue_cleaner`, GET/PUT `/api/configuration/download_cleaner`, and GET/PUT `/api/configuration/malware_blocker`. Orphaned files are per-download-client in this release, not a field accepted by the global download-cleaner PUT: read `clients[].orphanedFilesConfig` from the global GET, then PUT `/api/orphaned-files-config/{downloadClientId}`. Its body contains `enabled`, `scanDirectories`, `orphanedDirectory`, `excludePatterns`, `minFileAgeHours`, and nullable `purgeAfterHours`. Copy all of these from the current per-client config when it exists. Capture these contracts as fixtures. GET each section, preserve fields the operator does not own, patch the four booleans and per-arr blocklist settings, PUT only when changed, and read back. Preserve unrelated retention, exclusions, seeding ratios, and path settings. Honor upstream revision/ETag conflicts where supported; otherwise a read-modify-write can overwrite concurrent UI edits, so explicitly document those sections as operator-managed and detect readback drift.

Add `orphanedFiles` entries keyed by same-namespace `transmissionRef`, with explicit `scanDirectories`, `orphanedDirectory`, `excludePatterns: []`, `minFileAgeHours: 24`, and `purgeAfterHours: null`. Resolve the client ID using #793. A new per-client config needs these paths; no safe universal path exists, so missing paths produce `ConfigurationRequired` and do not enable the orphan scanner. Preserve and validate existing paths on adoption. Roots must be under shared downloads mounts and the quarantine directory must not equal or contain a scan root. Null purgeAfterHours disables automatic purge; enablement of the scanner does not grant immediate irreversible deletion.

For Sonarr/Radarr configure blocklist enabled, enum Blacklist, and `blocklistUrl`. Do not automatically apply their patterns to Lidarr merely because #789 adds registration; music false positives require independent fixtures. An enabled content blocker without a loaded valid list or working client is degraded, not healthy. The older claim that the strict list necessarily causes fewer false positives is not part of this specification.

## Partial failure, security, and observability

Validate every prerequisite before enabling any section. Apply non-destructive configuration first, then enable sections. If later enabling fails, report precisely which sections succeeded and failed; do not claim atomic rollback or a complete setup. Reconcile later without resetting unrelated configuration. Explicit disables remain actionable even when a prerequisite is unavailable, provided Cleanuparr authentication works.

Use `CleanuparrConfigReady` with stable public-safe failure categories; never publish response bodies, credentials, raw configuration JSON, or user-supplied URLs. Preserve no-redirect behavior in the existing client. Expose configured versus effective enablement in a bounded status summary.

## Acceptance

Test absent legacy object, explicit empty new object, every false override, missing bootstrap/client/path, competing cleanup owner, list failure, malformed JSON, failed PUT, failed readback, concurrent revision conflict, and preservation of unknown fields. A fresh install must reach effective enabled state for all four sections with the configured list and required clients; an upgraded existing CR without the new object must perform no settings writes.

## Verified upstream source

[Download cleaner controller](https://github.com/Cleanuparr/Cleanuparr/blob/v2.10.11/code/backend/Cleanuparr.Api/Features/DownloadCleaner/Controllers/DownloadCleanerConfigController.cs), [orphaned-files controller](https://github.com/Cleanuparr/Cleanuparr/blob/v2.10.11/code/backend/Cleanuparr.Api/Features/DownloadCleaner/Controllers/OrphanedFilesConfigController.cs), and the v2.10.11 QueueCleaner/MalwareBlocker controllers were checked for route and replacement-write behavior.

## Implementation notes

The pinned image in `image-defaults.toml` is v2.11.3, not v2.10.11.
The routes and the fields in this document are verified against v2.11.3.

The competing owners that the operator detects are the CronJob `download-cleanup` that is not suspended, and a Transmission app with `apiHealthCheck.autoRemoveOrphanedTorrents`.
#420 and #489 are not built, so they have nothing to detect.
A check that cannot read the CronJobs or the apps stops the enabling writes with the reason `ConflictCheckFailed`.

Cleanuparr v2.11.3 has no revision check on these routes.
The operator writes each section as one document, reads it again, and reports `ReadbackMismatch` when the settings are not there.

A scan root must be under a volume or an NFS mount of Cleanuparr, other than the `config` volume.
The first write of a scan keeps it off. The enable flag is a second write.
A flag that is `false` in the spec turns off a scan that is on, even when a prerequisite is missing.

The cleanup rules (`FailedImportConfig`, `StallRule`, `SlowRule`, `TransmissionSeedingRule`, `DeadTorrentConfig`, `UnlinkedConfig`, and the per-*arr maximum strikes) are not in this design. Issue 971 covers them, and `docs/designs/971-cleanuparr-cleanup-rules-in-the-crd-with-sane-defaults.md` holds that design.
