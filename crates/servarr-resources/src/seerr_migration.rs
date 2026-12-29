//! When the root init container that changes the owner of the Seerr config files may run
//! (#547).
//!
//! Admission, the Deployment builder, and the reconcile warning share this rule, so they
//! cannot disagree.

use servarr_crds::{AppConfig, ServarrAppSpec};

/// `true` when the spec asks for the ownership migration.
pub fn requested(spec: &ServarrAppSpec) -> bool {
    matches!(spec.app_config, Some(AppConfig::Seerr(ref sc)) if sc.migrate_config_ownership)
}

/// The fields that stop a requested migration.
///
/// The container runs as root. A changed user would make it give the files to a user that the
/// app does not run as. An existing claim can belong to another workload.
pub fn blockers(spec: &ServarrAppSpec) -> Vec<&'static str> {
    // The container writes to whatever is mounted at `/app/config`, under any volume name.
    let at_config = |path: &str| path.trim_end_matches('/') == "/app/config";
    let existing_claim = spec.persistence.as_ref().is_some_and(|p| {
        p.volumes.iter().any(|v| {
            (v.name == "config" || at_config(&v.mount_path)) && v.existing_claim_name.is_some()
        })
    });
    let nfs = spec
        .persistence
        .as_ref()
        .is_some_and(|p| p.nfs_mounts.iter().any(|m| at_config(&m.mount_path)));
    [
        ("uid", spec.uid.is_some()),
        ("gid", spec.gid.is_some()),
        ("security", spec.security.is_some()),
        (
            "persistence.volumes[config].existingClaimName",
            existing_claim,
        ),
        ("persistence.nfsMounts at /app/config", nfs),
    ]
    .into_iter()
    .filter_map(|(field, set)| set.then_some(field))
    .collect()
}
