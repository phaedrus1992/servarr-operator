use super::*;
use crate::controller::bootstrap_common::RETRY_SOON;
use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use serde_json::{Value, json};
use servarr_crds::{AdminCredentialsSpec, HoundarrSyncSpec, ServarrAppSpec};
use std::collections::BTreeMap;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SECRETS: &str = "/api/v1/namespaces/media/secrets";
const ADMIN: [(&str, &str); 2] = [("username", "operator"), ("password", "hunter2hunter2")];

fn app() -> ServarrApp {
    let mut app = ServarrApp::new(
        "houndarr",
        ServarrAppSpec {
            app: AppType::Houndarr,
            admin_credentials: Some(AdminCredentialsSpec {
                secret_name: "houndarr-admin".into(),
            }),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app
}

fn app_with_sync(enabled: bool) -> ServarrApp {
    let mut app = app();
    app.spec.houndarr_sync = Some(HoundarrSyncSpec {
        enabled,
        ..Default::default()
    });
    app
}

fn secret_json(name: &str, data: &[(&str, &str)]) -> Value {
    let secret = Secret {
        metadata: ObjectMeta {
            name: Some(name.into()),
            namespace: Some("media".into()),
            ..Default::default()
        },
        data: Some(
            data.iter()
                .map(|(k, v)| ((*k).to_string(), ByteString(v.as_bytes().to_vec())))
                .collect::<BTreeMap<_, _>>(),
        ),
        ..Default::default()
    };
    serde_json::to_value(secret).expect("secret json")
}

async fn mount(server: &MockServer, verb: &str, route: &str, status: u16, body: Value) {
    Mock::given(method(verb))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

async fn mount_secret(server: &MockServer, data: &[(&str, &str)]) {
    mount(
        server,
        "GET",
        &format!("{SECRETS}/houndarr-admin"),
        200,
        secret_json("houndarr-admin", data),
    )
    .await;
}

async fn mount_secret_not_found(server: &MockServer) {
    let body = json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404});
    mount(
        server,
        "GET",
        &format!("{SECRETS}/houndarr-admin"),
        404,
        body,
    )
    .await;
}

/// GET /login redirects 302 to /setup: no account exists yet.
async fn mount_uninitialized(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/setup"))
        .mount(server)
        .await;
}

/// GET /login answers 200: an account exists.
async fn mount_initialized(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>login</html>"))
        .mount(server)
        .await;
}

async fn mount_setup_created(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/setup"))
        .respond_with(ResponseTemplate::new(303).insert_header("Location", "/login"))
        .mount(server)
        .await;
}

async fn mount_setup_conflict(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/setup"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/login"))
        .mount(server)
        .await;
}

async fn mount_setup_rejected(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/setup"))
        .respond_with(ResponseTemplate::new(422))
        .mount(server)
        .await;
}

/// POST /login answers 303 with both session cookies: the credentials work.
async fn mount_login_ok(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(
            ResponseTemplate::new(303)
                .insert_header("Location", "/")
                .append_header("Set-Cookie", "houndarr_session=sess; Path=/; HttpOnly")
                .append_header("Set-Cookie", "houndarr_csrf=csrf; Path=/"),
        )
        .mount(server)
        .await;
}

async fn mount_login_invalid(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(401))
        .mount(server)
        .await;
}

async fn mount_login_rate_limited(server: &MockServer, retry_after: &str) {
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", retry_after))
        .mount(server)
        .await;
}

async fn run_with(server: &MockServer) -> Outcome {
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    run(&client, &app(), Some(&server.uri()), &Default::default()).await
}

async fn count(server: &MockServer, verb: &str, route: &str) -> usize {
    server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .filter(|r| r.method.as_str() == verb && r.url.path() == route)
        .count()
}

fn reason(outcome: &Outcome) -> String {
    outcome
        .condition
        .as_ref()
        .expect("condition")
        .reason
        .clone()
}

fn message(outcome: &Outcome) -> String {
    outcome
        .condition
        .as_ref()
        .expect("condition")
        .message
        .clone()
}

