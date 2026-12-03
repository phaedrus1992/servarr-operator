//! Storage-class resolution for PVC claims (#820).
//!
//! A protected config volume must never land on whatever StorageClass the cluster happens
//! to mark default: an NFS-backed default breaks SQLite locking, and a malformed database
//! is worse than a Missing claim. Resolution is explicit here so the precedence is testable
//! without a cluster.

use k8s_openapi::api::core::v1::{
    PersistentVolumeClaim, PersistentVolumeClaimSpec, VolumeResourceRequirements,
};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use servarr_crds::{AppType, PvcVolume, ServarrApp};
use std::collections::BTreeMap;

use crate::common;

/// Apps that keep an embedded SQLite database in `/config` (#820).
const PROTECTED_CONFIG_APPS: [AppType; 3] =
    [AppType::Cleanuparr, AppType::Houndarr, AppType::Unpackerr];

/// What a PVC claim should be created with, once the policy has been applied.
#[derive(Debug, PartialEq, Eq)]
enum StorageClassChoice {
    /// An explicit class name. Written into the manifest so a cluster default cannot
    /// silently change the decision later.
    Named(String),
    /// No `storageClassName`, so the cluster default applies.
    ClusterDefault,
    /// No class could be resolved and the volume is protected, so the claim is not created.
    Refuse,
}

/// One claim the operator will create, plus what a reviewer needs to reason about it.
pub struct PvcBuildPlan {
    /// Claims to create or verify. Existing claims are never modified.
    pub claims: Vec<PersistentVolumeClaim>,
    /// Volume names whose protected config claim is refused for lack of a storage class.
    pub blocked_config_volumes: Vec<String>,
    /// `(claim name, storageClassName)` for every protected config claim in this plan. The
    /// controller uses it for the migration advisory on claims that already exist.
    pub protected_claims: Vec<(String, Option<String>)>,
    /// Every claim name this app owns, including a protected claim whose creation is
    /// refused. Orphan cleanup detaches these ownerReferences before it deletes a child, and
    /// a refused claim must still be detached or the API server garbage-collects the user's
    /// config data with the child (#820).
    pub claim_names: Vec<String>,
}

/// True for the `config` volume of an app with an embedded database (#820).
pub(super) fn is_protected_config_volume(app: &ServarrApp, vol: &PvcVolume) -> bool {
    PROTECTED_CONFIG_APPS.contains(&app.spec.app)
        && vol.name == "config"
        && vol.mount_path == "/config"
}

/// Applies the precedence from the #820 design: explicit class, then the operator default,
/// then an explicit opt-in to the cluster default, then refusal for a protected volume.
fn resolve_storage_class(
    app: &ServarrApp,
    vol: &PvcVolume,
    default_storage_class: Option<&str>,
) -> StorageClassChoice {
    if !vol.storage_class.is_empty() {
        return StorageClassChoice::Named(vol.storage_class.clone());
    }
    if is_protected_config_volume(app, vol) {
        if let Some(name) = default_storage_class {
            return StorageClassChoice::Named(name.to_string());
        }
        if vol.allow_cluster_default {
            return StorageClassChoice::ClusterDefault;
        }
        return StorageClassChoice::Refuse;
    }
    // Every other volume keeps the historical cluster-default meaning (#820 scope).
    StorageClassChoice::ClusterDefault
}

/// Build one claim for an already-resolved storage class.
pub(super) fn build_one(
    app: &ServarrApp,
    vol: &PvcVolume,
    class: Option<&str>,
) -> PersistentVolumeClaim {
    PersistentVolumeClaim {
        metadata: common::metadata(app, &vol.name),
        spec: Some(PersistentVolumeClaimSpec {
            access_modes: Some(vec![vol.access_mode.clone()]),
            resources: Some(VolumeResourceRequirements {
                requests: Some(BTreeMap::from([(
                    "storage".into(),
                    Quantity(vol.size.clone()),
                )])),
                ..Default::default()
            }),
            storage_class_name: class.map(ToOwned::to_owned),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Resolve every persistence volume into either a claim, a refusal, or nothing at all.
pub(super) fn plan_for(
    app: &ServarrApp,
    volumes: &[PvcVolume],
    default_storage_class: Option<&str>,
) -> PvcBuildPlan {
    let mut plan = PvcBuildPlan {
        claims: Vec::new(),
        blocked_config_volumes: Vec::new(),
        protected_claims: Vec::new(),
        claim_names: Vec::new(),
    };
    for vol in volumes.iter().filter(|v| v.existing_claim_name.is_none()) {
        let protected = is_protected_config_volume(app, vol);
        let claim_name = common::child_name(app, &vol.name);
        plan.claim_names.push(claim_name.clone());
        let named = match resolve_storage_class(app, vol, default_storage_class) {
            StorageClassChoice::Named(name) => Some(name),
            StorageClassChoice::ClusterDefault => None,
            StorageClassChoice::Refuse => {
                plan.blocked_config_volumes.push(vol.name.clone());
                continue;
            }
        };
        if protected {
            plan.protected_claims.push((
                format!("{}-{}", common::app_name(app), vol.name),
                named.clone(),
            ));
        }
        plan.claims.push(build_one(app, vol, named.as_deref()));
    }
    plan
}
