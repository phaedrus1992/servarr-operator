# Design: Add property-based tests for AppType serde/schema roundtrip and load_image_overrides

Issue: [#548](https://github.com/phaedrus1992/servarr-operator/issues/548)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Existing contract to preserve

`AppType::as_str()` is a resource key (`ssh-bastion`, `sonarr`), not the serde wire spelling (`SshBastion`, `Sonarr`). The property must check each representation against its own contract; direct equality is wrong. `LEGACY_APP_TYPE_ALIASES` is private to `spec.rs`, so alias/schema properties that consume it belong in that module's test block rather than widening production visibility.

## AppType properties

Use exhaustive tests over `AppType::ALL` for every variant; random selection alone does not guarantee coverage. Serialize each variant to a JSON string and deserialize to the same value. Every serialized value appears exactly once in the generated schema. Every alias deserializes and belongs to the schema; the schema enum equals the union of canonical serde values and aliases, with no duplicates. Generate the schema twice with independent generators and compare normalized JSON. Assert the legacy `Overseerr` spelling yields `Seerr`. Keep key formatting checks separate, including `SshBastion -> ssh-bastion`.

## Image override properties

Refactor `load_image_overrides` behind a private reader-injection helper accepting an environment lookup closure with the same `Result<Option<String>, EnvError>` semantics as `env::var_strict`. Production still passes the real reader and emits the existing diagnostics. Generated tests pass a pure map; they must not mutate process-global environment repeatedly. Preserve existing small `temp_env` integration tests for the wrapper.

Generate independent absent, empty, readable, and unreadable states for each known app's repository/tag keys, plus unknown keys and the legacy Overseerr pair. Assert this truth table:

- Absent repository yields no override, even if tag exists.
- Present empty repository remains an override (defaults later merge it).
- Missing tag becomes an empty string; unreadable repository or tag drops the whole pair.
- A valid current Seerr override wins over the legacy pair.
- If no valid current Seerr entry survives parsing, a valid legacy pair applies and only then adds `seerr` to the legacy set.
- Unknown names create no entries; valid entries retain `IfNotPresent` and empty digest defaults.

Generate results from this independent table, not by invoking the production helper to build expectations. Keep effective-image merge tests distinct from raw override parsing tests.

## Acceptance

Use at least 256 generated cases, shrinking and persisted regression seeds. Ensure all four read states and both precedence paths also have deterministic cases. Tests run in normal parallel workspace tests without unsafe global environment races. No schema, image-selection, warning, or public API behavior changes beyond the testability extraction.
