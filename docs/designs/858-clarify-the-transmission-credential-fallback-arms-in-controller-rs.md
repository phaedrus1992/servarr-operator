# Design: Clarify the Transmission credential fallback arms in controller.rs

Issue: [858](https://github.com/phaedrus1992/servarr-operator/issues/858)

Target milestone: v1.5.0

Status: reviewed specification (2026-12-01)

## Purpose and current behavior

Make the existing Transmission fallback decisions explicit without weakening authentication. The target is `transmission_verify_client` in `crates/servarr-operator/src/controller.rs`, not a replacement for `resolve_transmission_access`. The latter already distinguishes incomplete credentials from client-construction failure in `controller/transmission_access.rs`.

## Selection contract

The verification helper is called after admin username/password have been read successfully and an anonymous `session_set_auth` receives 401. Its supplied username/password are therefore usable even if the earlier shared resolution failed.

| Shared resolution | Verification client |
| --- | --- |
| `Some(Ok(access))`, complete credentials | Clone the existing client handle as today; retain its shared session-ID cache. |
| `Some(Ok(access))`, incomplete credentials | Construct an authenticated client from the successfully read helper arguments. |
| `Some(Err(_))` | Construct an authenticated client from helper arguments; do not expose the stored log summary. |
| `None` | Construct an authenticated client from helper arguments. |

Use explicit match arms and one shared private constructor for the last three results. Emit a bounded debug message identifying `shared`, `incomplete`, `construction_failed`, or `unresolved`. Never format the client or credentials. A failed fresh constructor returns the existing error path; it never returns an anonymous client.

The read-only health arm must explicitly recognize incomplete credentials and use #855's condition annotation. It may use the anonymous shared client for that read-only probe. The destructive download-health path must continue failing closed on incomplete credentials.

## Verification

Extend existing `transmission_verify_client_*` tests with all four rows and invalid URL failure. Assert the shared client reuses its handshake; fallback RPC requests contain correct authentication. Test incomplete health credentials independently from destructive cleanup, which must make zero removal requests. Capture logs with seeded credentials and ensure no values appear.

No CRD changes. Coordinate #855 so one implementation owns the health branch. Document diagnostic changes in troubleshooting and CHANGELOG.
