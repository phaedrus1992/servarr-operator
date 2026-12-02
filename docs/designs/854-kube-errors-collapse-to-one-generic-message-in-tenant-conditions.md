# Design: Kube errors collapse to one generic message in tenant conditions

Issue: [854](https://github.com/phaedrus1992/servarr-operator/issues/854)

Target milestone: v1.5.0

Status: reviewed specification (2026-12-01)

## Purpose and compatibility

Add useful closed error categories to `kube_err_public_summary` in `crates/servarr-api/src/k8s.rs`. Preserve the numeric HTTP status currently asserted by unit and property tests; adding categories must not remove it.

## Public representation

Introduce private `KubePublicCategory::{Forbidden, NotFound, Timeout, Other}`. Render API errors as `Kubernetes API error (status: <code>, category: <category>)`, and non-API errors as `Kubernetes client error (category: <category>)`.

| Input | Category |
| --- | --- |
| API code 403 | Forbidden |
| API code 404 | NotFound |
| API code 408 or 504 | Timeout |
| Other API code | Other |
| Non-API error with a typed timeout cause | Timeout |
| All other non-API errors, including auth/exec and refused connection | Other |

Use typed error variants and `std::error::Error::source()` with a bounded traversal of at most 16 causes. Downcast supported transport causes to their typed timeout checks, including `std::io::ErrorKind::TimedOut`. Inspect the locked kube transport types when adding downcasts; an unknown type stays Other. Never classify by searching `Display` text, API message, or untrusted reason. Do not change `is_kube_not_found` or permission predicates: they govern behavior independently of presentation.

## Security

Public formatting contains only fixed text, the numeric status, and enum spelling. SecretError's non-Kube variants retain their existing curated Secret/key naming semantics. Do not introduce new raw-error logging: existing `kube_err_summary` can contain exec-plugin output and endpoint details, so its name does not make it safe for tenant output or new debug dumps.

## Verification and touchpoints

Update API unit/property tests to retain arbitrary numeric status and reject seeded text in every variant. Cover 401,403,404,408,429,500,504; timed-out I/O wrapped as a service error; refused connection; auth plugin output containing a token; and a message containing the word timeout with a non-timeout type. The latter must remain Other. Test bounded cause traversal. Preserve both summaries on SecretError and confirm #855 consumes only the public one.

Update diagnostic wording documentation and CHANGELOG; no schema or retry-policy changes.
