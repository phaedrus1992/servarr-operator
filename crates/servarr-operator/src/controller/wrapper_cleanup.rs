//! Remove the ConfigMap of the rsync wrapper that releases before 2.0.0 made (#1060).

use k8s_openapi::api::core::v1::ConfigMap;
use kube::Client;
use kube::api::{Api, DeleteParams};
use servarr_crds::{AppType, ServarrApp};

use super::Error;

pub(super) async fn delete_wrapper_config(
    client: &Client,
    app: &ServarrApp,
    namespace: &str,
) -> Result<(), Error> {
    if app.spec.app != AppType::SshBastion {
        return Ok(());
    }
    let name = servarr_resources::common::child_name(app, "restricted-rsync");
    let api = Api::<ConfigMap>::namespaced(client.clone(), namespace);
    // A read first keeps a delete request out of each reconcile.
    match api.get(&name).await {
        Ok(_) => {}
        Err(kube::Error::Api(response)) if response.code == 404 => return Ok(()),
        Err(e) => return Err(Error::Kube(e)),
    }
    match api.delete(&name, &DeleteParams::default()).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(response)) if response.code == 404 => Ok(()),
        Err(e) => Err(Error::Kube(e)),
    }
}
