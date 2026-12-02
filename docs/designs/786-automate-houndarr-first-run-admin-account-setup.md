# Design: Houndarr first-run admin bootstrap

Issue: [#786](https://github.com/phaedrus1992/servarr-operator/issues/786) · v1.5.0

## Configuration

The existing generic admin reference is `spec.adminCredentials.secretName`; Houndarr sync separately has `spec.houndarrSync.adminCredentialsSecret`. Bootstrap uses the generic reference. Sync resolves the generic reference when present, otherwise the legacy reference. If only the legacy reference exists, it authenticates sync but does not opt into bootstrap; if both exist, require equal names and reject a mismatch. With neither reference, report missing credentials and make no setup or login attempt. A future removal of the legacy field is a separate API migration. Secrets stay in the app namespace and remain user-owned with `username` and `password` keys.

## Verified pinned route

Current image is Houndarr v1.13.3. [Its pages route](https://github.com/av1155/houndarr/blob/v1.13.3/src/houndarr/routes/pages.py) serves GET `/setup`; initialized instances redirect 302 to `/login`. POST `/setup` takes form fields `username`, `password`, `password_confirm`; successful setup redirects 303 to `/login`, existing setup redirects 302, invalid input returns 422. Username normalization is trim/lowercase with 3–32 ASCII lowercase letters, digits, underscore, dot or dash; password minimum is eight characters. Do not expose the password in validation errors.

Use a dedicated bootstrap method before `HoundarrClient::new` login. Disable automatic redirects, check same-origin Location values, and never forward credentials to redirects. GET login first: 302 `/setup` identifies an uninitialized instance; a normal login page identifies existing setup. POST setup only for the former. After any setup outcome, use the existing login implementation and require both expected cookies; a redirect alone is not proof of successful bootstrap. Existing session/CSRF handling stays intact for authenticated mutations. Capture pinned setup middleware behavior in a request fixture, because the setup page is pre-authentication and must not be assumed to require an authenticated session's CSRF cookie.

## Safety and failure behavior

Run bootstrap only against the operator-generated Service for this CR, with one replica and serialized reconcile for the app. An initialized account is never reset or renamed. A lost setup response is followed by login using the supplied credentials; success proves ownership, failure reports `BootstrapCredentialsRejected` and does not repeat setup blindly. Do not persist passwords or cookies in status; no credential-bearing Debug or raw HTML in public messages. A 422 is a configuration failure; 429 honors retry-after; transport failures requeue with bounded backoff.

The upstream first-run check and two setting writes are not an atomic claim protocol. Restrict first-run access to the operator/trusted cluster network, withhold operator-created public routes until bootstrap and login succeed, and state that a concurrent untrusted setup request cannot be made safe merely by retry logic. Existing routes are not withdrawn on ordinary later login failure. Operator replica coordination must prevent concurrent setup attempts; do not rely on an in-memory flag across replicas.

## Status and acceptance

Add `BootstrapReady` to status aggregation. Report missing Secret, invalid credentials, setup rejected, retrying, or ready with a tenant-safe reason. Cross-app sync waits for ready when bootstrap was requested; legacy manually initialized installations continue through the existing login path. No automatic password rotation is introduced by changing the Secret after setup; the resulting auth mismatch requires a documented manual password update.

Touch `crates/servarr-api/src/houndarr.rs`, controller orchestration/status, webhook validation of the two references, and admin-credentials documentation. Tests cover uninitialized setup and exact three form fields, existing account, 422, redirect to another origin, missing cookies, setup-response timeout followed by successful login, conflicting Secret references, and repeat reconcile. Run a fresh v1.13.3 fixture and verify login plus instance sync without a UI step.
