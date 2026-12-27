//! The Prowlarr and Seerr instances that sync a namespace.

use kube::api::{Api, ListParams};
use kube::{Client, ResourceExt};
use servarr_crds::{AppType, ServarrApp};

use super::sync_consent;
use tracing::warn;

/// The namespace of a deleted or new app, and how far the operator can look for instances.
#[derive(Debug, Clone, Copy)]
pub(super) struct Scope<'a> {
    pub(super) namespace: &'a str,
    /// The operator watches every namespace.
    pub(super) cluster_wide: bool,
}

/// One namespace only, for the tests. Production code states the watch mode.
#[cfg(test)]
impl<'a> From<&'a str> for Scope<'a> {
    fn from(namespace: &'a str) -> Self {
        Self {
            namespace,
            cluster_wide: false,
        }
    }
}

/// The namespace that this instance syncs, or `None` when its sync or `autoRemove` is off.
fn sync_target(app: &ServarrApp) -> Option<String> {
    let scope = match app.spec.app {
        AppType::Prowlarr => app
            .spec
            .prowlarr_sync
            .as_ref()
            .filter(|s| s.enabled && s.auto_remove)?
            .namespace_scope
            .clone(),
        AppType::Seerr => app
            .spec
            .seerr_sync
            .as_ref()
            .filter(|s| s.enabled && s.auto_remove)?
            .namespace_scope
            .clone(),
        _ => return None,
    };
    scope.or_else(|| app.namespace())
}

/// Every app that the operator can see from `scope`.
async fn visible_apps(
    client: &Client,
    scope: Scope<'_>,
) -> Result<Vec<ServarrApp>, kube::Error> {
    let api = if scope.cluster_wide {
        Api::<ServarrApp>::all(client.clone())
    } else {
        Api::namespaced(client.clone(), scope.namespace)
    };
    Ok(api.list(&ListParams::default()).await?.items)
}

/// Whether `app` is an instance of `kind` that syncs `namespace`.
fn syncs(app: &ServarrApp, namespace: &str, kind: &AppType) -> bool {
    app.spec.app == *kind && sync_target(app).as_deref() == Some(namespace)
}

/// Drop each instance of another namespace, unless `target` allows it (#1148).
async fn retain_consented(
    client: &Client,
    instances: &mut Vec<ServarrApp>,
    target: &str,
) -> Result<(), kube::Error> {
    let local = |app: &ServarrApp| app.namespace().as_deref() == Some(target);
    if instances.iter().all(local) {
        return Ok(());
    }
    let namespace = sync_consent::target_namespace(client, target).await?;
    instances.retain(|app| {
        let allowed = local(app)
            || app.namespace().is_some_and(|source| {
                namespace
                    .as_ref()
                    .is_some_and(|n| sync_consent::allows(n, &source))
            });
        if !allowed {
            warn!(instance = %app.name_any(), source = ?app.namespace(), %target,
                "skipping an instance that namespace {target} does not allow: add the \
                 annotation servarr.dev/allow-sync-from");
        }
        allowed
    });
    Ok(())
}

/// Each instance of `kind` that syncs the namespace of `scope`, with its consent.
pub(super) async fn syncing_instances(
    client: &Client,
    scope: Scope<'_>,
    kind: AppType,
) -> Result<Vec<ServarrApp>, kube::Error> {
    let mut apps = visible_apps(client, scope).await?;
    apps.retain(|app| syncs(app, scope.namespace, &kind));
    retain_consented(client, &mut apps, scope.namespace).await?;
    Ok(apps)
}

