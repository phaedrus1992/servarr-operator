# Design: servarr-api: system_status_from_* mapper functions are near-identical per app type

Issue: [493](https://github.com/phaedrus1992/servarr-operator/issues/493)

Target milestone: v1.5.0

Status: reviewed specification (2026-12-01)

## Purpose and current mapping

Deduplicate the four private `system_status_from_{sonarr,radarr,lidarr,prowlarr}` functions in `crates/servarr-api/src/servarr_v3.rs` while preserving the public `SystemStatus` type exactly. The earlier draft named a nonexistent start-time output; the actual field is `build_time`.

## Chosen representation

Use one private declarative macro that takes a source model type and adapter function name and emits the existing field mapping. Invoke it once for each of the four SDK `SystemResource` types. This keeps differences in generated external types checked by the compiler and avoids a public trait or a constructor with thirteen positional arguments. Keep all four existing function names/call sites.

The generated mapping is exactly:

| Output field | Conversion |
| --- | --- |
| app_name, version, startup_path, app_data, os_name, os_version, runtime_name, runtime_version | Existing `oo_str(&r.<field>)` |
| build_time | `r.build_time.unwrap_or_default()` |
| is_debug, is_production, is_admin, is_user_interactive | `r.<field>.unwrap_or(false)` |

Preserve nested optional-string semantics: absent outer value and present-null both become the existing empty-string default. Preserve empty-but-present strings and boolean false. Do not add a field, serialize different names, parse timestamps, or normalize OS/version text. If a future SDK changes one field's type, the relevant macro invocation must fail compilation rather than silently discard it.

## Verification

Keep the existing four adapter tests and add a complete fixture for each source type with a distinct sentinel in every field. Assert every output field, not just version and name. For each optional string test absent, null, empty, and nonempty; for booleans test None, Some(false), and Some(true); cover missing build_time. Assert all adapters agree on semantically identical inputs.

Run servarr-api tests and clippy. The macro is private, contains no runtime branch, and introduces no public API or dependency change. No cluster test or new CRD is required.