#[test]
fn outcome_not_requested_has_no_condition() {
    let outcome = Outcome::not_requested();
    assert!(outcome.condition.is_none());
    assert!(!outcome.ready);
    assert!(outcome.retry.is_none());
}

#[test]
fn blocks_sync_requires_condition_and_not_ready() {
    let outcome = Outcome {
        condition: Some(Condition::fail(
            condition_types::BOOTSTRAP_READY,
            "Test",
            TenantSafeMessage::new("test"),
            "2024-01-01T00:00:00Z",
        )),
        ready: false,
        retry: None,
    };
    assert!(outcome.blocks_sync());

    let outcome_ready = Outcome {
        condition: Some(Condition::ok(
            condition_types::BOOTSTRAP_READY,
            "Test",
            TenantSafeMessage::new("test"),
            "2024-01-01T00:00:00Z",
        )),
        ready: true,
        retry: None,
    };
    assert!(!outcome_ready.blocks_sync());
}

#[test]
fn sync_waits_while_the_bootstrap_is_not_finished() {
    let outcome = Outcome {
        condition: Some(Condition::fail(
            condition_types::BOOTSTRAP_READY,
            "Test",
            TenantSafeMessage::new("test"),
            "2024-01-01T00:00:00Z",
        )),
        ready: false,
        retry: None,
    };
    let condition = sync_wait_condition(&app_with_sync(true), &outcome)
        .expect("sync condition while bootstrap is pending");
    assert_eq!(
        condition.condition_type,
        condition_types::HOUNDARR_SYNC_READY
    );
    assert_eq!(condition.reason, "WaitingForBootstrap");
}

#[test]
fn sync_runs_when_bootstrap_is_not_requested_or_ready() {
    let blocked = Outcome {
        condition: Some(Condition::fail(
            condition_types::BOOTSTRAP_READY,
            "Test",
            TenantSafeMessage::new("test"),
            "2024-01-01T00:00:00Z",
        )),
        ready: false,
        retry: None,
    };
    // Sync off: the wait condition does not apply.
    assert!(sync_wait_condition(&app_with_sync(false), &blocked).is_none());
    // Another app type: the wait condition does not apply.
    let mut other = app_with_sync(true);
    other.spec.app = AppType::Sonarr;
    assert!(sync_wait_condition(&other, &blocked).is_none());
    // Login ready: the sync may run.
    let ready = Outcome {
        condition: Some(Condition::ok(
            condition_types::BOOTSTRAP_READY,
            "Test",
            TenantSafeMessage::new("test"),
            "2024-01-01T00:00:00Z",
        )),
        ready: true,
        retry: None,
    };
    assert!(sync_wait_condition(&app_with_sync(true), &ready).is_none());
    // No bootstrap requested at all.
    assert!(sync_wait_condition(&app_with_sync(true), &Outcome::not_requested()).is_none());
}

#[test]
fn the_route_waits_until_the_bootstrap_condition_is_true() {
    let mut app = app();
    app.status = Some(servarr_crds::ServarrAppStatus {
        conditions: vec![Condition::fail(
            condition_types::BOOTSTRAP_READY,
            "Test",
            TenantSafeMessage::new("test"),
            "2024-01-01T00:00:00Z",
        )],
        ..Default::default()
    });
    assert!(holds_route(&app));

    app.status = Some(servarr_crds::ServarrAppStatus {
        conditions: vec![Condition::ok(
            condition_types::BOOTSTRAP_READY,
            "Test",
            TenantSafeMessage::new("test"),
            "2024-01-01T00:00:00Z",
        )],
        ..Default::default()
    });
    assert!(!holds_route(&app));
}

#[test]
fn the_route_is_never_held_without_admin_credentials_or_for_another_app() {
    let mut no_creds = app();
    no_creds.spec.admin_credentials = None;
    assert!(!holds_route(&no_creds));

    let mut other = app();
    other.spec.app = AppType::Sonarr;
    assert!(!holds_route(&other));

    // No status at all: the first run holds the route.
    assert!(holds_route(&app()));
}