/// The Prowlarr and Seerr instances that sync the namespace of `scope`, with its consent. A
/// cleanup finalizer is added for these only.
pub(super) async fn finalizer_instances(
    client: &Client,
    scope: Scope<'_>,
) -> Result<Vec<ServarrApp>, kube::Error> {
    let mut apps = visible_apps(client, scope).await?;
    apps.retain(|app| {
        syncs(app, scope.namespace, &AppType::Prowlarr)
            || syncs(app, scope.namespace, &AppType::Seerr)
    });
    retain_consented(client, &mut apps, scope.namespace).await?;
    Ok(apps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const CLUSTER: &str = "/apis/servarr.dev/v1alpha1/servarrapps";
    const NAMESPACE: &str = "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps";

    fn prowlarr(name: &str, namespace: &str, sync: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": name, "namespace": namespace },
            "spec": { "app": "Prowlarr", "prowlarrSync": sync }
        })
    }

    async fn mount(server: &MockServer, at: &str, items: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrAppList",
                "metadata": {}, "items": items
            })))
            .mount(server)
            .await;
    }

    async fn consent(server: &MockServer, from: Option<&str>) {
        let annotations = from.map(|v| serde_json::json!({ "servarr.dev/allow-sync-from": v }));
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/media"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "v1", "kind": "Namespace",
                "metadata": { "name": "media", "annotations": annotations }
            })))
            .mount(server)
            .await;
    }

    async fn names(server: &MockServer, cluster_wide: bool) -> Result<Vec<String>, kube::Error> {
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        let client = Client::try_from(config).expect("client");
        let scope = Scope {
            namespace: "media",
            cluster_wide,
        };
        let found = syncing_instances(&client, scope, AppType::Prowlarr).await?;
        Ok(found.iter().map(ResourceExt::name_any).collect())
    }

    #[tokio::test]
    async fn an_instance_of_another_namespace_that_syncs_this_one_is_found() {
        let server = MockServer::start().await;
        let scoped = serde_json::json!({ "enabled": true, "namespaceScope": "media" });
        let own = serde_json::json!({ "enabled": true });
        let items = serde_json::json!([
            prowlarr("scoped", "infra", scoped),
            prowlarr("local", "media", own.clone()),
            prowlarr("elsewhere", "infra", own),
            prowlarr("off", "media", serde_json::json!({ "enabled": false })),
            prowlarr(
                "kept",
                "media",
                serde_json::json!({ "enabled": true, "autoRemove": false })
            ),
        ]);
        mount(&server, CLUSTER, items).await;
        consent(&server, Some("infra")).await;

        assert_eq!(
            names(&server, true).await.expect("list"),
            ["scoped", "local"]
        );
    }

    #[tokio::test]
    async fn an_instance_of_another_namespace_without_consent_is_dropped() {
        let server = MockServer::start().await;
        let scoped = serde_json::json!({ "enabled": true, "namespaceScope": "media" });
        let own = serde_json::json!({ "enabled": true });
        let items = serde_json::json!([
            prowlarr("scoped", "infra", scoped),
            prowlarr("local", "media", own),
        ]);
        mount(&server, CLUSTER, items).await;
        consent(&server, None).await;

        assert_eq!(names(&server, true).await.expect("list"), ["local"]);
    }

    #[tokio::test]
    async fn an_instance_without_consent_gets_no_cleanup_finalizer() {
        for (from, expected) in [(None, 0), (Some("infra"), 1)] {
            let server = MockServer::start().await;
            let scoped = serde_json::json!({ "enabled": true, "namespaceScope": "media" });
            mount(
                &server,
                CLUSTER,
                serde_json::json!([prowlarr("scoped", "infra", scoped)]),
            )
            .await;
            consent(&server, from).await;
            let client = crate::testutils::build_mock_client(&server.uri()).await;
            let scope = Scope {
                namespace: "media",
                cluster_wide: true,
            };

            let found = finalizer_instances(&client, scope).await.expect("list");

            assert_eq!(found.len(), expected, "{from:?}");
        }
    }

    #[tokio::test]
    async fn a_namespaced_operator_reads_its_namespace_only() {
        let server = MockServer::start().await;
        let own = serde_json::json!({ "enabled": true });
        mount(
            &server,
            NAMESPACE,
            serde_json::json!([prowlarr("local", "media", own)]),
        )
        .await;

        assert_eq!(names(&server, false).await.expect("list"), ["local"]);
    }

    #[tokio::test]
    async fn a_refused_cluster_list_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;

        let error = names(&server, true).await.expect_err("a refused list");

        assert!(
            matches!(&error, kube::Error::Api(status) if status.code == 403),
            "{error}"
        );
    }
}
