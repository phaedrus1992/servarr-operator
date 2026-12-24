//! Apply the TCPRoutes of an app.

use kube::Client;
use kube::api::{Api, ApiResource, DeleteParams, DynamicObject, Patch, PatchParams};
use servarr_api::k8s::is_kube_not_found;
use servarr_crds::{AppType, ServarrApp};

use super::Error;

/// Applies each TCPRoute of the app. Returns `false` when the app has none, so the
/// caller can apply an HTTPRoute.
pub(super) async fn apply(
    client: &Client,
    app: &ServarrApp,
    namespace: &str,
    params: &PatchParams,
) -> Result<bool, Error> {
    let routes = servarr_resources::tcproute::build_all(app).map_err(Error::AppDefaults)?;
    let resource = ApiResource {
        group: "gateway.networking.k8s.io".into(),
        version: "v1alpha2".into(),
        api_version: "gateway.networking.k8s.io/v1alpha2".into(),
        kind: "TCPRoute".into(),
        plural: "tcproutes".into(),
    };
    let api = Api::<DynamicObject>::namespaced_with(client.clone(), namespace, &resource);
    for route in &routes {
        let name = route.metadata.name.as_deref().unwrap_or_default();
        let data = serde_json::to_value(route).map_err(Error::Serialization)?;
        tracing::debug!(%name, "SSA: applying TCPRoute");
        api.patch(name, params, &Patch::Apply(data))
            .await
            .map_err(Error::Kube)?;
    }
    delete_old_sftp_route(&api, app, &routes).await;
    Ok(!routes.is_empty())
}

/// An SFTP route that the spec no longer asks for would keep the port open. A failure is
/// logged and not returned, so that it does not stop the rest of the reconcile.
async fn delete_old_sftp_route(
    api: &Api<DynamicObject>,
    app: &ServarrApp,
    wanted: &[DynamicObject],
) {
    if app.spec.app != AppType::FileServer {
        return;
    }
    let name = format!("{}-sftp", servarr_resources::common::app_name(app));
    if wanted
        .iter()
        .any(|r| r.metadata.name.as_deref() == Some(&name))
    {
        return;
    }
    // A read first keeps a delete request out of each reconcile.
    let removed = match api.get(&name).await {
        Ok(_) => api.delete(&name, &DeleteParams::default()).await.map(drop),
        Err(e) => Err(e),
    };
    if let Err(error) = removed
        && !is_kube_not_found(&error)
    {
        tracing::warn!(%name, %error, "Cannot delete the old SFTP TCPRoute. Delete it by hand.");
    }
}

#[cfg(test)]
#[path = "tcp_routes_tests.rs"]
mod tests;
