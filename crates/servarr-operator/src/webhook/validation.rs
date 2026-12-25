use kube::Client;
use kube::api::{Api, ListParams};
use servarr_api::k8s::{kube_err_public_summary, kube_err_summary};
use servarr_crds::{ServarrApp, ServarrAppSpec};
use tracing::{debug, warn};

pub(crate) use storage::check_nfs_spec;

use file_server::validate_file_server;
use resources::{validate_gateway_hosts, validate_port_ranges, validate_resource_bounds};
use servarr_crds::MediaStackSpec;
use settings::{
    validate_admin_credentials, validate_admin_secret_not_derived, validate_app_config_match,
    validate_backup_retention, validate_backup_schedule, validate_cleanuparr_config,
    validate_download_loop_detection, validate_houndarr_admin_credentials,
    validate_indexer_definition_names, validate_seerr_migration, validate_transmission_settings,
};
use ssh::{validate_ssh_bastion_inputs, validate_ssh_security_context};
use storage::{
    validate_empty_segments, validate_nfs_paths, validate_persistence_collisions,
    validate_removed_default_volumes, validate_volume_sizes,
};

mod file_server;
mod quantity;
mod resources;
mod settings;
mod ssh;
mod storage;

/// Check the quantities and storage paths of a `MediaStack` through the apps that it makes
/// (#1084).
pub(super) fn validate_media_stack(
    object: &serde_json::Value,
    old_object: Option<&serde_json::Value>,
) -> Result<(), String> {
    if is_unchanged_spec(object, old_object) {
        return Ok(());
    }
    let spec = object
        .get("spec")
        .ok_or_else(|| "missing spec field".to_string())?;
    let stack: MediaStackSpec =
        serde_json::from_value(spec.clone()).map_err(|e| format!("invalid spec: {e}"))?;

    let mut errors = Vec::new();
    // A bad `spec.nfs` path shows in each app that mounts it, so the NFS path checks of the
    // apps wait until it is fixed.
    let bad_stack_path = stack
        .nfs
        .as_ref()
        .is_some_and(|nfs| check_nfs_spec(nfs, &mut errors));
    let name = object["metadata"]["name"].as_str().unwrap_or_default();
    let namespace = object["metadata"]["namespace"].as_str().unwrap_or_default();
    let held = stored_children(old_object, name, namespace);
    // The reconciler expands the enabled apps only.
    for app in stack.apps.iter().filter(|app| app.enabled) {
        let children = app
            .expand(name, namespace, stack.defaults.as_ref(), stack.nfs.as_ref())
            .map_err(|e| format!("invalid spec: {e}"))?;
        for (name, child) in children {
            let mut found = Vec::new();
            validate_resource_bounds(&child, &mut found);
            validate_volume_sizes(child.persistence.as_ref(), &mut found);
            if !bad_stack_path {
                validate_nfs_paths(child.persistence.as_ref(), &mut found);
                validate_empty_segments(&child, held.get(&name), &mut found);
            }
            validate_persistence_collisions(&child, &mut found);
            validate_removed_default_volumes(&child, &mut found);
            errors.extend(found.into_iter().map(|e| format!("{name}: {e}")));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// The spec of the stored object, or `None` on a create.
fn stored_spec<T: serde::de::DeserializeOwned>(
    old_object: Option<&serde_json::Value>,
) -> Option<T> {
    let spec = old_object?.get("spec")?;
    serde_json::from_value(spec.clone())
        .inspect_err(|e| warn!(error = %e, "the stored spec does not parse, so each path is new"))
        .ok()
}

/// The child apps of the stored stack, by name.
fn stored_children(
    old_object: Option<&serde_json::Value>,
    name: &str,
    namespace: &str,
) -> std::collections::HashMap<String, ServarrAppSpec> {
    let Some(stack) = stored_spec::<MediaStackSpec>(old_object) else {
        return Default::default();
    };
    stack
        .apps
        .iter()
        .filter_map(|app| {
            app.expand(name, namespace, stack.defaults.as_ref(), stack.nfs.as_ref())
                .ok()
        })
        .flatten()
        .collect()
}

/// A write of metadata only, such as a finalizer, must pass for a stored spec that a newer
/// rule refuses. A create has no old object.
fn is_unchanged_spec(object: &serde_json::Value, old_object: Option<&serde_json::Value>) -> bool {
    old_object
        .and_then(|old| old.get("spec"))
        .is_some_and(|old| Some(old) == object.get("spec"))
}

/// Validate a ServarrApp spec. Returns `Ok(())` on success or `Err(message)`.
pub(super) async fn validate_spec(
    object: &serde_json::Value,
    old_object: Option<&serde_json::Value>,
    operation: &str,
    namespace: &str,
    client: &Client,
) -> Result<(), String> {
    if is_unchanged_spec(object, old_object) {
        debug!(operation, namespace, "the spec is unchanged");
        return Ok(());
    }

    let spec = object
        .get("spec")
        .ok_or_else(|| "missing spec field".to_string())?;

    let parsed: ServarrAppSpec =
        serde_json::from_value(spec.clone()).map_err(|e| format!("invalid spec: {e}"))?;

    debug!(
        operation,
        namespace,
        app = %parsed.app,
        instance = ?parsed.instance,
        "validating ServarrApp admission"
    );

    let mut errors = Vec::new();

    // Rule 1: AppConfig variant must match AppType
    validate_app_config_match(&parsed, &mut errors);
    validate_seerr_migration(&parsed, &mut errors);
    validate_download_loop_detection(&parsed, &mut errors);

    // Rule 2: Port numbers must be in range 1-65535
    validate_port_ranges(&parsed, &mut errors);

    // Rule 3: Resource limits >= requests
    validate_resource_bounds(&parsed, &mut errors);

    // Rule 4: gateway.hosts must be non-empty when gateway.enabled
    validate_gateway_hosts(&parsed, &mut errors);

    // Rule 5: persistence mount-path / volume-name collisions (including reserved operator
    // names/paths, same-list duplicate names, and non-canonical '..' mountPaths) — the same
    // checks AppDefaults::resolve_persistence runs at reconcile time (#486)
    validate_persistence_collisions(&parsed, &mut errors);
    let old: Option<ServarrAppSpec> = stored_spec(old_object);
    validate_empty_segments(&parsed, old.as_ref(), &mut errors);

    validate_nfs_paths(parsed.persistence.as_ref(), &mut errors);
    validate_volume_sizes(parsed.persistence.as_ref(), &mut errors);

    // Rule 5b: removedDefaultVolumes must name an actual default volume
    validate_removed_default_volumes(&parsed, &mut errors);

    // Rule 6: Duplicate app+instance detection on CREATE
    if operation == "CREATE" && !namespace.is_empty() {
        validate_no_duplicate_instance(&parsed, namespace, client, &mut errors).await;
    }

    // Rule 6b: app and instance are immutable on UPDATE
    if operation == "UPDATE" {
        validate_identity_immutable(&parsed, old_object, &mut errors);
    }

    // Rule 7: Transmission settings must not override operator-managed keys
    validate_transmission_settings(&parsed, &mut errors);

    // Rule 8: Backup retention_count must be >= 1 when backups are enabled
    validate_backup_retention(&parsed, &mut errors);

    // Rule 9: IndexerDefinition names must be alphanumeric with optional hyphens
    validate_indexer_definition_names(&parsed, &mut errors);

    // Rule 10b: Cleanuparr settings keep to the allowed blocklists and safe directories (#792)
    validate_cleanuparr_config(&parsed, &mut errors);

    // Rule 11: adminCredentials.secretName must be non-empty when set
    validate_admin_credentials(&parsed, &mut errors);

    // Rule 11a: the generic and legacy Houndarr admin references must agree (#786)
    validate_houndarr_admin_credentials(&parsed, &mut errors);

    // Rule 11b: adminCredentials.secretName must not be the operator's derived rpc-password Secret
    let app_name = object.pointer("/metadata/name").and_then(|v| v.as_str());
    validate_admin_secret_not_derived(&parsed, app_name, &mut errors);

    // Rule 12: backup.schedule must be a valid cron expression
    validate_backup_schedule(&parsed, &mut errors);

    // Rule 13: SshBastion security context must not break init container
    validate_ssh_security_context(&parsed, &mut errors);

    // Rule 14: SSH bastion user names, modes, and shells must be safe for shell interpolation
    validate_ssh_bastion_inputs(&parsed, &mut errors);

    // FileServer users and folders (#1060)
    validate_file_server(&parsed, &mut errors);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn validate_identity_immutable(
    spec: &ServarrAppSpec,
    old_object: Option<&serde_json::Value>,
    errors: &mut Vec<String>,
) {
    let old_spec = old_object
        .and_then(|o| o.get("spec"))
        .and_then(|s| serde_json::from_value::<ServarrAppSpec>(s.clone()).ok());

    if old_object.is_some() && old_spec.is_none() {
        // #720: an old object that exists but yields no usable spec -- whether its "spec" key
        // failed to parse, or is missing entirely -- must not silently skip the
        // identity-immutability check the same way "no old object at all" does. This function
        // is only called on the UPDATE path (see the dispatch above), where the API server
        // always supplies `old_object`, so treating "present but unusable" as equivalent to
        // "absent" would reopen the exact fail-open this fix closes. Reject rather than fail
        // open (mirrors the pattern in
        // `validate_persistence_collisions`/`validate_removed_default_volumes`, #716).
        errors.push(
            "internal error: stored object's spec could not be parsed -- identity \
             immutability (spec.app/spec.instance) could not be validated. No UPDATE can \
             repair this object while it stays in this state; delete and recreate it, or \
             restore the operator version that last wrote it, then reapply."
                .to_string(),
        );
        return;
    }

    if let Some(old) = old_spec {
        if old.app != spec.app {
            debug!(
                old_app = %old.app,
                new_app = %spec.app,
                "rejecting app type change on UPDATE"
            );
            errors.push(format!(
                "spec.app is immutable (was '{}', got '{}')",
                old.app, spec.app
            ));
        }
        if old.instance != spec.instance {
            debug!(
                old_instance = ?old.instance,
                new_instance = ?spec.instance,
                "rejecting instance change on UPDATE"
            );
            errors.push(format!(
                "spec.instance is immutable (was {:?}, got {:?})",
                old.instance, spec.instance
            ));
        }
    }
}

async fn validate_no_duplicate_instance(
    spec: &ServarrAppSpec,
    namespace: &str,
    client: &Client,
    errors: &mut Vec<String>,
) {
    let api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    let existing = match api.list(&ListParams::default()).await {
        Ok(list) => list,
        Err(e) => {
            warn!(error = %kube_err_summary(&e), "failed to list ServarrApps for duplicate check");
            errors.push(format!(
                "failed to check for duplicate instances: {}",
                kube_err_public_summary(&e)
            ));
            return;
        }
    };

    let new_app_type = spec.app.to_string();
    let new_instance = spec.instance.as_deref().unwrap_or("");

    for app in &existing {
        let existing_app_type = app.spec.app.to_string();
        let existing_instance = app.spec.instance.as_deref().unwrap_or("");

        if existing_app_type == new_app_type && existing_instance == new_instance {
            let instance_desc = if new_instance.is_empty() {
                "(default)".to_string()
            } else {
                format!("'{new_instance}'")
            };
            errors.push(format!(
                "a ServarrApp with app={new_app_type} instance={instance_desc} already exists in namespace {namespace}"
            ));
            return;
        }
    }
}

#[cfg(test)]
pub(super) mod testhelpers {
    use proptest::prelude::*;
    use servarr_crds::{AppType, ServarrAppSpec};

    /// Builds a minimal `ServarrAppSpec` with only the app type set. Shared by the webhook
    /// validation test modules, which all start from this base and override one field.
    pub(super) fn minimal_spec(app: AppType) -> ServarrAppSpec {
        ServarrAppSpec {
            app,
            ..Default::default()
        }
    }

    /// Various JSON shapes that fail (or are likely to fail) to deserialize as `ServarrAppSpec`
    /// -- used to fuzz `validate_identity_immutable`'s reject-on-malformed-old-spec path (#720
    /// property-test-gap-finder follow-up).
    pub(super) fn arb_malformed_spec_json() -> impl Strategy<Value = serde_json::Value> {
        prop_oneof![
            Just(serde_json::json!(null)),
            any::<bool>().prop_map(|b| serde_json::json!(b)),
            any::<i64>().prop_map(|n| serde_json::json!(n)),
            "[a-zA-Z0-9]{0,10}".prop_map(|s| serde_json::json!(s)),
            Just(serde_json::json!([])),
            Just(serde_json::json!({})),
            Just(serde_json::json!({ "app": 123 })),
            Just(serde_json::json!({ "app": "Sonarr", "instance": true })),
            Just(serde_json::json!({ "app": "NotARealAppType" })),
        ]
    }

    /// Wraps a spec as an admission `object` JSON value, so tests can drive the same code path
    /// the webhook uses.
    pub(super) fn wrap_spec_as_object(spec: &ServarrAppSpec) -> serde_json::Value {
        serde_json::json!({
            "spec": serde_json::to_value(spec).unwrap()
        })
    }
}

#[cfg(test)]
#[path = "validation_tests.rs"]
mod tests;
