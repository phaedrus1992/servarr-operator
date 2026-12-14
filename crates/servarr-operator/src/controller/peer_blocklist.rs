//! The `Degraded` condition, including the case where a Transmission peer blocklist blocks
//! every peer behind a Gateway (#873).
//!
//! A Gateway replaces the source address of each peer with its own private pod address. A
//! blocklist that covers private address space then rejects all peers.

use std::collections::BTreeSet;

use k8s_openapi::api::core::v1::Service;
use kube::api::{Api, DynamicObject, ListParams};
use kube::discovery::ApiResource;
use kube::{Client, ResourceExt};
use servarr_api::{SessionInfo, TenantSafeMessage};
use servarr_crds::{
    AppConfig, AppType, Condition, ServarrApp, TransmissionConfig, condition_types,
};
use servarr_resources::common;
use tracing::{debug, warn};

use super::kube_err_summary;
use super::transmission_access::TransmissionAccess;

/// Transmission listens on this port when no setting names another one.
const DEFAULT_PEER_PORT: i64 = 51413;

/// A Service and port that a TCPRoute sends traffic to.
#[derive(Debug, Clone, PartialEq)]
struct RouteBackend {
    route: String,
    service: String,
    port: i64,
}

/// Build the `Degraded` condition. A Deployment that is not ready takes precedence over a
/// blocked peer port.
pub(super) fn degraded_condition(
    ready: bool,
    ready_replicas: i32,
    blocked_route: Option<&str>,
    now: &str,
) -> Condition {
    if !ready {
        return Condition::ok(
            condition_types::DEGRADED,
            "DeploymentNotReady",
            TenantSafeMessage::new(format!("{ready_replicas} replica(s) ready")),
            now,
        );
    }
    match blocked_route {
        Some(route) => Condition::ok(
            condition_types::DEGRADED,
            "BlocklistBlocksPeers",
            TenantSafeMessage::new(format!(
                "The peer blocklist is on, and TCPRoute {route} sends the peer port through a \
                 Gateway. Set appConfig.transmission.settings.blocklist-enabled to false."
            )),
            now,
        ),
        None => Condition::fail(
            condition_types::DEGRADED,
            "AllHealthy",
            TenantSafeMessage::new("All resources healthy"),
            now,
        ),
    }
}

/// Name of the TCPRoute that carries the peer port of a Transmission app with a peer
/// blocklist, or `None` when there is no such route.
///
/// The running Transmission is the authority for the blocklist, because `settings.json` on
/// the volume can differ from the CR. The CR applies when the operator cannot ask it.
pub(super) async fn find_blocked_route(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    access: Option<&Result<TransmissionAccess, String>>,
) -> Option<String> {
    if app.spec.app != AppType::Transmission {
        return None;
    }
    let backends = list_route_backends(client, ns).await;
    if backends.is_empty() {
        return None;
    }
    let live = read_live_session(app, access).await;
    if !blocklist_enabled(app, live.as_ref()) {
        return None;
    }
    let ports = peer_ports(app, live.as_ref());
    let services = app_services(client, app, ns).await;
    exposing_route(&backends, &services, &ports)
}

async fn read_live_session(
    app: &ServarrApp,
    access: Option<&Result<TransmissionAccess, String>>,
) -> Option<SessionInfo> {
    let access = access?.as_ref().ok()?;
    access
        .client
        .session_get()
        .await
        .inspect_err(|e| {
            warn!(app = %app.name_any(), error = %e.log_summary(),
                "peer blocklist check: session-get failed, using the CR settings");
        })
        .ok()
}

fn transmission_config(app: &ServarrApp) -> Option<&TransmissionConfig> {
    match app.spec.app_config {
        Some(AppConfig::Transmission(ref tc)) => Some(tc),
        _ => None,
    }
}

fn blocklist_enabled(app: &ServarrApp, live: Option<&SessionInfo>) -> bool {
    let from_cr = transmission_config(app)
        .and_then(|tc| tc.settings.get("blocklist-enabled"))
        .and_then(serde_json::Value::as_bool);
    live.and_then(|s| s.blocklist_enabled)
        .or(from_cr)
        .unwrap_or(false)
}

/// Every port that can be the peer port: the CR `peerPort`, the CR setting, and the live one.
fn peer_ports(app: &ServarrApp, live: Option<&SessionInfo>) -> BTreeSet<i64> {
    let config = transmission_config(app);
    let mut ports: BTreeSet<i64> = [
        config
            .and_then(|tc| tc.peer_port.as_ref())
            .map(|p| i64::from(p.port)),
        config
            .and_then(|tc| tc.settings.get("peer-port"))
            .and_then(serde_json::Value::as_i64),
        live.and_then(|s| s.peer_port),
    ]
    .into_iter()
    .flatten()
    .collect();
    if ports.is_empty() {
        ports.insert(DEFAULT_PEER_PORT);
    }
    ports
}

