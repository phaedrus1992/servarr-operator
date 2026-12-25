//! The ConfigMap that maps each source app to its Houndarr instance (#924).

use std::collections::{BTreeMap, BTreeSet};

use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{Api, ListParams, Patch, PatchParams};
use kube::{Client, ResourceExt};
use serde::{Deserialize, Serialize};
use servarr_crds::ServarrApp;
use servarr_resources::common;

use crate::controller::{FIELD_MANAGER, kube_err_public_summary};

/// The ConfigMap key that holds the registration mapping.
const MAP_KEY: &str = "registrations.json";

/// The registration mapping: source app UID to Houndarr instance ID (#924).
///
/// One entry per managed instance. The operator writes an entry when it
/// registers a new instance or adopts a name-only one, and reads it to find
/// the instance to update on a later reconcile.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct RegistrationMap {
    /// The Kubernetes UID of each source app, mapped to its Houndarr ID.
    #[serde(default)]
    pub(super) entries: BTreeMap<String, i64>,
    /// The last address that the operator read from, or gave to, the instance of each UID. It
    /// proves that a renamed instance with an old address is the one of the app (#1044).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) urls: BTreeMap<String, String>,
    /// The UIDs that the operator started to register and did not yet map.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) pending: BTreeSet<String>,
    /// The pending UIDs whose last registration Houndarr refused (#1017). It is a separate set,
    /// so that a repeated refusal does not change the ConfigMap, which the controller watches.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) refused: BTreeSet<String>,
    /// Instances that lost their app, by Houndarr ID, with their kind (#1011). An entry
    /// outlives the mapping, so that each pass reports the instance while Houndarr lists it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) orphaned: BTreeMap<i64, String>,
}

/// The ConfigMap name of this app's registration mapping.
pub(super) fn map_name(app: &ServarrApp) -> String {
    common::child_name(app, "registrations")
}

/// Read the registration mapping.
///
/// A map that another owner made is an error. A map that does not parse is an
/// error too: an empty map would leave each managed instance unmanaged.
pub(super) async fn read_map(client: &Client, app: &ServarrApp) -> Result<RegistrationMap, String> {
    let name = map_name(app);
    // The operator has `list` on ConfigMaps, not `get`.
    let maps = match Api::<ConfigMap>::namespaced(client.clone(), &common::app_namespace(app))
        .list(&ListParams::default().fields(&format!("metadata.name={name}")))
        .await
    {
        Ok(maps) => maps,
        Err(e) => {
            // A 404 means the ConfigMap does not exist, which is not an error.
            if let kube::Error::Api(api_err) = &e
                && api_err.code == 404
            {
                return Ok(RegistrationMap::default());
            }
            return Err(format!(
                "cannot read the registration map: {}",
                kube_err_public_summary(&e)
            ));
        }
    };
    let Some(map) = maps.items.into_iter().find(|m| m.name_any() == name) else {
        return Ok(RegistrationMap::default());
    };
    let uid = app.uid();
    let owned = map
        .owner_references()
        .iter()
        .any(|o| Some(&o.uid) == uid.as_ref());
    if !owned {
        return Err(format!(
            "ConfigMap {name} exists and this app does not own it"
        ));
    }
    let unusable = |why: &str| {
        format!("ConfigMap {name} {why}; delete it, then set adoptExistingRegistrations")
    };
    let json = map
        .data
        .and_then(|mut data| data.remove(MAP_KEY))
        .ok_or_else(|| unusable("has no registration map"))?;
    serde_json::from_str(&json).map_err(|e| unusable(&format!("does not parse ({e})")))
}

/// Write the registration mapping with a server-side apply, so a hand edit
/// does not block it. The caller checked the owner.
pub(super) async fn write_map(
    client: &Client,
    app: &ServarrApp,
    map: &RegistrationMap,
) -> Result<(), String> {
    let json = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
    let namespace = common::app_namespace(app);
    let name = map_name(app);
    let config = ConfigMap {
        metadata: ObjectMeta {
            name: Some(name.clone()),
            namespace: Some(namespace.clone()),
            labels: Some(common::labels(app)),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        data: Some(BTreeMap::from([(MAP_KEY.to_string(), json)])),
        ..Default::default()
    };
    Api::<ConfigMap>::namespaced(client.clone(), &namespace)
        .patch(
            &name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&config),
        )
        .await
        .map(drop)
        .map_err(|e| {
            format!(
                "cannot save the registration map: {}",
                kube_err_public_summary(&e)
            )
        })
}

#[cfg(test)]
#[path = "registration_map_tests.rs"]
mod tests;
