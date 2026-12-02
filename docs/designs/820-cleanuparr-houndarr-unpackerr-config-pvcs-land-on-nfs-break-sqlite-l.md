# Design: Require an explicit config-storage policy for companion apps

Issue: [#820](https://github.com/phaedrus1992/servarr-operator/issues/820)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Current behavior and scope

`PvcVolume.storage_class` is a String; empty becomes omitted `storageClassName` in `pvc.rs::build_one`, selecting the cluster default. `existingClaimName` skips PVC creation. Do not hardcode `openebs-hostpath`, infer filesystem behavior from a StorageClass name, or claim all companion apps use SQLite: the reported issue includes Unpackerr, whose storage needs differ. This policy covers newly created companion config claims for Cleanuparr, Houndarr, and Unpackerr to make placement explicit.

## Policy and precedence

Add operator configuration `DEFAULT_CONFIG_STORAGE_CLASS` (optional nonempty class name), chart value `defaultConfigStorageClass`, and a `PvcVolume.allowClusterDefault` boolean default false for the protected config claims. Apply precedence: existingClaimName; explicit nonempty storageClass; configured operator default; explicit allowClusterDefault true; otherwise block creation with `ConfigStorageReady=False`, reason `StorageClassRequired`. Never silently guess a local provisioner. The operator default is an administrator selection, not proof of SQLite compatibility; docs require a provider with the locking semantics the app needs, commonly local or block-backed storage.

Validate the chosen class exists before creating a new claim. Permission denial or API failure is Unknown and does not create the claim. An explicit class can be NFS by deliberate administrator choice; document that override and warn that the operator cannot establish locking correctness from the StorageClass API. Do not reject arbitrary CSI provisioners by name. Set the selected `storageClassName` in the generated manifest so admission defaults cannot change the decision later.

## Existing claims and upgrades

Read existing PVCs before applying desired storage defaults. Existing managed PVCs keep their actual storage class, size, binding and data; a new operator default must not trigger an immutable-field patch or deletion/recreation. Report a migration advisory for protected claims that inherited defaults. ExistingClaimName remains authoritative and is never adopted, mutated, or deleted. Empty `storageClass` retains its old cluster-default meaning outside protected config volumes.

Migration requires a consistent backup, stopping the app, creating a new explicit-class claim, restoring with correct ownership, switching through `existingClaimName`, and verifying the app before retiring the old claim. For SQLite, copy only after shutdown or use the app's supported online backup mechanism; copying a live database and WAL independently is not a backup. Do not introduce emptyDir plus periodic database copying as a substitute for durable storage.

## Acceptance

Cover all precedence branches, explicit opt-in to cluster default, missing/forbidden StorageClass, a bound old claim on NFS, pending old claim, existing external claim, changed operator default, and no unsafe fallback when resolution fails. Resource tests assert exact `storageClassName`. Controller tests assert no PVC delete/recreate on upgrade. Document operator configuration and a concrete stopped-app migration example using user-provided class names.
