# Design: webhook.rs is 1943 lines — module-size extraction candidate

Issue: [#658](https://github.com/phaedrus1992/servarr-operator/issues/658)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Behavior-preserving module contract

The current `crates/servarr-operator/src/webhook.rs` combines server configuration, admission JSON types, request handling, async Kubernetes checks, and pure validation. Split it by the following ownership boundaries. Keep the existing `webhook.rs` as the module root so imports of `webhook::run` and `webhook::WebhookConfig` stay valid.

| File under `src/webhook/` | Responsibility |
|---|---|
| `config.rs` | `WebhookConfig`, environment parsing, `parse_webhook_port` |
| `admission.rs` | Admission request/response structs, `WebhookState`, request handler and response formatting |
| `validation.rs` | `validate_spec` orchestration, identity immutability, duplicate-instance Kubernetes lookup |
| `validation/storage.rs` | persistence collision and removed-default-volume checks, associated defaults helper |
| `validation/ssh.rs` | SSH input/security/shell validators and SSH path/username predicates |
| `validation/settings.rs` | app-config pairing, admin credentials, backup, transmission and indexer settings |
| `validation/resources.rs` | port/resource bounds, CPU/memory parsers, gateway host validation |

The root retains `run` and constructs the same TLS server/router, reexporting only `WebhookConfig`. Helpers shared among these modules use `pub(super)` or `pub(in crate::webhook)` as needed; do not make them crate-public merely to satisfy tests. Keep validation ordering exactly as it is today so combined error messages are stable.

## Invariants

Preserve routes, body limits, HTTP responses, admission UID echo, allowed/denied semantics, operation filtering, old-object handling, and failure behavior when Kubernetes lookup fails. Preserve tenant-safe error construction. Move tests with their owning functions; use one private `#[cfg(test)]` helper module for shared fixtures. Do not alter validation rules while moving code.

## Verification

Run existing webhook tests and workspace compilation after extraction. Compare tests for create/update admission, invalid JSON, immutable identity, duplicate instances, Kubernetes API errors, and all security validators. No CRD generation diff or chart changes are expected. Count production lines separately from test blocks: each new module should remain below roughly 500, and none should exceed 800. Update coverage floor paths deliberately; do not lower coverage requirements merely because files moved. Coordinate path moves with #466's validator change to avoid reintroducing an old copied match.
