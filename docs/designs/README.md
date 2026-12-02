# Open 1.x issue designs

These specifications cover the 37 open issues assigned to a `v1.*` milestone in the 2026-12-01 issue query. Reviewed against the release/1.x checkout at `cb086c5`. Each document is an authoritative behavior contract with source links, current-code context, failure rules, and acceptance criteria. Issue text is not copied as a second competing specification.

Review corrections address destructive cleanup ownership, Secret handling, retry and migration behavior, upstream compatibility, and stale assumptions about code already present. The final consistency and document-validation pass completed on 2026-12-02. These documents specify future implementation; acceptance tests described in them have not been run as part of this documentation review.

## Related contracts

- #854 defines public Kubernetes error categories; #855 consumes them; #858 makes Transmission fallback selection explicit.
- #525 preserves each API-key consumer's error semantics while sharing only its per-reconcile Secret read.
- After #835 lands, its explicit Unknown/MissingApiKey health condition supersedes #525's preserved unset-reference skip; admin first-connect semantics remain unchanged.
- #848 describes the existing derived-password Secret implementation and its verification requirements.
- #785/#786 define companion setup; #792/#793/#794 define subsequent settings and registration. #775 describes the versioned migration away from Houndarr's forms.
- #489/#420/#792/#791 must share a consistent cleanup owner and migration policy. Running multiple deletion engines against the same downloads is not an acceptable default.
- #835 supplies bounded observation data; #841 adds loop detection without automatically deleting or unmonitoring content.
- #651 supplies reachability evidence to the architecture decision in #652.

## Deferred work

#790 Readarr support was deferred by the user on 2026-12-02 pending selection of a maintained replacement. Its document retains requirements for future reconsideration; it is not active implementation scope. No product decision remains pending for this documentation review.

## Specifications

