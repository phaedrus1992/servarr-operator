//! Create the PVC claims for one app and report config-storage health (#820).
//!
//! A protected config volume (Cleanuparr, Houndarr, Unpackerr `/config`) must never land on
//! the cluster's default StorageClass by accident: an NFS-backed default breaks SQLite
//! locking. The resolution itself lives in `servarr_resources::pvc`; this module validates the
//! chosen class against the cluster, creates the claims, and reports a Condition when it
//! cannot.

use k8s_openapi::api::core::v1::{ObjectReference, PersistentVolumeClaim};
use k8s_openapi::api::storage::v1::StorageClass;
use kube::Client;
use kube::api::{Api, Patch, PatchParams};
use kube::runtime::events::Recorder;
use servarr_crds::Condition;
use servarr_crds::condition_types::CONFIG_STORAGE_READY;

use super::{Error, TenantEvent, publish_event};
use servarr_api::TenantSafeMessage;

/// Everything one app's PVC pass needs from the reconcile.
pub(super) struct PvcApplyRequest<'a> {
    pub client: &'a Client,
    pub ns: &'a str,
    pub plan: servarr_resources::pvc::PvcPlan,
    pub recorder: &'a Recorder,
    pub obj_ref: &'a ObjectReference,
    pub now: &'a str,
}

/// Create missing claims and return a `ConfigStorageReady` Condition when something is wrong.
///
/// An existing claim is never modified: every PVC field that matters here is immutable, so a
/// changed operator default must not turn into a delete/recreate (#820).
pub(super) async fn apply(request: PvcApplyRequest<'_>) -> Result<Option<Condition>, Error> {
    let PvcApplyRequest {
        client,
        ns,
        plan,
        recorder,
        obj_ref,
        now,
    } = request;

    if !plan.blocked_config_volumes.is_empty() {
        return Ok(Some(Condition::fail(
            CONFIG_STORAGE_READY,
            "StorageClassRequired",
            TenantSafeMessage::new(format!(
                "No StorageClass resolved for config volume(s) {}. Set the operator's \
                 DEFAULT_CONFIG_STORAGE_CLASS, set an explicit storageClass, or set \
                 allowClusterDefault: true on the volume.",
                plan.blocked_config_volumes.join(", ")
            )),
            now,
        )));
    }

    if let Some(condition) = validate_classes(client, &plan, now).await? {
        return Ok(Some(condition));
    }

    let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), ns);
    let pp = PatchParams::apply("servarr-operator").force();
    for pvc in &plan.claims {
        let pvc_name = pvc.metadata.name.as_deref().unwrap_or("unknown");
        match pvc_api.get(pvc_name).await {
            Ok(existing) => {
                advise_migration(&plan, pvc_name, &existing, recorder, obj_ref).await;
            }
            Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {
                pvc_api
                    .patch(pvc_name, &pp, &Patch::Apply(pvc))
                    .await
                    .map_err(Error::Kube)?;
            }
            Err(e) => return Err(Error::Kube(e)),
        }
    }
    Ok(None)
}

/// Check every named class exists before a claim is created with it.
///
/// Returns `Err(Error::Kube)` only for an unexpected get; a missing class and a permission
/// denial both become a Condition, because neither is an operator bug.
async fn validate_classes(
    client: &Client,
    plan: &servarr_resources::pvc::PvcPlan,
    now: &str,
) -> Result<Option<Condition>, Error> {
    let sc_api = Api::<StorageClass>::all(client.clone());
    let mut names: Vec<&str> = plan
        .protected_claims
        .iter()
        .filter_map(|(_, class)| class.as_deref())
        .collect();
    names.sort_unstable();
    names.dedup();
    for name in names {
        match sc_api.get(name).await {
            Ok(_) => {}
            Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {
                return Ok(Some(Condition::fail(
                    CONFIG_STORAGE_READY,
                    "StorageClassNotFound",
                    TenantSafeMessage::new(format!(
                        "StorageClass '{name}' does not exist. Create it, or correct \
                         DEFAULT_CONFIG_STORAGE_CLASS."
                    )),
                    now,
                )));
            }
            Err(e) if servarr_api::k8s::is_kube_permission_denied(&e) => {
                return Ok(Some(Condition::unknown(
                    CONFIG_STORAGE_READY,
                    "StorageClassCheckFailed",
                    TenantSafeMessage::new(format!(
                        "Cannot read StorageClass '{name}' (permission denied). The operator \
                         needs cluster-scoped get on storageclasses."
                    )),
                    now,
                )));
            }
            Err(e) => return Err(Error::Kube(e)),
        }
    }
    Ok(None)
}

/// Publish a one-line advisory when a protected claim already exists on a different class.
///
/// A bound claim cannot be moved, so this names the claim and leaves the migration to the
/// documented stopped-app procedure (#820).
async fn advise_migration(
    plan: &servarr_resources::pvc::PvcPlan,
    pvc_name: &str,
    existing: &PersistentVolumeClaim,
    recorder: &Recorder,
    obj_ref: &ObjectReference,
) {
    let Some((_, desired)) = plan
        .protected_claims
        .iter()
        .find(|(name, _)| name == pvc_name)
    else {
        return;
    };
    let actual = existing
        .spec
        .as_ref()
        .and_then(|s| s.storage_class_name.clone());
    if &actual == desired {
        return;
    }
    let shown = actual.as_deref().unwrap_or("<cluster default>");
    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_: kube::runtime::events::EventType::Warning,
            reason: "ConfigStorageMigrationAdvisory",
            note: TenantSafeMessage::new(format!(
                "Protected config claim '{pvc_name}' is on StorageClass '{shown}'. Claims are \
                 immutable; migrate it with the documented stopped-app procedure."
            )),
            action: "PvcMigrationAdvisory",
        },
    )
    .await;
}