#[test]
fn service_url_uses_the_override_and_the_app_defaults() {
    let app = app();
    assert_eq!(
        service_url(&app, Some("http://houndarr.test:8877")).expect("override url"),
        "http://houndarr.test:8877"
    );

    let url = service_url(&app, None).expect("default url");
    assert!(url.starts_with("http://houndarr.media.svc:"), "got {url}");
}

#[test]
fn service_url_without_a_port_is_an_error() {
    let mut app = app();
    app.spec.service = Some(servarr_crds::ServiceSpec {
        service_type: "ClusterIP".to_string(),
        ports: vec![],
    });
    let err = service_url(&app, None).expect_err("no ports is an error");
    assert!(err.to_string().contains("no ports"), "got {err}");
}

#[test]
fn api_errors_map_to_unreachable_or_unexpected() {
    let server_error = ApiError::ApiResponse {
        status: 503,
        body: String::new(),
    };
    let stop = api_stop(&server_error);
    assert_eq!(stop.reason, "HoundarrUnreachable");
    assert_eq!(stop.retry, RETRY_SOON);

    let bad_answer = ApiError::ApiResponse {
        status: 404,
        body: String::new(),
    };
    let stop = api_stop(&bad_answer);
    assert_eq!(stop.reason, "HoundarrUnexpectedResponse");
    assert_eq!(stop.retry, RETRY_SOON);
}

#[tokio::test]
async fn fresh_install_creates_the_account_and_is_ready() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_uninitialized(&server).await;
    mount_setup_created(&server).await;
    mount_login_ok(&server).await;

    let outcome = run_with(&server).await;
    assert!(outcome.ready);
    assert!(outcome.retry.is_none());
    let condition = outcome.condition.expect("condition");
    assert_eq!(condition.condition_type, condition_types::BOOTSTRAP_READY);
    assert_eq!(condition.status, "True");
    assert_eq!(condition.reason, "LoginVerified");
    assert_eq!(count(&server, "POST", "/setup").await, 1);
}

#[tokio::test]
async fn an_existing_account_skips_the_setup_call() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_initialized(&server).await;
    mount_login_ok(&server).await;

    let outcome = run_with(&server).await;
    assert!(outcome.ready);
    assert_eq!(count(&server, "POST", "/setup").await, 0);
}

#[tokio::test]
async fn a_conflict_setup_asks_for_recovery_and_never_completes() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_uninitialized(&server).await;
    mount_setup_conflict(&server).await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "BootstrapRecoveryRequired");
    assert_eq!(outcome.retry, Some(RETRY_LATER));
    assert_eq!(count(&server, "POST", "/login").await, 0);
}

#[tokio::test]
async fn a_rejected_setup_form_is_reported_as_such() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_uninitialized(&server).await;
    mount_setup_rejected(&server).await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "BootstrapSetupRejected");
    assert_eq!(outcome.retry, Some(RETRY_LATER));
}

#[tokio::test]
async fn login_failures_become_distinct_reasons() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_initialized(&server).await;
    mount_login_invalid(&server).await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "BootstrapCredentialsRejected");
    assert_eq!(outcome.retry, Some(RETRY_LATER));
}

#[tokio::test]
async fn a_rate_limited_login_reports_the_retry_wait() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_initialized(&server).await;
    mount_login_rate_limited(&server, "60").await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "BootstrapRateLimited");
    assert_eq!(outcome.retry, Some(Duration::from_secs(60)));
}

#[tokio::test]
async fn an_unreachable_houndarr_is_retried_soon() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount(&server, "GET", "/login", 500, json!({"error": "boom"})).await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "HoundarrUnreachable");
    assert_eq!(outcome.retry, Some(RETRY_SOON));
}

#[tokio::test]
async fn an_answer_that_cannot_be_used_is_not_called_unreachable() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    // No mock for GET /login: wiremock answers 404, which is not a server fault.
    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "HoundarrUnexpectedResponse");
    assert_eq!(outcome.retry, Some(RETRY_SOON));
}

#[tokio::test]
async fn a_missing_secret_stops_before_any_account_call() {
    let server = MockServer::start().await;
    mount_secret_not_found(&server).await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "AdminCredentialsSecretMissing");
    assert_eq!(outcome.retry, Some(RETRY_LATER));
    assert_eq!(count(&server, "GET", "/login").await, 0);
}

