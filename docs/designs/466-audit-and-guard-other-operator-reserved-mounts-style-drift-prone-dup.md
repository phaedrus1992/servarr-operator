# Design: Audit and guard other operator_reserved_mounts-style drift-prone duplicated lists

Issue: [#466](https://github.com/phaedrus1992/servarr-operator/issues/466)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Scope and current locations

Guard all five registries from the issue. The admission validator lives in `crates/servarr-operator/src/webhook.rs`, not `servarr-api/src/webhook.rs`. Coordinate its location with #658. The SSH managed environment list is security-relevant and must not be omitted from this work.

## Registry contracts

1. Add `AppConfig::app_type(&self) -> AppType` in `crates/servarr-crds/src/v1alpha1/app_config.rs` using an exhaustive match with no wildcard. Admission compares this result to `spec.app`. Test every existing variant with its matching and at least one mismatching app; adding a config variant must require a match arm.
2. Keep app-to-client-kind mapping explicit and exhaustive over `AppType`, returning `None` for deliberately unsupported types with a short rationale. Consumer capability lists remain separate: a client-kind existing does not mean Maintainerr, Cleanuparr, and Houndarr all support it. Test each consumer against its supported kinds and coordinate with #789 rather than broadening every consumer accidentally.
3. Centralize API-key environment selection in a pure helper used by rendering. For Sonarr, Radarr, Lidarr, and Prowlarr, assert exact expected `APP__AUTH__APIKEY` names, Secret key selectors, and absence when configuration is not applicable. An exhaustive match requires explicit decisions for newly added app types.
4. Use one Bazarr init descriptor in `servarr-resources` for ConfigMap name/key, volume name, mount path, and applicability. Both ConfigMap construction and Deployment construction consume it. Rendered-resource tests compare the actual ConfigMap keys, volume references, and init-container mounts; shared constants alone cannot prove the renderer uses them.
5. Extract SSH managed names into a shared private constant/helper used by filtering. Keep all six names: `SSH_USERS`, `SSH_ENABLE_PASSWORD_AUTH`, `TCP_FORWARDING`, `GATEWAY_PORTS`, `SFTP_MODE`, `SFTP_CHROOT`. Test hostile user overrides for each, including settings that the operator intentionally omits in a given mode. Deriving the protected list only from currently emitted variables would allow bypasses when a setting is disabled.

## Verification

Use actual rendered behavior on one side of each assertion, not two copies of the same expected table. Iterate supported app types and relevant SSH modes. Demonstrate a deleted table row or mismatched mount key causes a test failure; do not invent an impossible runtime enum variant. Preserve current behavior and serialization; intentional feature additions belong to their own specs. All five contracts must be represented in completion evidence, even if delivered through multiple PRs.
