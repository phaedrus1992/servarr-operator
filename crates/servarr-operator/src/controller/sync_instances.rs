//! The Prowlarr and Seerr instances that sync a namespace.

use kube::api::{Api, ListParams};
use kube::{Client, ResourceExt};
use servarr_crds::{AppType, ServarrApp};
use tracing::debug;

/// The namespace that this instance syncs, or `None` when its sync is off.
fn sync_target(app: &ServarrApp) -> Option<String> {
    let scope = match app.spec.app {
        AppType::Prowlarr => {
            let sync = app.spec.prowlarr_sync.as_ref().filter(|s| s.enabled)?;
            sync.namespace_scope.clone()
        }
        AppType::Seerr => {
            let sync = app.spec.seerr_sync.as_ref().filter(|s| s.enabled)?;
            sync.namespace_scope.clone()
        }
        _ => return None,
    };
    scope.or_else(|| app.namespace())
}

/// Each instance of `kind` that syncs `namespace`, from every namespace that the operator
/// can list.
pub(super) async fn syncing_instances(
    client: &Client,
    namespace: &str,
    kind: AppType,
) -> Result<Vec<ServarrApp>, kube::Error> {
    let params = ListParams::default();
    let list = match Api::<ServarrApp>::all(client.clone()).list(&params).await {
        // A namespaced operator cannot list the cluster, and it syncs its own namespace only.
        // A real fault, such as a missing CRD, shows again in the namespaced list.
        Err(kube::Error::Api(status)) if matches!(status.code, 403 | 404) => {
            debug!(%namespace, "no cluster-wide list; reading the instances of one namespace");
            Api::<ServarrApp>::namespaced(client.clone(), namespace)
                .list(&params)
                .await?
        }
        other => other?,
    };
    Ok(list
        .items
        .into_iter()
        .filter(|a| a.spec.app == kind && sync_target(a).as_deref() == Some(namespace))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const CLUSTER: &str = "/apis/servarr.dev/v1alpha1/servarrapps";

    fn prowlarr(name: &str, namespace: &str, sync: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": name, "namespace": namespace },
            "spec": { "app": "Prowlarr", "prowlarrSync": sync }
        })
    }

    fn list(items: serde_json::Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrAppList",
            "metadata": {}, "items": items
        }))
    }

    async fn names(server: &MockServer) -> Vec<String> {
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        let client = Client::try_from(config).expect("client");
        syncing_instances(&client, "media", AppType::Prowlarr)
            .await
            .expect("list")
            .iter()
            .map(ResourceExt::name_any)
            .collect()
    }

    #[tokio::test]
    async fn an_instance_of_another_namespace_that_syncs_this_one_is_found() {
        let server = MockServer::start().await;
        let scoped = serde_json::json!({ "enabled": true, "namespaceScope": "media" });
        let own = serde_json::json!({ "enabled": true });
        Mock::given(method("GET"))
            .and(path(CLUSTER))
            .respond_with(list(serde_json::json!([
                prowlarr("scoped", "infra", scoped),
                prowlarr("local", "media", own.clone()),
                prowlarr("elsewhere", "infra", own),
                prowlarr("off", "media", serde_json::json!({ "enabled": false })),
            ])))
            .mount(&server)
            .await;

        assert_eq!(names(&server).await, ["scoped", "local"]);
    }

    #[tokio::test]
    async fn a_refused_cluster_list_reads_the_namespace() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(CLUSTER))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
                "message": "forbidden", "reason": "Forbidden", "code": 403
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps",
            ))
            .respond_with(list(serde_json::json!([prowlarr(
                "local",
                "media",
                serde_json::json!({ "enabled": true })
            )])))
            .mount(&server)
            .await;

        assert_eq!(names(&server).await, ["local"]);
    }
}
