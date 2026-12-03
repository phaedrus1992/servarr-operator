# Design: versioned Houndarr JSON registration contract

Issue: [#775](https://github.com/phaedrus1992/servarr-operator/issues/775) · v1.5.0

## Deliverable

This issue is an upstream API investigation and proposal. Its completion artifact is an evidence-backed API proposal and an upstream compatibility decision, not a speculative client implementation. The current operator `crates/servarr-api/src/houndarr.rs` uses login/session/CSRF forms and `/api/status`; `image-defaults.toml` pins v1.13.3. Preserve that working transport until a released upstream version implements the accepted contract.

## Proposed API requirements

Propose versioned authenticated JSON instance CRUD with stable instance IDs and a stable operator-provided external identity composed of namespace and ServarrApp UID. The API must expose supported app kinds and explicit search policy fields, validate URLs and field ranges, and return structured validation errors without returning stored API keys. Credential omission on update means preserve; explicit rotation must be distinguishable. Unknown fields must not silently erase server-owned policy.

A list result must include stable identity and enough nonsecret fields for comparison. Create must reject duplicate external identity with a conflict response; update must support an ETag/version precondition to prevent lost UI edits. Repeated identical requests are idempotent. Delete is restricted to entries associated with the operator's external identity, never all entries of a kind. Pagination and authentication scope are part of the proposal, with fixtures for multiple pages and revoked credentials. Paths and exact auth mechanism remain **proposed upstream API**, not claimed endpoints.

## Client transition

After an upstream release is available, capture its exact schema, release tag, endpoint paths, auth scheme and error fixtures in this document before implementing the JSON adapter. Select transport from a trusted explicit capability/version check. A 401, 403, 429, 5xx, timeout, or malformed response must not trigger fallback to the form client; doing so can duplicate writes or hide auth failures. Unsupported-version detection may select the legacy form transport before any mutation.

Keep `CrossAppSync` behavior consistent across adapters and #794 search toggles. Preserve manual instances and use read/compare/update rather than create on every reconcile. Retain existing form support through a documented operator release compatibility window; removal requires a separate migration note and minimum Houndarr version.

## Acceptance

The investigation records source version, supported route inventory, draft contract, and maintainer outcome. If upstream declines or has no release, record that outcome and retain the form client; do not mark a client migration implemented. Contract tests for a future adapter must cover create conflict/relist, stale update precondition, secret redaction, pagination, unsupported capability, and no fallback after failed mutations. Preparing an upstream proposal is in scope; sending messages or opening an upstream contribution needs the user's separate authorization.

Source: [Houndarr v1.13.3](https://github.com/av1155/houndarr/tree/v1.13.3), and local `crates/servarr-api/src/houndarr.rs`.
