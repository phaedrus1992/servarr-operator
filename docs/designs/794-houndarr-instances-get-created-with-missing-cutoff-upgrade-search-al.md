# Design: Houndarr search-mode registration settings

Issue: [#794](https://github.com/phaedrus1992/servarr-operator/issues/794)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Current behavior and API

`HoundarrClient::register` posts a session-authenticated form to `/settings/instances` with `X-CSRF-Token`. It omits the three checkbox fields. `sync_cross_app` skips an existing instance by name, so changing only the create payload cannot fix existing registrations or enforce future config edits.

Add `spec.houndarrSync.searchDefaults` containing `missingEnabled`, `cutoffEnabled`, and `upgradeEnabled`, each default true when this optional object is supplied. For a new registration with no object, use all true. For an existing registration with no object, leave its UI settings alone. This preserves deliberate existing opt-outs; examples include the object so users can explicitly repair existing installs. Expose these fields on `HoundarrSyncSpec`, not a second unrelated appConfig surface.

## Reconciliation and ownership

Create forms encode enabled values as the literal `on`; disabled values are omitted. Preserve `connection_verified=true`, existing CSRF header placement, and disabled HTTP redirect following. An HTTP success containing form errors is not success: read back the expected instance and its three settings. A redirect to login, another origin, an unexpected path, or an unknown response shape fails sync.

When `searchDefaults` is present, synchronize the three fields for operator-created instances. Add typed list/get/update operations returning upstream ID and current settings, and retain those IDs in an app-owned registration mapping keyed by source app UID. Add `spec.houndarrSync.adoptExistingRegistrations: false`. Existing name-only records require that flag plus an exact name/type/URL match and a unique upstream ID; otherwise report `ExistingRegistrationUnmanaged`. Adoption records the source UID/upstream ID mapping before any settings update. The update form preserves all unmodeled batch/cooldown/search-mode fields from the current record, and writes only when the three booleans differ. Do not POST another create to simulate update.

Verified against Houndarr v1.13.3: read the edit form with `GET /settings/instances/{instance_id}/edit` and update using `POST /settings/instances/{instance_id}`. Parse successful controls from the pinned HTML form, preserving batch sizes, caps, cooldowns, scheduling windows, search modes, tag filters, and required identity fields. Preserve the edit-form API-key sentinel `__UNCHANGED__` when credentials did not change; use the current Secret value when rotating. Change only the three checkbox controls, then refetch the edit form and compare. Missing required controls, duplicate control names, unexpected form action/origin, or unparseable form state must abort the update rather than rely on route defaults that would reset existing tuning. Capture these route/form contracts as fixtures. Batch size, hourly cap, and Sonarr search mode are deferred optional scope, avoiding invented limits or fields.

## Acceptance

Test true/false/mixed form encodings, first create, second reconcile with no write, explicit change to false, legacy record with absent config, adoption refusal, login expiry, misleading HTML success, missing CSRF, and failed readback. Never log form payloads, API keys, passwords, cookies, or CSRF values. #786 owns account bootstrap and #775 the future JSON transport; both must preserve these settings semantics.

## Verified upstream source

[Instance routes at v1.13.3](https://github.com/av1155/houndarr/blob/v1.13.3/src/houndarr/routes/settings/instances.py) define create/edit/update and the unchanged-key sentinel.
