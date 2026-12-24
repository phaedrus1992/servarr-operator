//! Remove the ConfigMap of the rsync wrapper that releases before 2.0.0 made (#1060).

use k8s_openapi::api::core::v1::ConfigMap;
use kube::Client;
use kube::api::Api;
use servarr_crds::{AppType, ServarrApp};

use super::owned_delete::delete_if_owned;

/// A ConfigMap that stays behind does no harm, so a failure is only logged. It must not
/// stop the reconcile, which also removes keys and accounts.
pub(super) async fn delete_wrapper_config(client: &Client, app: &ServarrApp, namespace: &str) {
    if app.spec.app != AppType::SshBastion {
        return;
    }
    let name = servarr_resources::common::child_name(app, "restricted-rsync");
    let api = Api::<ConfigMap>::namespaced(client.clone(), namespace);
    if let Err(error) = delete_if_owned(&api, &name, app).await {
        tracing::warn!(
            %name,
            %namespace,
            %error,
            "Cannot check or delete the old rsync wrapper ConfigMap. Delete it by hand, or grant the \
             operator get and delete on configmaps."
        );
    }
}

#[cfg(test)]
#[path = "wrapper_cleanup_tests.rs"]
mod tests;
