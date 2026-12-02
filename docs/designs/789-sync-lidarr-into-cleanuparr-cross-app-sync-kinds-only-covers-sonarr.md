# Design: Register Lidarr only with compatible companions

Issue: [#789](https://github.com/phaedrus1992/servarr-operator/issues/789)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Current behavior

`controller.rs::sync_cross_app` iterates `CROSS_APP_SYNC_KINDS`, currently Sonarr/Radarr, and skips existing names. Cleanuparr already accepts `lidarr` and emits version 1.0 via `arr_kind_version`; its API client needs no speculative version change. A global table extension would send unsupported kinds to every consumer.

## Contract

Change `sync_cross_app` to accept an explicit static slice of `(AppType, kind)` pairs supplied by each caller. Cleanuparr receives Sonarr/Radarr/Lidarr. Houndarr retains its existing list in this issue. Maintainerr uses its separate `sync_maintainerr_servers` path, not this shared helper; preserve that path. Do not broaden one client's support because another client supports it. Keep discovery namespace behavior unchanged; only include apps in the authorized namespace with readable `apiKeySecret`.

For Cleanuparr, list `/api/configuration/lidarr` and create absent names using `/api/configuration/lidarr/instances`, with type `lidarr`, version 1.0, the resolved Service URL and API key. Existing-name behavior remains list-before-create; this issue does not silently adopt or overwrite manually configured records. Failed listing blocks all creates for that kind, while other kinds may proceed. Failed Secret reads must be reported rather than interpreted as absence. Reuse #777's kind/instance failure detail.

## Boundaries and acceptance

Touch `controller.rs` shared helper and its Cleanuparr/Houndarr caller lists, existing controller wiremock tests, and Cleanuparr client fixtures. Add a drift test asserting every kind in a caller's registry is accepted by that client's explicit capability list. Include two Lidarr instances, repeat reconcile, missing key, failed list, and failed create. Assert no Lidarr request is sent to Maintainerr/Houndarr. Update the Cleanuparr example and supported-integration table. Readarr stays out until #790 supplies a real managed AppType.