- [#865: CI check: every AppType variant has README entry and example](./865-ci-check-every-apptype-variant-has-readme-entry-and-example.md) (v1.5.0)
- [#858: Clarify the Transmission credential fallback arms in controller.rs](./858-clarify-the-transmission-credential-fallback-arms-in-controller-rs.md) (v1.5.0)
- [#855: Read-only Transmission health probe ignores credentials_error](./855-read-only-transmission-health-probe-ignores-credentials-error.md) (v1.5.0)
- [#854: Kube errors collapse to one generic message in tenant conditions](./854-kube-errors-collapse-to-one-generic-message-in-tenant-conditions.md) (v1.5.0)
- [#853: Replace serde_yaml to drop the unsafe-libyaml advisory exception](./853-replace-serde-yaml-to-drop-the-unsafe-libyaml-advisory-exception.md) (v1.5.0)
- [#848: Transmission plaintext rpc-password is group-readable after the 0660 settings mode](./848-transmission-plaintext-rpc-password-is-group-readable-after-the-0660.md) (v1.4.1)
- [#842: Add Sportarr support](./842-add-sportarr-support.md) (v1.5.0)
- [#841: Detect and report looping re-downloads in the *arr apps](./841-detect-and-report-looping-re-downloads-in-the-arr-apps.md) (v1.5.0)
- [#835: Surface *arr health checks and queue state in status and metrics](./835-surface-arr-health-checks-and-queue-state-in-status-and-metrics.md) (v1.5.0)
- [#820: cleanuparr/houndarr/unpackerr config PVCs land on NFS, break SQLite locking](./820-cleanuparr-houndarr-unpackerr-config-pvcs-land-on-nfs-break-sqlite-l.md) (v1.5.0)
- [#794: Houndarr instances get created with missing/cutoff/upgrade search all disabled](./794-houndarr-instances-get-created-with-missing-cutoff-upgrade-search-al.md) (v1.5.0)
- [#793: Auto-register the download client in Cleanuparr](./793-auto-register-the-download-client-in-cleanuparr.md) (v1.5.0)
- [#792: Expose Cleanuparr's own feature toggles in the CRD, default them on](./792-expose-cleanuparr-s-own-feature-toggles-in-the-crd-default-them-on.md) (v1.5.0)
- [#791: Retire manual download-cleanup CronJob once Cleanuparr coverage is confirmed](./791-retire-manual-download-cleanup-cronjob-once-cleanuparr-coverage-is-c.md) (v1.5.0)
- [#790: Readarr support — deferred](./790-readarr-support.md) (original milestone: v1.5.0; implementation deferred)
- [#789: Sync Lidarr into Cleanuparr (CROSS_APP_SYNC_KINDS only covers Sonarr/Radarr)](./789-sync-lidarr-into-cleanuparr-cross-app-sync-kinds-only-covers-sonarr.md) (v1.5.0)
- [#786: Automate Houndarr first-run admin account setup](./786-automate-houndarr-first-run-admin-account-setup.md) (v1.5.0)
- [#785: Automate Cleanuparr first-run account/API-key setup](./785-automate-cleanuparr-first-run-account-api-key-setup.md) (v1.5.0)
- [#777: Cross-app sync failure conditions don't name which instance/kind failed](./777-cross-app-sync-failure-conditions-don-t-name-which-instance-kind-fai.md) (v1.5.0)
- [#775: Investigate/pursue proper JSON API for Houndarr instance config upstream](./775-investigate-pursue-proper-json-api-for-houndarr-instance-config-upst.md) (v1.5.0)
- [#771: Other pre-push hooks (helm-lint, cargo-test-coverage, cargo-hawk) duplicate CI checks](./771-other-pre-push-hooks-helm-lint-cargo-test-coverage-cargo-hawk-duplic.md) (v1.5.0)
- [#760: subgen default image has no arm64 build (dated release tags are amd64-only)](./760-subgen-default-image-has-no-arm64-build-dated-release-tags-are-amd64.md) (v1.5.0)
- [#745: Forward-merge cascade has no build caching — every run compiles the workspace from scratch](./745-forward-merge-cascade-has-no-build-caching-every-run-compiles-the-wo.md) (v1.5.0)
- [#715: No CONTRIBUTING.md](./715-no-contributing-md.md) (v1.5.0)
- [#658: webhook.rs is 1943 lines — module-size extraction candidate](./658-webhook-rs-is-1943-lines-module-size-extraction-candidate.md) (v1.5.0)
- [#652: Revisit the 4-crate split (servarr-api/servarr-crds/servarr-resources/servarr-operator)](./652-revisit-the-4-crate-split-servarr-api-servarr-crds-servarr-resources.md) (v1.5.0)
- [#651: Type-level public-surface audit for servarr-api/servarr-crds needs a reachability method beyond grep](./651-type-level-public-surface-audit-for-servarr-api-servarr-crds-needs-a.md) (v1.5.0)
- [#640: Add mutation testing (cargo-mutants) for reconciler/parsing logic](./640-add-mutation-testing-cargo-mutants-for-reconciler-parsing-logic.md) (v1.5.0)
- [#609: Priority-tiered resource scheduling: keep Plex from starving under *arr download load](./609-priority-tiered-resource-scheduling-keep-plex-from-starving-under-ar.md) (v1.5.0)
- [#548: Add property-based tests for AppType serde/schema roundtrip and load_image_overrides](./548-add-property-based-tests-for-apptype-serde-schema-roundtrip-and-load.md) (v1.5.0)
- [#547: Seerr config-ownership migration container has no opt-out for PSA-restricted namespaces](./547-seerr-config-ownership-migration-container-has-no-opt-out-for-psa-re.md) (v1.5.0)
- [#525: Dedup ServarrClient's apiKeySecret read between sync_admin_credentials and check_api_health](./525-dedup-servarrclient-s-apikeysecret-read-between-sync-admin-credentia.md) (v1.5.0)
- [#493: servarr-api: system_status_from_* mapper functions are near-identical per app type](./493-servarr-api-system-status-from-mapper-functions-are-near-identical-p.md) (v1.5.0)
- [#489: First-class optional download-cleanup support](./489-first-class-optional-download-cleanup-support.md) (v1.5.0)
- [#466: Audit and guard other operator_reserved_mounts-style drift-prone duplicated lists](./466-audit-and-guard-other-operator-reserved-mounts-style-drift-prone-dup.md) (v1.5.0)
- [#420: feat: detect and clean up stalled/dead torrents in Transmission](./420-feat-detect-and-clean-up-stalled-dead-torrents-in-transmission.md) (v1.5.0)
- [#385: ErsatzTV support](./385-ersatztv-support.md) (v1.5.0)
