# Design: explicit Seerr ownership migration

Issue: [#547](https://github.com/phaedrus1992/servarr-operator/issues/547) · v1.5.0

## Contract

Add `spec.appConfig.seerr.migrateConfigOwnership: bool`, with Rust, serde, and CRD default **false**. This follows the issue's default-off requirement and makes root filesystem mutation an explicit choice. The previous draft incorrectly defaulted it true. No annotation alias is needed.

In `crates/servarr-crds/src/v1alpha1/app_config.rs`, extend `SeerrConfig`. An absent `appConfig`, absent Seerr config, or absent field all mean false. Propagate the same typed config through MediaStack's existing per-app configuration. Reject a Seerr config on another AppType using the current webhook variant check.

## Rendering and compatibility

In `crates/servarr-resources/src/deployment.rs::build_init_containers`, inject `migrate-config-ownership` only when the flag is true AND every current gate remains true: AppType is Seerr; uid, gid, and security are all absent; the config claim is operator-provisioned rather than `existingClaimName`. Explicit true must not bypass those safeguards. If true is combined with any incompatible override, admission should reject it with the conflicting field names; reconcile must also avoid rendering the container for older objects that bypass admission.

Keep the existing narrowly mounted `/app/config` volume, non-following `chown -h`, bounded capability set, and resumable traversal. Do not broaden permissions or chown arbitrary mounts. No root container is injected when false; the primary container retains its existing nonroot identity.

This changes the migration default on upgrade. Existing installations that still need Overseerr-to-Seerr ownership repair must set true before rolling out the upgraded operator; established volumes already owned by 1000:1000 need no migration. Document the change in upgrade guidance and CHANGELOG. PSA-restricted namespaces cannot use the root migration even with true; their administrator must prepare permissions outside the restricted workload. Do not claim that this flag alone makes every custom Seerr pod PSA-compatible.

## Acceptance

Cover absent appConfig, empty Seerr config, explicit false, and true. True renders the container only with all ownership gates satisfied. Independently test uid, gid, security, and existing-claim exclusions even when admission is bypassed. Confirm serialized/schema defaults are false and generated CRDs agree. A restricted-PSA smoke fixture with prepared config permissions starts with false; a migration fixture with mismatched ownership is repaired with true and survives a repeated run. Update `docs/admin-credentials.md` only if relevant; the migration instructions belong in Seerr migration/upgrade docs and examples.
