# Design: Read-only Transmission health probe ignores credentials_error

Issue: [855](https://github.com/phaedrus1992/servarr-operator/issues/855)

Target milestone: v1.5.0

Status: reviewed specification (2026-12-01)

## Purpose and current behavior

`check_api_health` in `crates/servarr-operator/src/controller.rs` calls `TransmissionAccess.client.is_healthy()` but ignores `credentials_error` and `credentials_incomplete`. The shared resolver already retains the first tenant-safe Secret read error. A successful anonymous probe currently loses that context.

## Condition contract

Retain the existing probe result's status and reason: true/Healthy, false/Unhealthy, or Unknown/ApiError. For incomplete credentials, append exactly this suffix to its message:

` ; adminCredentials unavailable (<public category>); probe used unauthenticated access`

Use `credentials_error` when present; otherwise use fixed `incomplete credentials`. The prefix is the ordinary healthy/unhealthy result or the API error's public summary. Never append a log summary or raw response. An anonymous success reports reachability only; it does not claim that authentication was configured. `AdminCredentialsConfigured` remains the separate authentication signal.

Complete credentials and intentionally absent admin credentials receive no suffix. Existing health throttling retains the previous condition unchanged; the annotation updates on the next eligible probe. Do not perform another Secret read or rebuild the shared client to produce this message. On shared-constructor failure, report Unknown/ApiError with a fixed public construction-failure summary rather than exposing the resolver's log-only string.

## Boundaries

Put formatting in a small pure helper in the existing health-related module or a new `controller/health.rs`; avoid adding unrelated logic to the large controller. #858 owns explicit fallback selection, #854 owns public Kubernetes error categories. This issue does not relax the destructive path's incomplete-credentials guard.

## Verification

Test each probe result with complete, absent, incomplete-with-category, and incomplete-without-category credentials. Include successful anonymous RPC after a forbidden Secret read, malformed UTF-8, shared-constructor failure, and throttled status retention. Seed response bodies and credential strings and assert they are absent from conditions. Ensure no additional Secret GET or RPC is issued by formatting. Update troubleshooting and CHANGELOG.
