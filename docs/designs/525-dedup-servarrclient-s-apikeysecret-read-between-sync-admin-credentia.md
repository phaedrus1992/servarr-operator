# Design: Dedup ServarrClient's apiKeySecret read between sync_admin_credentials and check_api_health

Issue: [525](https://github.com/phaedrus1992/servarr-operator/issues/525)

Target milestone: v1.5.0

Status: reviewed specification (2026-12-01)

## Purpose and baseline

Avoid the repeated GET of the same `apiKeySecret` in admin sync and API health for Sonarr, Radarr, Lidarr, and Prowlarr. Distinguish an unset reference from a configured but unreadable Secret: only the former permits the existing first-connect empty-key admin path.

## Per-reconcile state

Add a private lazy cache in `controller/servarr_access.rs` scoped to one reconcile invocation. It stores `UnsetReference`, `Key(String)`, or `SecretReadFailure { public, log }`; initialization happens only when a participating consumer reaches its current Secret-read point. Pass the mutable cache sequentially to both consumers. Do not derive Debug over key contents. Do not retain it in global Context or across reconciles.

Read the configured Secret once, after any existing key provisioning in reconcile. Cache errors as well as success. Admin-username/password reads retain their current precedence; an earlier failure there must not cause a needless API-key GET. Health disabled/throttled paths must not initialize the cache. The promised bound is one GET of this API-key reference for these two consumers, not one GET of all Secrets in reconcile.

Client construction remains at each caller, preserving its URL override and error branch. This intentionally avoids sharing a client before the two callers' eligibility and URL are known. A client-construction error is not a cached Secret read failure.

## Consumer behavior

| Cache outcome | Admin credential sync | API health |
| --- | --- | --- |
| UnsetReference | Construct client with empty key, preserving first-connect behavior | Skip and return no new conditions |
| Key | Use key | Use key |
| SecretReadFailure | Unknown/ApiKeyReadError, public message | Unknown/SecretReadError, public message |

Constructor failure remains admin False/SyncFailed or health Unknown/ApiError. Preserve the existing admin configure call's 401 special case (no replacement condition). A Kubernetes 404 for a configured Secret, missing data/key, invalid UTF-8, or forbidden read is a failure, never UnsetReference. Never publish the stored log summary in status.

The table preserves behavior for #525 in isolation. #835 deliberately changes the health-only UnsetReference outcome to Unknown/MissingApiKey when observation is enabled; that later observation contract takes precedence when both changes are present. It must consume the same cache after its throttle gate, without issuing a duplicate GET. Admin first-connect behavior is unaffected.

## Scope and acceptance

Update reconcile and both helpers' call signatures plus direct-call fixtures. Keep SABnzbd, Seerr, Jellyfin, Tautulli, and Transmission paths independent. Existing tests must still assert exact reason/status behavior.

Mock API-key GET count equals one when both consumers use it, zero when neither reaches it, one on shared failure, and one again on the next reconcile. Test rotation is observed in a later reconcile; health throttling does not trigger a read; admin credential failure preserves precedence; absent reference and configured-but-missing Secret behave differently; client-construction failures remain distinct. No CRD changes.
