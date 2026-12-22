use servarr_crds::{AppDefaults, AppType, ServarrAppSpec};

/// Unwraps a `try_for_app` result for a validator, rejecting the CR instead of silently
/// admitting it if the lookup ever fails (#716). Takes the already-computed `Result` (rather
/// than calling `try_for_app` itself) so the failure path is unit-testable directly — `AppType`
/// is a closed enum with an `image-defaults.toml` entry for every variant
/// (`AppDefaults::validate_all_passes_for_every_app_type`), so this branch can't be driven from
/// a real spec, only from a synthetic `Err` in a test.
pub(super) fn require_defaults(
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

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
