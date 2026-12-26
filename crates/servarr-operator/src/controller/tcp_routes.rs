//! Apply the TCPRoutes of an app.

use crate::apply_error::apply_error;
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, Patch, PatchParams};
use servarr_crds::{AppType, ServarrApp};

use super::Error;
use super::owned_delete::delete_if_owned;

/// Applies each TCPRoute of the app. Returns `false` when the app has none, so the
/// caller can apply an HTTPRoute.
pub(super) async fn apply(
    client: &Client,
    app: &ServarrApp,
    namespace: &str,
    params: &PatchParams,
) -> Result<bool, Error> {
    let routes = servarr_resources::tcproute::build_all(app).map_err(Error::AppDefaults)?;
    let api = route_api(client, namespace);
    for route in &routes {
        let name = route.metadata.name.as_deref().unwrap_or_default();
        let data = serde_json::to_value(route).map_err(Error::Serialization)?;
        tracing::debug!(%name, "SSA: applying TCPRoute");
        api.patch(name, params, &Patch::Apply(data))
            .await
            .map_err(apply_error(format!("TCPRoute {name}")))?;
    }
    Ok(!routes.is_empty())
}

fn route_api(client: &Client, namespace: &str) -> Api<DynamicObject> {
    let resource = ApiResource {
        group: "gateway.networking.k8s.io".into(),
        version: "v1alpha2".into(),
        api_version: "gateway.networking.k8s.io/v1alpha2".into(),
        kind: "TCPRoute".into(),
        plural: "tcproutes".into(),
    };
    Api::namespaced_with(client.clone(), namespace, &resource)
}

/// Deletes each route of a FileServer that the spec no longer asks for, because such a
/// route keeps its port open. Returns the names that it could not delete, so that the
/// caller reports them and the reconcile goes on.
pub(super) async fn delete_unwanted(
    client: &Client,
    app: &ServarrApp,
    namespace: &str,
) -> Vec<String> {
    if app.spec.app != AppType::FileServer {
        return Vec::new();
    }
    // With no list of wanted routes, keep each route.
    let Ok(wanted) = servarr_resources::tcproute::build_all(app) else {
        return Vec::new();
    };
    let api = route_api(client, namespace);
    let name = servarr_resources::common::app_name(app);
    let mut failed = Vec::new();
    for name in [format!("{name}-sftp"), name] {
        if wanted
            .iter()
            .any(|r| r.metadata.name.as_deref() == Some(&name))
        {
            continue;
        }
        if let Err(error) = delete_if_owned(&api, &name, app).await {
            tracing::warn!(%name, %namespace, %error, "Cannot check or delete the old TCPRoute");
            failed.push(name);
        }
    }
    failed
}

#[cfg(test)]
#[path = "tcp_routes_tests.rs"]
mod tests;
