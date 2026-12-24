//! Apply the TCPRoutes of an app.

use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, Patch, PatchParams};
use servarr_crds::ServarrApp;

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
    Ok(!routes.is_empty())
}
