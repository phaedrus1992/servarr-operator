//! Create the PVC claims for one app and report config-storage health (#820).
//!
//! A protected config volume (Cleanuparr, Houndarr, Unpackerr `/config`) must never land on
//! the cluster's default StorageClass by accident: an NFS-backed default breaks SQLite
//! locking. The resolution itself lives in `servarr_resources::pvc`; this module validates the
//! chosen class against the cluster, creates the claims, and reports a Condition when it
//! cannot. Only a protected claim is validated, because the Condition it feeds is
//! `ConfigStorageReady`.

use crate::apply_error::apply_error;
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

    // Each claim is independent: a missing downloads claim must not hide behind a config one,
    // and a refused config claim must not stop the others.
    let mut validated: Vec<String> = Vec::new();
    let mut claim_problem: Option<Condition> = None;

    let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), ns);
    let sc_api = Api::<StorageClass>::all(client.clone());
    let pp = PatchParams::apply("servarr-operator").force();
    let protected: Vec<&str> = plan
        .protected_claims
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    for pvc in &plan.claims {
        let Some(pvc_name) = pvc.metadata.name.as_deref() else {
            return Err(Error::AppDefaults(format!(
                "PVC built without a name in namespace {ns}"
            )));
        };
        match pvc_api.get(pvc_name).await {
            Ok(existing) => {
                if let Some(condition) =
                    advise_migration(&plan, pvc_name, &existing, recorder, obj_ref, now).await
                {
                    claim_problem = Some(condition);
                }
            }
            Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {
                // Only a claim about to be created needs its class to exist. An existing,
                // bound claim keeps working even if its class was deleted. Only a protected
                // config claim is checked: the Condition it feeds is `ConfigStorageReady`, and
                // every other volume keeps its historical create-the-claim behavior (#820).
                let class = pvc
                    .spec
                    .as_ref()
                    .and_then(|spec| spec.storage_class_name.clone());
                if let Some(class) = class
                    && protected.contains(&pvc_name)
                    && !validated.contains(&class)
                {
                    match check_class(&sc_api, &class, now).await? {
                        ClassCheck::Present => {}
                        ClassCheck::Missing(condition) => {
                            claim_problem.get_or_insert(condition);
                            continue;
                        }
                        // The default namespaced install has no cluster-scoped RBAC for
                        // storageclasses. Create the claim anyway: an unresolvable class
                        // leaves it Pending, which is recoverable, while skipping it breaks
                        // the app outright (#820).
                        ClassCheck::Unreadable(condition) => {
                            claim_problem.get_or_insert(condition);
                        }
                    }
                    validated.push(class);
                }
                pvc_api
                    .patch(pvc_name, &pp, &Patch::Apply(pvc))
                    .await
                    .map_err(apply_error(format!("PersistentVolumeClaim {pvc_name}")))?;
            }
            Err(e) => return Err(Error::Kube(e)),
        }
    }

    // A refused volume is reported only when its claim is still missing. A claim that already
    // exists keeps working, so dropping the operator default must not report a healthy app as
    // broken.
    let mut missing: Vec<&str> = Vec::new();
    for (volume, claim) in &plan.blocked_config_claims {
        match pvc_api.get(claim).await {
            Ok(_) => {}
            Err(e) if servarr_api::k8s::is_kube_not_found(&e) => missing.push(volume),
            Err(e) => return Err(Error::Kube(e)),
        }
    }
    let problem = if missing.is_empty() {
        None
    } else {
        Some(Condition::fail(
            CONFIG_STORAGE_READY,
            "StorageClassRequired",
            TenantSafeMessage::new(format!(
                "No StorageClass resolved for config volume(s) {}. Set the operator's \
                 DEFAULT_CONFIG_STORAGE_CLASS, set an explicit storageClass, or set \
                 allowClusterDefault: true on the volume.",
                missing.join(", ")
            )),
            now,
        ))
    };
    Ok(problem.or(claim_problem))
}

/// What a StorageClass read told us.
enum ClassCheck {
    Present,
    Missing(Condition),
    /// The operator cannot read StorageClasses, which is the default install: it holds a
    /// namespaced Role only.
    Unreadable(Condition),
}

/// Read one named StorageClass.
///
/// Returns `Err(Error::Kube)` only for an unexpected get; a missing class and a permission
/// denial both become a Condition, because neither is an operator bug.
async fn check_class(
    sc_api: &Api<StorageClass>,
    name: &str,
    now: &str,
) -> Result<ClassCheck, Error> {
    match sc_api.get(name).await {
        Ok(_) => Ok(ClassCheck::Present),
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {
            Ok(ClassCheck::Missing(Condition::fail(
                CONFIG_STORAGE_READY,
                "StorageClassNotFound",
                TenantSafeMessage::new(format!(
                    "StorageClass '{name}' does not exist. Create it, or correct \
                     DEFAULT_CONFIG_STORAGE_CLASS."
                )),
                now,
            )))
        }
        Err(e) if servarr_api::k8s::is_kube_permission_denied(&e) => {
            Ok(ClassCheck::Unreadable(Condition::unknown(
                CONFIG_STORAGE_READY,
                "StorageClassCheckFailed",
                TenantSafeMessage::new(format!(
                    "Cannot read StorageClass '{name}' (permission denied); the claim was \
                     created anyway. Grant cluster-scoped get on storageclasses to validate it."
                )),
                now,
            )))
        }
        Err(e) => Err(Error::Kube(e)),
    }
}

/// Report drift when a protected claim already exists on a different class.
///
/// A bound claim cannot be moved, so this publishes the advisory and returns a durable
/// Condition: an Event ages out, and the status must keep naming the migration (#820).
async fn advise_migration(
    plan: &servarr_resources::pvc::PvcPlan,
    pvc_name: &str,
    existing: &PersistentVolumeClaim,
    recorder: &Recorder,
    obj_ref: &ObjectReference,
    now: &str,
) -> Option<Condition> {
    let (_, desired) = plan
        .protected_claims
        .iter()
        .find(|(name, _)| name == pvc_name)?;
    // `None` means the volume opted into the cluster default, so a bound class is expected.
    let desired = desired.as_deref()?;
    let actual = existing
        .spec
        .as_ref()
        .and_then(|s| s.storage_class_name.clone());
    if actual.as_deref() == Some(desired) {
        return None;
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
    Some(Condition::fail(
        CONFIG_STORAGE_READY,
        "StorageClassMigrationRequired",
        TenantSafeMessage::new(format!(
            "Protected config claim '{pvc_name}' is on StorageClass '{shown}', but the operator \
             resolves '{desired}'. Claims are immutable; migrate it with the documented \
             stopped-app procedure."
        )),
        now,
    ))
}

#[cfg(test)]
mod advisory_tests;
#[cfg(test)]
mod existing_claim_tests;
#[cfg(test)]
mod test_helpers;
#[cfg(test)]
mod tests;
