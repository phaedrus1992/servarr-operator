//! Remove the ConfigMap of the rsync wrapper that releases before 2.0.0 made (#1060).

use k8s_openapi::api::core::v1::ConfigMap;
use kube::Client;
use kube::api::{Api, DeleteParams};
use servarr_api::k8s::is_kube_not_found;
use servarr_crds::{AppType, ServarrApp};

/// A ConfigMap that stays behind does no harm, so a failure is only logged. It must not
/// stop the reconcile, which also removes keys and accounts.
pub(super) async fn delete_wrapper_config(client: &Client, app: &ServarrApp, namespace: &str) {
    if app.spec.app != AppType::SshBastion {
        return;
    }
    let name = servarr_resources::common::child_name(app, "restricted-rsync");
    let api = Api::<ConfigMap>::namespaced(client.clone(), namespace);
    // A read first keeps a delete request out of each reconcile.
    let removed = match api.get(&name).await {
        Ok(_) => api.delete(&name, &DeleteParams::default()).await.map(drop),
        Err(e) => Err(e),
    };
    if let Err(error) = removed
        && !is_kube_not_found(&error)
    {
        tracing::warn!(
            %name,
            %namespace,
            %error,
            "Cannot delete the old rsync wrapper ConfigMap. Delete it by hand, or grant the \
             operator get and delete on configmaps."
        );
    }
}
