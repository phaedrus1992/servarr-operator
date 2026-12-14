//! The `Degraded` condition, including the case where a Transmission peer blocklist blocks
//! every peer behind a Gateway (#873).
//!
//! A Gateway replaces the source address of each peer with its own private pod address. A
//! blocklist that covers private address space then rejects all peers.

use std::collections::BTreeSet;

use k8s_openapi::api::core::v1::Service;
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use kube::api::{Api, DynamicObject, ListParams};
use kube::discovery::ApiResource;
use kube::{Client, ResourceExt};
use servarr_api::k8s::is_kube_not_found;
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

/// Result of the peer blocklist check.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PeerCheck {
    /// No blocklist sits behind a Gateway.
    Clear,
    /// This TCPRoute carries the peer port of an app with a peer blocklist.
    Blocked(String),
    /// The check could not finish. The text names the step that failed.
    Unknown(&'static str),
}

/// A Service and port that a TCPRoute sends traffic to.
#[derive(Debug, Clone, PartialEq)]
struct RouteBackend {
    route: String,
    service: String,
    port: i64,
}

/// Build the `Degraded` condition. A Deployment that is not ready takes precedence over the
/// peer blocklist check.
pub(super) fn degraded_condition(
    ready: bool,
    ready_replicas: i32,
    peers: &PeerCheck,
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
    match peers {
        PeerCheck::Blocked(route) => Condition::ok(
            condition_types::DEGRADED,
            "BlocklistBlocksPeers",
            TenantSafeMessage::new(format!(
                "The peer blocklist is on, and TCPRoute {route} sends the peer port through a \
                 Gateway. Turn the blocklist off. See docs/troubleshooting.md before you add a \
                 settings map to the CR."
            )),
            now,
        ),
        PeerCheck::Unknown(cause) => Condition::unknown(
            condition_types::DEGRADED,
            "BlocklistCheckFailed",
            TenantSafeMessage::new(*cause),
            now,
        ),
        PeerCheck::Clear => Condition::fail(
            condition_types::DEGRADED,
            "AllHealthy",
            TenantSafeMessage::new("All resources healthy"),
            now,
        ),
    }
}

/// The blocklist state that the running Transmission reports. `None` when the health check is
/// off, and `Err` when the operator asked and got no answer.
type LiveSession = Option<Result<SessionInfo, ()>>;

/// Find out whether a Transmission peer blocklist sits behind a TCPRoute.
///
/// The running Transmission is the authority for the blocklist, because `settings.json` on
/// the volume can differ from the CR. The CR applies when the health check is off.
pub(super) async fn check_peer_blocklist(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    access: Option<&Result<TransmissionAccess, String>>,
) -> PeerCheck {
    if app.spec.app != AppType::Transmission {
        return PeerCheck::Clear;
    }
    let backends = match list_route_backends(client, ns).await {
        Ok(backends) if backends.is_empty() => return PeerCheck::Clear,
        Ok(backends) => backends,
        Err(cause) => return PeerCheck::Unknown(cause),
    };
    let services = match app_services(client, app, ns).await {
        Ok(services) => services,
        Err(cause) => return PeerCheck::Unknown(cause),
    };
    let live = read_live_session(app, access).await;
    judge(app, &backends, &services, &live)
}

fn judge(
    app: &ServarrApp,
    backends: &[RouteBackend],
    services: &[Service],
    live: &LiveSession,
) -> PeerCheck {
    let info = live.as_ref().and_then(|r| r.as_ref().ok());
    let enabled = blocklist_enabled(app, info);
    if enabled == Some(false) {
        return PeerCheck::Clear;
    }
    let endpoints = peer_endpoints(app, services, &peer_ports(app, info));
    match exposing_route(backends, &endpoints) {
        Some(route) if enabled == Some(true) => PeerCheck::Blocked(route),
        _ if matches!(live, Some(Err(()))) && targets_app(app, services, backends) => {
            PeerCheck::Unknown(
                "Cannot read the peer blocklist state from Transmission. Check the app logs.",
            )
        }
        _ => PeerCheck::Clear,
    }
}

