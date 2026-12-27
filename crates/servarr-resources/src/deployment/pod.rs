//! Resource limits, node selector and annotations of the pod.

use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::ResourceRequirements as K8sResources;
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::*;

use super::config_checksum;

/// The device plugin name, the node label, and the count of each GPU that the app asks for.
fn gpus(app: &ServarrApp) -> impl Iterator<Item = (&'static str, &'static str, i32)> {
    app.spec.gpu.iter().flat_map(|gpu| {
        [
            ("nvidia.com/gpu", "gpu.nvidia.com/present", gpu.nvidia),
            ("gpu.intel.com/i915", "gpu.intel.com/i915", gpu.intel),
            ("amd.com/gpu", "gpu.amd.com/present", gpu.amd),
        ]
        .into_iter()
        .filter_map(|(plugin, label, count)| Some((plugin, label, count.filter(|&n| n > 0)?)))
    })
}

/// A device plugin needs a limit that equals the request.
pub(super) fn resources(app: &ServarrApp, resources: &ResourceRequirements) -> K8sResources {
    let list = |spec: &ResourceList| {
        BTreeMap::from([
            ("cpu".into(), Quantity(spec.cpu.clone())),
            ("memory".into(), Quantity(spec.memory.clone())),
        ])
    };
    let mut limits = list(&resources.limits);
    let mut requests = list(&resources.requests);
    for (plugin, _, count) in gpus(app) {
        limits.insert(plugin.into(), Quantity(count.to_string()));
        requests.insert(plugin.into(), Quantity(count.to_string()));
    }
    K8sResources {
        limits: Some(limits),
        requests: Some(requests),
        ..Default::default()
    }
}

/// The user selector plus the labels that the `NodeFeatureRule` CRs set for each GPU.
///
/// A node selector matches all of its entries, so an app with two GPU types needs one node with
/// both.
pub(super) fn node_selector(app: &ServarrApp) -> Option<BTreeMap<String, String>> {
    let mut selector = app
        .spec
        .scheduling
        .as_ref()
        .map(|s| s.node_selector.clone())
        .unwrap_or_default();
    for (_, label, _) in gpus(app) {
        selector.entry(label.into()).or_insert("true".into());
    }
    (!selector.is_empty()).then_some(selector)
}

/// The operator annotations outrank the user annotations.
pub(super) fn metadata(
    app: &ServarrApp,
    persistence: &PersistenceSpec,
    labels: BTreeMap<String, String>,
) -> ObjectMeta {
    let mut annotations = BTreeMap::new();
    if let Some(checksum) = config_checksum(app) {
        annotations.insert("servarr.dev/config-checksum".to_string(), checksum);
    }
    // Velero fs-backup must not copy NFS volumes.
    let nfs: Vec<String> = persistence
        .nfs_mounts
        .iter()
        .map(|nfs| format!("nfs-{}", nfs.name))
        .collect();
    if !nfs.is_empty() {
        annotations.insert(
            "backup.velero.io/backup-volumes-excludes".to_string(),
            nfs.join(","),
        );
    }
    for (key, value) in app.spec.pod_annotations.iter().flatten() {
        if annotations.contains_key(key) {
            tracing::debug!(
                annotation = %key,
                "skipping user pod annotation that conflicts with operator-managed key"
            );
        } else {
            annotations.insert(key.clone(), value.clone());
        }
    }
    ObjectMeta {
        labels: Some(labels),
        annotations: (!annotations.is_empty()).then_some(annotations),
        ..Default::default()
    }
}
