use super::*;
use serde_json::json;
use servarr_crds::{AdminCredentialsSpec, AppType, ServarrAppSpec};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const POLICY: &str = "/apis/networking.k8s.io/v1/namespaces/media/networkpolicies/houndarr";

fn app(network_policy: bool) -> ServarrApp {
    let mut app = ServarrApp::new(
        "houndarr",
        ServarrAppSpec {
            app: AppType::Houndarr,
            network_policy: Some(network_policy),
            admin_credentials: Some(AdminCredentialsSpec {
                secret_name: "admin".into(),
            }),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-houndarr".into());
    app
}

fn policy(owner: &str) -> serde_json::Value {
    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "NetworkPolicy",
        "metadata": {
            "name": "houndarr",
            "namespace": "media",
            "ownerReferences": [{
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "name": "houndarr",
                "uid": owner,
            }],
        },
    })
}

async fn answer(server: &MockServer, verb: &str, status: u16, body: serde_json::Value, times: u64) {
    Mock::given(method(verb))
        .and(path(POLICY))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .expect(times)
        .mount(server)
        .await;
}

async fn run(server: &MockServer, app: &ServarrApp, namespace: Option<&str>) -> Vec<&'static str> {
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let params = PatchParams::apply("test").force();
    reconcile(&client, app, namespace, &params)
        .await
        .expect("reconcile")
        .iter()
        .map(|event| event.reason)
        .collect()
}

#[tokio::test]
async fn a_policy_that_is_turned_off_is_deleted_and_the_open_routes_are_reported() {
    let server = MockServer::start().await;
    answer(&server, "GET", 200, policy("uid-houndarr"), 1).await;
    answer(&server, "DELETE", 200, policy("uid-houndarr"), 1).await;

    let reasons = run(&server, &app(false), Some("ops")).await;

    assert_eq!(reasons, ["FirstRunRoutesOpen"]);
}

#[tokio::test]
async fn a_policy_of_someone_else_is_kept() {
    let server = MockServer::start().await;
    answer(&server, "GET", 200, policy("another"), 1).await;
    answer(&server, "DELETE", 200, policy("another"), 0).await;

    let reasons = run(&server, &app(false), Some("ops")).await;

    assert_eq!(reasons, ["FirstRunRoutesUnknown"]);
}

#[tokio::test]
async fn a_failed_delete_is_reported_and_does_not_fail_the_reconcile() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        403,
        json!({ "kind": "Status", "code": 403 }),
        1,
    )
    .await;

    let reasons = run(&server, &app(false), Some("ops")).await;

    assert_eq!(reasons, ["StaleNetworkPolicyNotDeleted"]);
}

/// The warning and the policy builder decide the same question in two crates.
#[tokio::test]
async fn the_warning_is_silent_only_when_the_policy_restricts_the_routes() {
    for namespace in [Some("ops"), None] {
        let server = MockServer::start().await;
        answer(&server, "PATCH", 200, policy("uid-houndarr"), 1).await;

        let reasons = run(&server, &app(true), namespace).await;

        let built = servarr_resources::networkpolicy::build(&app(true), namespace).expect("policy");
        let ingress = built.spec.and_then(|s| s.ingress).unwrap_or_default();
        let restricted = serde_json::to_string(&ingress)
            .expect("json")
            .contains("servarr-operator");
        assert_eq!(reasons.is_empty(), restricted, "{namespace:?}");
    }
}

#[test]
fn a_stale_policy_names_the_first_run_risk_only_while_the_first_run_is_pending() {
    let pending = stale_policy_event("houndarr", true).note.to_string();
    let done = stale_policy_event("houndarr", false).note.to_string();

    assert!(
        pending.contains("first-run routes can be open"),
        "{pending}"
    );
    assert!(!done.contains("first-run"), "{done}");
}

#[tokio::test]
async fn a_policy_of_someone_else_gives_no_event_after_the_first_login() {
    let server = MockServer::start().await;
    answer(&server, "GET", 200, policy("another"), 1).await;
    let mut verified = app(false);
    verified.status = Some(
        serde_json::from_value(json!({ "conditions": [{
            "conditionType": "AdminAccountVerified", "status": "True", "reason": "LoginSeen",
            "message": "x", "lastTransitionTime": "2026-01-01T00:00:00Z"
        }] }))
        .expect("status"),
    );

    let reasons = run(&server, &verified, Some("ops")).await;

    assert!(reasons.is_empty(), "{reasons:?}");
}

#[tokio::test]
async fn a_refused_apply_names_the_policy() {
    let server = MockServer::start().await;
    let refusal = json!({"kind": "Status", "apiVersion": "v1", "code": 422, "reason": "Invalid"});
    answer(&server, "PATCH", 422, refusal, 1).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let params = PatchParams::apply("test").force();

    let error = reconcile(&client, &app(true), Some("ops"), &params)
        .await
        .err()
        .expect("the apply is refused");

    assert!(
        error
            .public_summary()
            .starts_with("cannot apply NetworkPolicy houndarr: ")
    );
}