async fn read_live_session(
    app: &ServarrApp,
    access: Option<&Result<TransmissionAccess, String>>,
) -> LiveSession {
    let access = match access? {
        Ok(access) => access,
        Err(_) => return Some(Err(())),
    };
    Some(access.client.session_get().await.map_err(|e| {
        warn!(app = %app.name_any(), error = %e.log_summary(),
            "peer blocklist check: session-get failed");
    }))
}

fn transmission_config(app: &ServarrApp) -> Option<&TransmissionConfig> {
    match app.spec.app_config {
        Some(AppConfig::Transmission(ref tc)) => Some(tc),
        _ => None,
    }
}

fn blocklist_enabled(app: &ServarrApp, live: Option<&SessionInfo>) -> Option<bool> {
    let from_cr = transmission_config(app)
        .and_then(|tc| tc.settings.get("blocklist-enabled"))
        .and_then(serde_json::Value::as_bool);
    live.and_then(|s| s.blocklist_enabled).or(from_cr)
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

/// The Service and port pairs that reach the peer port of the app pods.
fn peer_endpoints(
    app: &ServarrApp,
    services: &[Service],
    ports: &BTreeSet<i64>,
) -> BTreeSet<(String, i64)> {
    let own = common::service_name(app);
    let mut endpoints: BTreeSet<(String, i64)> =
        ports.iter().map(|port| (own.clone(), *port)).collect();
    for service in services {
        let service_ports = service.spec.as_ref().and_then(|s| s.ports.as_ref());
        for port in service_ports.into_iter().flatten() {
            let target = match port.target_port {
                Some(IntOrString::Int(target)) => i64::from(target),
                _ => i64::from(port.port),
            };
            if ports.contains(&target) {
                endpoints.insert((service.name_any(), i64::from(port.port)));
            }
        }
    }
    endpoints
}

fn exposing_route(
    backends: &[RouteBackend],
    endpoints: &BTreeSet<(String, i64)>,
) -> Option<String> {
    backends
        .iter()
        .find(|b| endpoints.contains(&(b.service.clone(), b.port)))
        .map(|b| b.route.clone())
}

/// `true` when some route sends traffic to the app, on any port.
fn targets_app(app: &ServarrApp, services: &[Service], backends: &[RouteBackend]) -> bool {
    let own = common::service_name(app);
    backends
        .iter()
        .any(|b| b.service == own || services.iter().any(|s| s.name_any() == b.service))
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

async fn list_route_backends(client: &Client, ns: &str) -> Result<Vec<RouteBackend>, &'static str> {
    let resource = ApiResource {
        group: "gateway.networking.k8s.io".into(),
        version: "v1alpha2".into(),
        api_version: "gateway.networking.k8s.io/v1alpha2".into(),
        kind: "TCPRoute".into(),
        plural: "tcproutes".into(),
    };
    let api = Api::<DynamicObject>::namespaced_with(client.clone(), ns, &resource);
    match api.list(&ListParams::default()).await {
        Ok(list) => Ok(list.iter().flat_map(|r| route_backends(r, ns)).collect()),
        // A cluster without the TCPRoute CRD has no route to find.
        Err(e) if is_kube_not_found(&e) => {
            debug!(%ns, "peer blocklist check: no TCPRoute API in this cluster");
            Ok(Vec::new())
        }
        Err(e) => {
            warn!(%ns, error = %kube_err_summary(&e), "peer blocklist check: cannot list TCPRoutes");
            Err("Cannot list TCPRoutes. Check the operator RBAC.")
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

/// The Services that reach the app pods, including hand-made peer Services.
async fn app_services(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
) -> Result<Vec<Service>, &'static str> {
    Api::<Service>::namespaced(client.clone(), ns)
        .list(&ListParams::default())
        .await
        .map(|list| {
            list.items
                .into_iter()
                .filter(|s| selects_app(s, app))
                .collect()
        })
        .map_err(|e| {
            warn!(%ns, error = %kube_err_summary(&e), "peer blocklist check: cannot list Services");
            "Cannot list Services. Check the operator RBAC."
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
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
        assert_eq!(blocklist_enabled(&on, None), Some(true));
        assert_eq!(
            blocklist_enabled(&on, Some(&session(false, 1))),
            Some(false)
        );
        // The #873 cluster: an empty settings map, with the blocklist on in the volume.
        let empty = app(json!({}), None);
        assert_eq!(
            blocklist_enabled(&empty, Some(&session(true, 1))),
            Some(true)
        );
        assert_eq!(blocklist_enabled(&empty, None), None);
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

    fn backends(service: &str, port: i64) -> Vec<RouteBackend> {
        route_backends(
            &route(json!({ "rules": [{ "backendRefs": [{ "name": service, "port": port }] }] })),
            "media",
        )
    }

    fn peer_service(port: i32, target: serde_json::Value) -> Service {
        serde_json::from_value(json!({
            "metadata": { "name": "peer-svc" },
            "spec": {
                "selector": { "app.kubernetes.io/instance": "tx" },
                "ports": [{ "port": port, "targetPort": target }],
            },
        }))
        .expect("service")
    }

    #[test]
    fn exposing_route_needs_both_the_service_and_the_port() {
        let app = app(json!({}), None);
        let endpoints = peer_endpoints(&app, &[], &BTreeSet::from([16438]));
        assert_eq!(
            exposing_route(&backends("tx", 16438), &endpoints).as_deref(),
            Some("transmission-peer")
        );
        assert_eq!(exposing_route(&backends("tx", 9091), &endpoints), None);
        assert_eq!(exposing_route(&backends("other", 16438), &endpoints), None);
    }

    #[test]
    fn peer_endpoints_follows_the_target_port_of_a_hand_made_service() {
        let app = app(json!({}), None);
        let ports = BTreeSet::from([51413]);
        let mapped = peer_endpoints(&app, &[peer_service(16438, json!(51413))], &ports);
        assert!(mapped.contains(&("peer-svc".to_string(), 16438)));
        let other = peer_endpoints(&app, &[peer_service(16438, json!(80))], &ports);
        assert!(!other.contains(&("peer-svc".to_string(), 16438)));
    }

    #[test]
    fn judge_reports_unknown_when_transmission_gives_no_answer() {
        let empty = app(json!({}), None);
        let failed: LiveSession = Some(Err(()));
        assert!(matches!(
            judge(&empty, &backends("tx", 16438), &[], &failed),
            PeerCheck::Unknown(_)
        ));
        assert_eq!(
            judge(&empty, &backends("other", 16438), &[], &failed),
            PeerCheck::Clear
        );
        // With the health check off, an absent key means the Transmission default: off.
        assert_eq!(
            judge(&empty, &backends("tx", 51413), &[], &None),
            PeerCheck::Clear
        );
    }

    #[test]
    fn a_hand_made_service_counts_as_a_route_to_the_app() {
        let empty = app(json!({}), None);
        let services = [peer_service(1, json!(2))];
        let failed: LiveSession = Some(Err(()));
        assert!(matches!(
            judge(&empty, &backends("peer-svc", 1), &services, &failed),
            PeerCheck::Unknown(_)
        ));
        assert_eq!(
            judge(&empty, &backends("other", 1), &services, &failed),
            PeerCheck::Clear
        );
    }

    #[tokio::test]
    async fn an_unresolved_client_is_a_failed_live_read() {
        let access: Result<TransmissionAccess, String> = Err("no client".into());
        let live = read_live_session(&app(json!({}), None), Some(&access)).await;
        assert!(matches!(live, Some(Err(()))));
        assert!(
            read_live_session(&app(json!({}), None), None)
                .await
                .is_none()
        );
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
        let blocked_check = PeerCheck::Blocked("transmission-peer".into());
        let not_ready = degraded_condition(false, 0, &blocked_check, "now");
        assert_eq!(not_ready.reason, "DeploymentNotReady");
        let blocked = degraded_condition(true, 1, &blocked_check, "now");
        assert_eq!(
            (blocked.status.as_str(), blocked.reason.as_str()),
            ("True", "BlocklistBlocksPeers")
        );
        assert!(blocked.message.contains("transmission-peer"));
        let unknown = degraded_condition(true, 1, &PeerCheck::Unknown("why"), "now");
        assert_eq!(unknown.status, "Unknown");
        let healthy = degraded_condition(true, 1, &PeerCheck::Clear, "now");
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

    async fn check(app: &ServarrApp, server: &MockServer) -> PeerCheck {
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        check_peer_blocklist(&client, app, "media", None).await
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
            "spec": {
                "selector": { "app.kubernetes.io/instance": "tx" },
                "ports": [{ "port": 16438 }],
            },
        }]);
        mock_list(&server, SERVICES, 200, services).await;

        let on = app(json!({ "blocklist-enabled": true }), Some(16438));
        assert_eq!(
            check(&on, &server).await,
            PeerCheck::Blocked("transmission-peer".into())
        );
        let off = app(json!({ "blocklist-enabled": false }), Some(16438));
        assert_eq!(check(&off, &server).await, PeerCheck::Clear);
    }

    #[tokio::test]
    async fn reports_nothing_when_the_cluster_has_no_tcproute_api() {
        let server = MockServer::start().await;
        let on = app(json!({ "blocklist-enabled": true }), None);
        assert_eq!(check(&on, &server).await, PeerCheck::Clear);
    }

    #[tokio::test]
    async fn reports_unknown_when_a_list_is_forbidden() {
        let server = MockServer::start().await;
        mock_list(&server, ROUTES, 403, json!([])).await;
        let on = app(json!({ "blocklist-enabled": true }), None);
        assert!(matches!(check(&on, &server).await, PeerCheck::Unknown(_)));
    }

    fn any_json() -> impl Strategy<Value = serde_json::Value> {
        let leaf = prop_oneof![
            Just(serde_json::Value::Null),
            any::<i64>().prop_map(|n| json!(n)),
            "(tx|media|other|Service)?".prop_map(|s| json!(s)),
        ];
        leaf.prop_recursive(5, 48, 4, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(|v| json!(v)),
                prop::collection::btree_map(
                    "(rules|backendRefs|name|port|namespace|kind)",
                    inner,
                    0..5
                )
                .prop_map(|m| json!(m)),
            ]
        })
    }

    proptest! {
        #[test]
        fn route_backends_accepts_any_spec(spec in any_json()) {
            route_backends(&route(spec), "media");
        }

        #[test]
        fn route_backends_drops_other_namespaces(ns in "[a-z]{1,8}") {
            let spec = json!({ "rules": [{ "backendRefs": [
                { "name": "tx", "port": 1, "namespace": ns.clone() }
            ]}]});
            prop_assert_eq!(route_backends(&route(spec), "media").len(), usize::from(ns == "media"));
        }

        #[test]
        fn peer_ports_holds_every_source(
            cr in proptest::option::of(1..i32::from(u16::MAX)),
            live in proptest::option::of(1..i64::from(u16::MAX)),
        ) {
            let info = live.map(|port| session(true, port));
            let ports = peer_ports(&app(json!({}), cr), info.as_ref());
            prop_assert!(!ports.is_empty());
            prop_assert!(cr.is_none_or(|p| ports.contains(&i64::from(p))));
            prop_assert!(live.is_none_or(|p| ports.contains(&p)));
        }

        #[test]
        fn selects_app_accepts_only_a_non_empty_subset(
            keys in prop::collection::btree_set("app\\.kubernetes\\.io/(name|instance)|x", 0..3),
        ) {
            let app = app(json!({}), None);
            let labels = common::labels(&app);
            let selector: std::collections::BTreeMap<_, _> = keys
                .iter()
                .map(|k| (k.clone(), labels.get(k).cloned().unwrap_or_else(|| "v".into())))
                .collect();
            let service: Service =
                serde_json::from_value(json!({ "spec": { "selector": selector } }))
                    .expect("service");
            let subset = !keys.is_empty() && keys.iter().all(|k| labels.contains_key(k));
            prop_assert_eq!(selects_app(&service, &app), subset);
        }
    }
}
