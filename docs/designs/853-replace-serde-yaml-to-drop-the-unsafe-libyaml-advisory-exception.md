# Design: Replace serde_yaml to drop the unsafe-libyaml advisory exception

Issue: [853](https://github.com/phaedrus1992/servarr-operator/issues/853)

Target milestone: v1.5.0

Status: reviewed specification (2026-12-01)

## Decision

Replace direct `serde_yaml` dependencies with `yaml_serde = "=0.10.7"`, the maintained YAML organization fork documented in its [official crate documentation](https://docs.rs/yaml_serde/0.10.7/yaml_serde/). Use the new crate name in source so the migration is visible. Validate the selected version on the project's locked Rust toolchain.

Do not select `serde_yaml_ng` for this objective: it still uses the affected `unsafe-libyaml`. Do not substitute `serde_yml`, which has an [unsoundness/unmaintained advisory](https://rustsec.org/advisories/RUSTSEC-2025-0068.html). The original [unsafe-libyaml advisory](https://rustsec.org/advisories/RUSTSEC-2024-0449) defines the dependency to eliminate.

## Surfaces and compatibility

Change the workspace dependency, `crates/servarr-operator/Cargo.toml`, and `crates/servarr-crds/Cargo.toml`. Migrate both CRD emission calls in `controller.rs` and `media_stack_controller.rs`, plus tests in `crd_tests.rs` and `media_stack_tests.rs`. Preserve Value conversions and multi-document Deserializer iteration; testing only `to_string` is insufficient.

Both generated CRD byte streams must remain identical, including order, quoting, indentation, document separators, and final newline. Capture golden outputs using the unchanged serializer on the same source revision before replacing it. Do not bless replacement-generated outputs as the baseline. Compare with the chart's actual generation pipeline as well as the Rust emitters. A byte difference fails this spec's compatibility gate; diagnose serializer options rather than silently weakening equality to semantic YAML equality.

## Dependency and failure contract

Update Cargo.lock normally without changing workspace package versions. Remove the RUSTSEC-2024-0449 ignore only when the locked full dependency graph contains no affected `unsafe-libyaml`. A surviving transitive dependency means the objective remains incomplete; do not hide it with a new advisory exception or alias. Serialization errors propagate through existing Result handling, not panic.

## Acceptance

Both CRD golden byte checks pass. Every docs example parses, including multi-document examples, aliases, and string-versus-number cases. Run CRD tests, operator emitter checks, the repository CRD generation/diff check, and `cargo deny check advisories`; inspect the complete lock graph for the old crate. No new unsafe parser or advisory waiver is introduced. No runtime cluster test is needed for a byte-identical serialization change.

## Review correction

The earlier draft deferred the dependency choice and allowed output changes despite the issue's byte-equality requirement. This design specifies the candidate and preserves the original gate; these are acceptance requirements, not claims that migration tests have already run.
