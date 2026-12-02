# Design: CI check: every AppType variant has README entry and example

Issue: [#865](https://github.com/phaedrus1992/servarr-operator/issues/865)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Current state and defect correction

The README already has Unpackerr, Cleanuparr, and Houndarr rows, so the old #836 dependency is satisfied in this checkout. Add a Rust integration test in `crates/servarr-crds/tests/docs_coverage_tests.rs`, run by ordinary workspace tests. Derive paths from `CARGO_MANIFEST_DIR` (two parents to workspace root), not the process working directory.

## Naming and content contract

For each `AppType::ALL` value, use `as_str()` for `docs/examples/<key>.yaml`. This correctly produces `ssh-bastion.yaml`; lowercasing the serde variant would produce the wrong `sshbastion.yaml`. Use serde serialization for the canonical display/wire name. README coverage means a row's first cell in the `Supported Applications` table matches that canonical name case-insensitively, not a substring anywhere in the file. Thus `SABnzbd` is accepted for `Sabnzbd`, while an incidental prose mention is not.

Parse each example as YAML using the repository's YAML test dependency (or the replacement from #853). Find a `ServarrApp` document with `apiVersion: servarr.dev/v1alpha1` and the expected `spec.app` value. The field is `spec.app`, not `appType`. Deserialize the scalar as `AppType` and require canonical spelling for these canonical examples. Reject missing files, malformed YAML, missing/incorrect kind or app, and duplicate matching app documents. Ignore unrelated documents in a multi-document example only after parsing them successfully.

The test reports all missing/mismatched entries together with paths and app names. Legacy aliases such as Overseerr do not require an extra README row or example; they remain covered by schema/serde compatibility tests. `AppType::ALL` remains the inventory source; this check does not prove the manually maintained ALL list includes every enum variant, so retain the existing enum/schema inventory guards.

## Acceptance

Current README and examples pass. Fixture-level tests of the checker reject an absent row, prose-only mention, wrong filename, `spec.appType`, incorrect app, malformed YAML, and duplicate matching documents. The real check must find SshBastion and accept README capitalization for SABnzbd. Run from both workspace root and package directory. Do not add a new standalone CI job if existing workspace tests already execute it.