fn exposing_route(
    backends: &[RouteBackend],
    services: &BTreeSet<String>,
    ports: &BTreeSet<i64>,
) -> Option<String> {
    backends
        .iter()
        .find(|b| services.contains(&b.service) && ports.contains(&b.port))
        .map(|b| b.route.clone())
}

/// Same-namespace Service backends of one TCPRoute.
fn route_backends(route: &DynamicObject, ns: &str) -> Vec<RouteBackend> {
    let name = route.name_any();
    let rules = route.data["spec"]["rules"].as_array();
    rules
        .into_iter()
        .flatten()
        .filter_map(|rule| rule["backendRefs"].as_array())
        .flatten()
        .filter(|r| r["kind"].as_str().is_none_or(|kind| kind == "Service"))
        .filter(|r| r["namespace"].as_str().is_none_or(|other| other == ns))
        .filter_map(|r| {
            Some(RouteBackend {
                route: name.clone(),
                service: r["name"].as_str()?.to_string(),
                port: r["port"].as_i64()?,
            })
        })
        .collect()
}

async fn list_route_backends(client: &Client, ns: &str) -> Vec<RouteBackend> {
    let resource = ApiResource {
        group: "gateway.networking.k8s.io".into(),
        version: "v1alpha2".into(),
        api_version: "gateway.networking.k8s.io/v1alpha2".into(),
        kind: "TCPRoute".into(),
        plural: "tcproutes".into(),
    };
    let api = Api::<DynamicObject>::namespaced_with(client.clone(), ns, &resource);
    match api.list(&ListParams::default()).await {
        Ok(list) => list.iter().flat_map(|r| route_backends(r, ns)).collect(),
        // A cluster without the TCPRoute CRD answers 404.
        Err(kube::Error::Api(e)) if e.code == 404 => {
            debug!(%ns, "peer blocklist check: no TCPRoute API in this cluster");
            Vec::new()
        }
        Err(e) => {
            warn!(%ns, error = %kube_err_summary(&e), "peer blocklist check: cannot list TCPRoutes");
            Vec::new()
        }
    }
}

/// `true` when every selector label of the Service is a label of the app pods.
fn selects_app(service: &Service, app: &ServarrApp) -> bool {
    let pod_labels = common::labels(app);
    service
        .spec
        .as_ref()
        .and_then(|s| s.selector.as_ref())
        .is_some_and(|selector| {
            !selector.is_empty() && selector.iter().all(|(k, v)| pod_labels.get(k) == Some(v))
        })
}