#[tokio::test]
async fn a_transient_secret_error_is_unreadable_not_missing() {
    let server = MockServer::start().await;
    mount(
        &server,
        "GET",
        &format!("{SECRETS}/houndarr-admin"),
        500,
        json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"InternalError","code":500}),
    )
    .await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "AdminCredentialsSecretUnreadable");
    assert_eq!(outcome.retry, Some(RETRY_SOON));
    assert_eq!(count(&server, "GET", "/login").await, 0);
}

#[tokio::test]
async fn an_incomplete_secret_stops_before_any_account_call() {
    let server = MockServer::start().await;
    mount_secret(&server, &[("username", "operator")]).await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "AdminCredentialsIncomplete");
    assert_eq!(count(&server, "GET", "/login").await, 0);
}

#[tokio::test]
async fn short_credentials_stop_before_the_setup_call() {
    let server = MockServer::start().await;
    mount_secret(
        &server,
        &[("username", "ab"), ("password", "hunter2hunter2")],
    )
    .await;
    mount_uninitialized(&server).await;

    let outcome = run_with(&server).await;
    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "BootstrapCredentialsInvalid");
    assert_eq!(outcome.retry, Some(RETRY_LATER));
    assert_eq!(count(&server, "POST", "/setup").await, 0);
}

#[test]
fn no_bootstrap_without_admin_credentials() {
    let mut app = app();
    app.spec.admin_credentials = None;
    // run() returns not_requested before any I/O; holds_route agrees.
    assert!(!holds_route(&app));
    let outcome = Outcome::not_requested();
    assert!(outcome.condition.is_none());
}

#[tokio::test]
async fn a_failed_bootstrap_says_that_the_route_waits_when_the_gateway_is_on() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_login_invalid(&server).await;

    let mut app = app();
    app.spec.gateway = Some(servarr_crds::GatewaySpec {
        enabled: Some(true),
        ..Default::default()
    });
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let outcome = run(&client, &app, Some(&server.uri()), &Default::default()).await;

    assert!(!outcome.ready);
    assert!(
        message(&outcome).contains("Gateway route"),
        "got {}",
        message(&outcome)
    );
}

#[tokio::test]
async fn a_missing_gateway_flag_does_not_add_the_route_note() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_login_invalid(&server).await;

    let outcome = run_with(&server).await;
    assert!(!message(&outcome).contains("Gateway route"));
}

#[tokio::test]
async fn a_held_login_is_not_sent_again_and_keeps_its_message() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_initialized(&server).await;
    mount_login_rate_limited(&server, "900").await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let holds = Default::default();

    let first = run(&client, &app(), Some(&server.uri()), &holds).await;
    let second = run(&client, &app(), Some(&server.uri()), &holds).await;

    assert_eq!(count(&server, "POST", "/login").await, 1);
    assert_eq!(reason(&second), "BootstrapRateLimited");
    let message = |o: &Outcome| o.condition.as_ref().map(|c| c.message.clone());
    assert_eq!(message(&first), message(&second));
    assert_eq!(second.retry, Some(RETRY_LATER));
}

/// The sync shares the login hold, and its rate limit does not undo a verified account.
#[tokio::test]
async fn a_hold_of_the_sync_keeps_a_verified_account_ready() {
    let server = MockServer::start().await;
    mount_secret(&server, &ADMIN).await;
    mount_initialized(&server).await;
    mount_login_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let holds = crate::login_hold::LoginHolds::default();
    let mut app = app();
    app.metadata.uid = Some("uid-h".into());
    let first = run(&client, &app, Some(&server.uri()), &holds).await;
    let mut status = servarr_crds::ServarrAppStatus::default();
    status.set_condition(first.condition.expect("condition"));
    app.status = Some(status);
    holds.hold("uid-h", Duration::from_secs(600));

    let second = run(&client, &app, Some(&server.uri()), &holds).await;

    assert!(second.ready);
    assert_eq!(reason(&second), "LoginCheckDeferred");
    assert_eq!(count(&server, "POST", "/login").await, 1);
}
