# Design: Register Transmission with Cleanuparr

Issue: [#793](https://github.com/phaedrus1992/servarr-operator/issues/793)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Scope and configuration

Add `spec.cleanuparrSync.downloadClients` with `enabled: false` and `transmissionRefs: []` (same-namespace ServarrApp names; when enabled and empty, discover same-namespace Transmission apps). Examples for new installations set enabled true. Keep existing installs from unexpectedly sharing downloader passwords on upgrade. Cross-namespace discovery is rejected for this new surface even if arr `namespaceScope` is configured; it requires a separate consent design.

Use a dedicated Transmission discovery path: the generic arr discovery helper filters by arr type/API key and cannot supply Transmission username/password. Derive host from its operator Service and actual port. Set `urlBase: "transmission"` without slashes, yielding `/transmission/rpc`. Reuse the Transmission access resolver's Secret handling; an explicitly configured but missing/incomplete Secret is an error, never anonymous fallback. No configured credentials permits empty values only when the existing Transmission configuration is explicitly unauthenticated.

## API and identity contract

Extend `CleanuparrClient` with typed list/create/update/test operations for download clients; preserve `X-Api-Key`, no redirects, and request timeout. Verified against Cleanuparr v2.10.11: list uses `GET /api/configuration/download_client` with a `{clients:[...]}` envelope; create uses POST to the same path; update uses `PUT /api/configuration/download_client/{id}`; connection testing uses `POST /api/configuration/download_client/test`. Create/update DTOs accept `enabled`, `name`, `typeName`, `host`, `username`, `password`, `apiKey`, `urlBase`, `externalUrl`, `downloadDirectorySource`, and `downloadDirectoryTarget`. Send enabled true; derive the Transmission typeName value from `GET /api/configuration/download_client/types` using the selected `types[].typeName` serialized enum value, and do not send the separate computed `type`. Preserve the three unrelated URL/directory-mapping fields on update. Create rejects placeholder secrets; update preserves stored secrets for placeholders. Tests may resolve a placeholder with `clientId`, but the operator sends the current Secret value for credential rotation. A failed test returns HTTP 400, whose body is not tenant-safe.

A managed identity is source app UID plus namespace/name, stored in an app-owned mapping with Cleanuparr record ID. List before create and read back after creation. On timeout, relist and resolve the identity before retry; if ambiguous, fail without creating duplicates. A same-name unmanaged record is a conflict, not permission to overwrite it. For managed records, reconcile host, port, URL base, and credential rotation while preserving unrelated fields. Never copy a masked password returned by GET into PUT: use the referenced Secret. Do not cache plaintext credentials in ConfigMaps, status, Events, or the identity mapping.

Creation alone is not readiness: the saved record must pass Cleanuparr's connection test. Report an operation-specific `CleanuparrSyncReady=False` on read/create/update/test failure using public-safe categories. Keep the created ID so retry tests the same record. Disable stops further synchronization but does not silently delete the downloader or its data. Removed references are reported as stale; deletion of saved configuration requires a separate ownership-aware cleanup path, never a torrent-removal API.

## Dependencies and acceptance

#785 supplies Cleanuparr authentication; #792 must not enable client-dependent cleanup before this contract succeeds. Verify first install, repeat reconcile, two clients, masked passwords, credential rotation, missing Secret, anonymous configuration, duplicate names, uncertain POST result, connection-test failure, and redirect rejection. Confirm the wire URL ends in `/transmission/rpc` and that no secret material is observable in diagnostics. The config grants Cleanuparr access to the downloader and its destructive APIs; document that effect next to the opt-in.

## Verified upstream source

[DownloadClientController at v2.10.11](https://github.com/Cleanuparr/Cleanuparr/blob/v2.10.11/code/backend/Cleanuparr.Api/Features/DownloadClient/Controllers/DownloadClientController.cs) and its adjacent request DTOs define these routes and masking semantics.