/// Names of the Services that reach the app pods, including hand-made peer Services.
async fn app_services(client: &Client, app: &ServarrApp, ns: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::from([common::service_name(app)]);
    match Api::<Service>::namespaced(client.clone(), ns)
        .list(&ListParams::default())
        .await
    {
        Ok(list) => names.extend(
            list.iter()
                .filter(|s| selects_app(s, app))
                .map(ResourceExt::name_any),
        ),
        Err(e) => {
            warn!(%ns, error = %kube_err_summary(&e), "peer blocklist check: cannot list Services");
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use servarr_crds::{PeerPortConfig, ServarrAppSpec};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn app(settings: serde_json::Value, peer_port: Option<i32>) -> ServarrApp {
        let mut app = ServarrApp::new(
            "tx",
            ServarrAppSpec {
                app: AppType::Transmission,
                ..Default::default()
            },
        );
        app.spec.app_config = Some(AppConfig::Transmission(TransmissionConfig {
            settings,
            peer_port: peer_port.map(|port| PeerPortConfig {
                port,
                ..Default::default()
            }),
            ..Default::default()
        }));
        app
    }

    fn session(blocklist: bool, port: i64) -> SessionInfo {
        serde_json::from_value(json!({
            "version": "4.1.0",
            "blocklist-enabled": blocklist,
            "peer-port": port,
        }))
        .expect("session info")
    }

    fn route(spec: serde_json::Value) -> DynamicObject {
        serde_json::from_value(json!({
            "apiVersion": "gateway.networking.k8s.io/v1alpha2",
            "kind": "TCPRoute",
            "metadata": { "name": "transmission-peer" },
            "spec": spec,
        }))
        .expect("route")
    }

    #[test]
    fn live_blocklist_state_wins_over_the_cr() {
        let on = app(json!({ "blocklist-enabled": true }), None);
        assert!(blocklist_enabled(&on, None));
        assert!(!blocklist_enabled(&on, Some(&session(false, 1))));
        // The #873 cluster: an empty settings map, with the blocklist on in the volume.
        assert!(blocklist_enabled(
            &app(json!({}), None),
            Some(&session(true, 1))
        ));
        assert!(!blocklist_enabled(&app(json!({}), None), None));
    }

    #[test]
    fn peer_ports_collects_every_source() {
        let app = app(json!({ "peer-port": 2000 }), Some(1000));
        let ports = peer_ports(&app, Some(&session(true, 3000)));
        assert_eq!(ports, BTreeSet::from([1000, 2000, 3000]));
    }

    #[test]
    fn peer_ports_falls_back_to_the_transmission_default() {
        let ports = peer_ports(&app(json!(null), None), None);
        assert_eq!(ports, BTreeSet::from([DEFAULT_PEER_PORT]));
    }

    #[test]
    fn route_backends_keeps_same_namespace_services_only() {
        let route = route(json!({ "rules": [{ "backendRefs": [
            { "name": "tx", "port": 16438 },
            { "name": "tx", "port": 1, "namespace": "media", "kind": "Service" },
            { "name": "tx", "port": 2, "namespace": "other" },
            { "name": "tx", "port": 3, "kind": "ServiceImport" },
            { "name": "tx" },
        ]}]}));
        let ports: Vec<i64> = route_backends(&route, "media")
            .iter()
            .map(|b| b.port)
            .collect();
        assert_eq!(ports, vec![16438, 1]);
    }

    #[test]
    fn route_backends_tolerates_a_route_without_rules() {
        assert!(route_backends(&route(json!({})), "media").is_empty());
    }

    #[test]
    fn exposing_route_needs_both_the_service_and_the_port() {
        let backends = route_backends(
            &route(json!({ "rules": [{ "backendRefs": [{ "name": "tx", "port": 16438 }] }] })),
            "media",
        );
        let services = BTreeSet::from(["tx".to_string()]);
        let port = BTreeSet::from([16438]);
        assert_eq!(
            exposing_route(&backends, &services, &port).as_deref(),
            Some("transmission-peer")
        );
        assert_eq!(
            exposing_route(&backends, &services, &BTreeSet::from([9091])),
            None
        );
        assert_eq!(exposing_route(&backends, &BTreeSet::new(), &port), None);
    }

    #[test]
    fn selects_app_requires_a_non_empty_matching_selector() {
        let app = app(json!({}), None);
        let service = |selector: serde_json::Value| -> Service {
            serde_json::from_value(json!({ "spec": { "selector": selector } })).expect("service")
        };
        let matching = json!({ "app.kubernetes.io/instance": "tx" });
        assert!(selects_app(&service(matching), &app));
        assert!(!selects_app(&service(json!({})), &app));
        assert!(!selects_app(&service(json!({ "app": "other" })), &app));
    }

    #[test]
    fn degraded_condition_names_the_cause() {
        let not_ready = degraded_condition(false, 0, Some("r"), "now");
        assert_eq!(not_ready.reason, "DeploymentNotReady");
        let blocked = degraded_condition(true, 1, Some("transmission-peer"), "now");
        assert_eq!(
            (blocked.status.as_str(), blocked.reason.as_str()),
            ("True", "BlocklistBlocksPeers")
        );
        assert!(blocked.message.contains("transmission-peer"));
        let healthy = degraded_condition(true, 1, None, "now");
        assert_eq!(healthy.status, "False");
    }

    async fn mock_list(
        server: &MockServer,
        route_path: &str,
        status: u16,
        items: serde_json::Value,
    ) {
        Mock::given(method("GET"))
            .and(path(route_path))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({
                "apiVersion": "v1", "kind": "List", "metadata": {}, "items": items,
            })))
            .mount(server)
            .await;
    }

    const ROUTES: &str = "/apis/gateway.networking.k8s.io/v1alpha2/namespaces/media/tcproutes";
    const SERVICES: &str = "/api/v1/namespaces/media/services";

    async fn blocked_route(app: &ServarrApp, server: &MockServer) -> Option<String> {
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        find_blocked_route(&client, app, "media", None).await
    }

    /// A hand-made peer Service, as on the #873 cluster.
    #[tokio::test]
    async fn finds_a_route_through_a_hand_made_peer_service() {
        let server = MockServer::start().await;
        let routes = json!([route(json!({ "rules": [
            { "backendRefs": [{ "name": "peer-svc", "port": 16438 }] }
        ]}))]);
        mock_list(&server, ROUTES, 200, routes).await;
        let services = json!([{
            "metadata": { "name": "peer-svc" },
            "spec": { "selector": { "app.kubernetes.io/instance": "tx" } },
        }]);
        mock_list(&server, SERVICES, 200, services).await;

        let on = app(json!({ "blocklist-enabled": true }), Some(16438));
        assert_eq!(
            blocked_route(&on, &server).await.as_deref(),
            Some("transmission-peer")
        );
        let off = app(json!({ "blocklist-enabled": false }), Some(16438));
        assert_eq!(blocked_route(&off, &server).await, None);
    }

    #[tokio::test]
    async fn reports_nothing_when_the_cluster_has_no_tcproute_api() {
        let server = MockServer::start().await;
        let on = app(json!({ "blocklist-enabled": true }), None);
        assert_eq!(blocked_route(&on, &server).await, None);
    }
}
