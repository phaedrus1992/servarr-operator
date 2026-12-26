//! The in-cluster NFS server of a `MediaStack`.

use super::*;
use crate::apply_error::stack_apply_error;
use k8s_openapi::api::apps::v1::StatefulSet;
use k8s_openapi::api::core::v1::{Pod, Service};
use kube::api::DeleteParams;

/// Apply (or clean up) the in-cluster NFS server StatefulSet and Service.
///
/// When `nfs.deploy_in_cluster()` is true, both resources are created/updated
/// via server-side apply. When NFS is absent or external, any previously-created
/// in-cluster resources are deleted so they don't linger.
///
/// Returns the NFS server pod IP if the pod is currently running, or `None`
/// if the pod is not yet scheduled/running. Callers should use this IP directly
/// instead of the service hostname because the kubelet mounts volumes from the
/// host network namespace where cluster-internal DNS may not be available.
pub(super) async fn reconcile_nfs_server(
    stack: &MediaStack,
    client: &Client,
    name: &str,
    ns: &str,
    pp: &PatchParams,
) -> Result<Option<String>, Error> {
    let nfs_name = format!("{name}-nfs-server");
    let ss_api = Api::<StatefulSet>::namespaced(client.clone(), ns);
    let svc_api = Api::<Service>::namespaced(client.clone(), ns);

    let deploy = stack
        .spec
        .nfs
        .as_ref()
        .is_some_and(|n| n.deploy_in_cluster());

    if deploy {
        // `deploy` is true only when `spec.nfs` is Some, so the as_ref()
        // cannot be None here. panic_in_result_fn denies the expect, so
        // return an error instead.
        let Some(nfs) = stack.spec.nfs.as_ref() else {
            return Err(Error::Internal(
                "in-cluster deploy requested but spec.nfs is absent",
            ));
        };
        let owner_ref = stack.controller_owner_ref(&()).ok_or(Error::Internal(
            "MediaStack has no UID, so it cannot own the NFS server",
        ))?;

        let statefulset =
            servarr_resources::nfs_server::build_statefulset(name, ns, nfs, owner_ref.clone());
        let service = servarr_resources::nfs_server::build_service(name, ns, owner_ref);

        ss_api
            .patch(
                &nfs_name,
                pp,
                &Patch::Apply(serde_json::to_value(&statefulset).map_err(Error::Serialization)?),
            )
            .await
            .map_err(stack_apply_error(format!("StatefulSet {nfs_name}")))?;

        svc_api
            .patch(
                &nfs_name,
                pp,
                &Patch::Apply(serde_json::to_value(&service).map_err(Error::Serialization)?),
            )
            .await
            .map_err(stack_apply_error(format!("Service {nfs_name}")))?;

        info!(%name, %ns, "applied NFS server StatefulSet and Service");

        // Look up the pod IP of the running NFS server pod.  The kubelet mounts
        // volumes from the host network namespace where cluster-internal DNS may
        // not resolve.  Using the pod IP directly bypasses that limitation.
        let pod_api = Api::<Pod>::namespaced(client.clone(), ns);
        let pod_name = format!("{nfs_name}-0");
        let pod_ip = pod_api
            .get_opt(&pod_name)
            .await
            .map_err(Error::Kube)?
            .and_then(|p| p.status?.pod_ip);

        if let Some(ref ip) = pod_ip {
            info!(%name, %ns, pod_ip = %ip, "NFS server pod IP resolved");
        } else {
            info!(%name, %ns, "NFS server pod not yet running; will retry");
        }

        return Ok(pod_ip);
    }

    // NFS disabled or external — remove any in-cluster resources.
    let mut failed: Option<kube::Error> = None;
    for result in [
        ss_api
            .delete(&nfs_name, &DeleteParams::default())
            .await
            .map(|_| ()),
        svc_api
            .delete(&nfs_name, &DeleteParams::default())
            .await
            .map(|_| ()),
    ] {
        if let Err(e) = result
            && !is_not_found(&e)
        {
            warn!(%name, error = %kube_err_summary(&e), "failed to delete NFS server resource");
            failed.get_or_insert(e);
        }
    }
    if let Some(e) = failed {
        return Err(Error::Delete {
            what: format!("NFS server {nfs_name}, because NFS is off"),
            source: Box::new(e),
        });
    }

    Ok(None)
}
