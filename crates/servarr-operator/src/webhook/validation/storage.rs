use servarr_crds::{
    AppDefaults, AppType, NfsServerSpec, PersistenceSpec, ServarrAppSpec, check_directory,
};

use super::quantity::{Amount, parse_quantity};

/// Unwraps a `try_for_app` result for a validator, rejecting the CR instead of silently
/// admitting it if the lookup ever fails (#716). Takes the already-computed `Result` (rather
/// than calling `try_for_app` itself) so the failure path is unit-testable directly — `AppType`
/// is a closed enum with an `image-defaults.toml` entry for every variant
/// (`AppDefaults::validate_all_passes_for_every_app_type`), so this branch can't be driven from
/// a real spec, only from a synthetic `Err` in a test.
fn require_defaults(
    result: Result<AppDefaults, String>,
    app: &AppType,
    context: &str,
    errors: &mut Vec<String>,
) -> Option<AppDefaults> {
    match result {
        Ok(defaults) => Some(defaults),
        Err(_) => {
            errors.push(format!(
                "internal error: no compiled defaults for app type '{app}' -- {context} could \
                 not be validated; this indicates a broken image-defaults.toml entry"
            ));
            None
        }
    }
}

/// Runs the same merge + collision checks `AppDefaults::resolve_persistence` runs at
/// reconcile time — same-list duplicate volume/nfsMount names, mount-path collisions,
/// volume-name collisions (including a name matching one the operator reserves for itself),
/// and a non-canonical `..` mountPath segment — so a colliding spec is rejected at
/// `kubectl apply` time instead of only surfacing later as a reconcile-time `ReconcileError`
/// (#486).
pub(super) fn validate_persistence_collisions(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let Some(defaults) = require_defaults(
        AppDefaults::try_for_app(&spec.app),
        &spec.app,
        "persistence",
        errors,
    ) else {
        return;
    };
    if let Err(e) = defaults.resolve_persistence_for_spec(spec) {
        errors.push(e);
    }
}

fn mount_paths(spec: &ServarrAppSpec) -> impl Iterator<Item = &String> {
    spec.persistence.iter().flat_map(|p| {
        let volumes = p.volumes.iter().map(|v| &v.mount_path);
        volumes.chain(p.nfs_mounts.iter().map(|m| &m.mount_path))
    })
}

/// Refuse a new `mountPath` with an empty segment. A path that the stored app already holds
/// stays, so an upgrade does not stop later writes of that app.
pub(super) fn validate_empty_segments(
    spec: &ServarrAppSpec,
    old: Option<&ServarrAppSpec>,
    errors: &mut Vec<String>,
) {
    let held: Vec<&String> = old.into_iter().flat_map(mount_paths).collect();
    for path in mount_paths(spec).filter(|p| p.contains("//") && !held.contains(p)) {
        errors.push(format!("mountPath '{path}' must not hold an empty segment"));
    }
}

/// `removedDefaultVolumes` names a compiled default volume to drop. A typo
/// silently no-ops (the tombstone matches nothing), so reject any entry that
/// doesn't match one of this app type's actual default volume names.
pub(super) fn validate_removed_default_volumes(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let Some(ref persistence) = spec.persistence else {
        return;
    };
    if persistence.removed_default_volumes.is_empty() {
        return;
    }
    let Some(defaults) = require_defaults(
        AppDefaults::try_for_app(&spec.app),
        &spec.app,
        "removedDefaultVolumes",
        errors,
    ) else {
        return;
    };
    for name in &persistence.removed_default_volumes {
        if !defaults.persistence.volumes.iter().any(|v| &v.name == name) {
            errors.push(format!(
                "persistence.removedDefaultVolumes references '{name}', which is not a default \
                 volume for app type '{}'",
                spec.app
            ));
        }
    }
}

/// The path of an NFS export is absolute. The root `/` is a valid export.
pub(super) fn validate_nfs_paths(persistence: Option<&PersistenceSpec>, errors: &mut Vec<String>) {
    for mount in persistence.iter().flat_map(|p| &p.nfs_mounts) {
        if mount.path == "/" {
            continue;
        }
        if let Err(reason) = check_directory(&mount.path) {
            errors.push(format!(
                "persistence.nfsMounts '{}': path '{}': {reason}",
                mount.name, mount.path
            ));
        }
    }
}

/// Each claim size is a Kubernetes quantity.
pub(super) fn validate_volume_sizes(
    persistence: Option<&PersistenceSpec>,
    errors: &mut Vec<String>,
) {
    for volume in persistence.iter().flat_map(|p| &p.volumes) {
        check_size(
            &format!("persistence.volumes '{}': size", volume.name),
            &volume.size,
            errors,
        );
    }
}

/// A claim size is a quantity above zero. An omitted size gets a serde default, so an empty
/// string is a value that the user wrote.
pub(super) fn check_size(label: &str, size: &str, errors: &mut Vec<String>) {
    let reason = match parse_quantity(size) {
        Err(reason) => reason,
        Ok(amount) if amount == Amount::default() => "is not above zero",
        Ok(_) => return,
    };
    errors.push(format!(
        "{label} ({size}) {reason}; use a value such as \"10Gi\""
    ));
}

/// Each media path and the external root of `spec.nfs` are absolute, also a path that no
/// enabled app mounts, and the claim of an in-cluster server has a size.
///
/// Returns `true` when a path is refused.
pub(crate) fn check_nfs_spec(nfs: &NfsServerSpec, errors: &mut Vec<String>) -> bool {
    if nfs.deploy_in_cluster() {
        check_size("spec.nfs.storageSize", &nfs.storage_size, errors);
    } else if nfs.external_server.is_none() {
        return false;
    }
    let before = errors.len();
    check_nfs_paths(nfs, errors);
    errors.len() > before
}

/// The media paths and, for an external server, its root. The root may be empty.
fn check_nfs_paths(nfs: &NfsServerSpec, errors: &mut Vec<String>) {
    let external = nfs.external_server.is_some();
    for (field, path) in [
        ("moviesPath", &nfs.movies_path),
        ("tvPath", &nfs.tv_path),
        ("musicPath", &nfs.music_path),
        ("movies4kPath", &nfs.movies_4k_path),
        ("tv4kPath", &nfs.tv_4k_path),
    ]
    .into_iter()
    .chain(external.then_some(("externalPath", &nfs.external_path)))
    {
        if path != "/"
            && !(field == "externalPath" && path.is_empty())
            && let Err(reason) = check_directory(path)
        {
            errors.push(format!("spec.nfs.{field} '{path}': {reason}"));
        }
    }
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
