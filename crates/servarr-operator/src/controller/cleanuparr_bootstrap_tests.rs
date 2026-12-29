use super::*;
use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
use serde_json::{Value, json};
use servarr_crds::{AdminCredentialsSpec, ServarrAppSpec};
use std::collections::BTreeMap;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SECRETS: &str = "/api/v1/namespaces/media/secrets";
const STATUS: &str = "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps/cleanuparr/status";
const GOOD_KEY: &str = "cleanuparr-real-key";

fn app() -> ServarrApp {
    let mut app = ServarrApp::new(
        "cleanuparr",
        ServarrAppSpec {
            app: AppType::Cleanuparr,
            api_key_secret: Some("cleanuparr-key".into()),
            admin_credentials: Some(AdminCredentialsSpec {
                secret_name: "cleanuparr-admin".into(),
            }),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-cleanuparr".into());
    app
}

fn secret_json(name: &str, data: &[(&str, &str)], owned: bool) -> Value {
    let owner = OwnerReference {
        api_version: "servarr.dev/v1alpha1".into(),
        kind: "ServarrApp".into(),
        name: "cleanuparr".into(),
        uid: "uid-cleanuparr".into(),
        ..Default::default()
    };
    let secret = Secret {
        metadata: ObjectMeta {
            name: Some(name.into()),
            namespace: Some("media".into()),
            resource_version: Some("7".into()),
            owner_references: owned.then(|| vec![owner]),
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

async fn mount_not_found(server: &MockServer, route: &str) {
    let body = json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404});
    mount(server, "GET", route, 404, body).await;
}

/// The admin Secret and the status patch exist in every case.
async fn mount_common(server: &MockServer, admin: &[(&str, &str)]) {
    let admin_path = format!("{SECRETS}/cleanuparr-admin");
    mount(
        server,
        "GET",
        &admin_path,
        200,
        secret_json("cleanuparr-admin", admin, false),
    )
    .await;
    mount(
        server,
        "PATCH",
        STATUS,
        200,
        serde_json::to_value(app()).expect("app json"),
    )
    .await;
}

const ADMIN: [(&str, &str); 2] = [("username", "operator"), ("password", "hunter2hunter2")];

/// Cleanuparr accepts `GOOD_KEY` and rejects every other key.
async fn mount_key_check(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/api/configuration/sonarr"))
        .and(header("X-Api-Key", GOOD_KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"instances": []})))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/configuration/sonarr"))
        .respond_with(ResponseTemplate::new(401))
        .mount(server)
        .await;
}

async fn mount_status(server: &MockServer, completed: bool) {
    mount(
        server,
        "GET",
        "/api/auth/status",
        200,
        json!({"setupCompleted": completed}),
    )
    .await;
}

async fn mount_login_and_key(server: &MockServer) {
    let tokens = json!({"requiresTwoFactor": false, "tokens": {"accessToken": "tok", "refreshToken": "r", "expiresIn": 900}});
    mount(server, "POST", "/api/auth/login", 200, tokens).await;
    Mock::given(method("GET"))
        .and(path("/api/account/api-key"))
        .and(header("Authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"apiKey": GOOD_KEY})))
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

#[tokio::test]
async fn fresh_install_creates_account_stores_key_and_is_ready() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;
    mount(
        &server,
        "POST",
        "/api/auth/setup/account",
        201,
        json!({"userId": "u"}),
    )
    .await;
    mount(&server, "POST", "/api/auth/setup/complete", 200, json!({})).await;
    mount_login_and_key(&server).await;
    mount(
        &server,
        "POST",
        SECRETS,
        201,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], true),
    )
    .await;

    let outcome = run_with(&server).await;

    assert!(outcome.ready, "{:?}", outcome.condition);
    assert_eq!(
        outcome.condition.as_ref().expect("condition").status,
        "True"
    );
    assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 1);
    assert_eq!(count(&server, "POST", "/api/auth/setup/complete").await, 1);
    let created = server
        .received_requests()
        .await
        .expect("requests")
        .into_iter()
        .find(|r| r.method.as_str() == "POST" && r.url.path() == SECRETS)
        .expect("secret create");
    let body: Value = serde_json::from_slice(&created.body).expect("json");
    assert_eq!(body["stringData"]["api-key"], GOOD_KEY);
    assert_eq!(
        body["metadata"]["ownerReferences"][0]["uid"],
        "uid-cleanuparr"
    );
}

#[tokio::test]
async fn existing_valid_key_makes_no_account_call() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    let key_path = format!("{SECRETS}/cleanuparr-key");
    mount(
        &server,
        "GET",
        &key_path,
        200,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], false),
    )
    .await;
    mount_key_check(&server).await;

    let outcome = run_with(&server).await;

    assert!(outcome.ready);
    assert_eq!(count(&server, "GET", "/api/auth/status").await, 0);
    assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 0);
}

#[tokio::test]
async fn replay_after_success_changes_nothing() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    let key_path = format!("{SECRETS}/cleanuparr-key");
    mount(
        &server,
        "GET",
        &key_path,
        200,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], true),
    )
    .await;
    mount_key_check(&server).await;

    for _ in 0..2 {
        assert!(run_with(&server).await.ready);
    }
    assert_eq!(count(&server, "PATCH", &key_path).await, 0);
    assert_eq!(count(&server, "POST", SECRETS).await, 0);
}

#[tokio::test]
async fn wrong_key_in_a_user_owned_secret_is_a_mismatch_and_is_never_overwritten() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    let key_path = format!("{SECRETS}/cleanuparr-key");
    mount(
        &server,
        "GET",
        &key_path,
        200,
        secret_json("cleanuparr-key", &[("api-key", "stale")], false),
    )
    .await;
    mount_key_check(&server).await;

    let outcome = run_with(&server).await;

    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "ApiKeyMismatch");
    assert_eq!(count(&server, "GET", "/api/auth/status").await, 0);
    assert_eq!(count(&server, "PATCH", &key_path).await, 0);
}

#[tokio::test]
async fn wrong_key_in_an_operator_owned_secret_is_replaced_with_a_resource_version() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    let key_path = format!("{SECRETS}/cleanuparr-key");
    mount(
        &server,
        "GET",
        &key_path,
        200,
        secret_json("cleanuparr-key", &[("api-key", "random")], true),
    )
    .await;
    mount(
        &server,
        "PATCH",
        &key_path,
        200,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], true),
    )
    .await;
    mount_key_check(&server).await;
    mount_status(&server, true).await;
    mount_login_and_key(&server).await;

    let outcome = run_with(&server).await;

    assert!(outcome.ready, "{:?}", outcome.condition);
    let patch = server
        .received_requests()
        .await
        .expect("requests")
        .into_iter()
        .find(|r| r.method.as_str() == "PATCH" && r.url.path() == key_path)
        .expect("patch");
    let body: Value = serde_json::from_slice(&patch.body).expect("json");
    assert_eq!(body["metadata"]["resourceVersion"], "7");
    assert_eq!(body["stringData"]["api-key"], GOOD_KEY);
    assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 0);
}

#[tokio::test]
async fn crash_after_completion_logs_in_and_stores_the_key() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, true).await;
    mount_login_and_key(&server).await;
    mount(
        &server,
        "POST",
        SECRETS,
        201,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], true),
    )
    .await;

    let outcome = run_with(&server).await;

    assert!(outcome.ready);
    assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 0);
    assert_eq!(count(&server, "POST", "/api/auth/setup/complete").await, 0);
}

#[tokio::test]
async fn conflict_with_open_setup_asks_for_recovery_and_never_completes() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;
    mount(&server, "POST", "/api/auth/setup/account", 409, json!({})).await;

    let outcome = run_with(&server).await;

    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "BootstrapRecoveryRequired");
    assert_eq!(count(&server, "POST", "/api/auth/setup/complete").await, 0);
}

#[tokio::test]
async fn failed_create_with_completed_setup_continues_with_login() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    // The first status read says open, the next says complete.
    Mock::given(method("GET"))
        .and(path("/api/auth/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"setupCompleted": false})))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    mount_status(&server, true).await;
    mount(&server, "POST", "/api/auth/setup/account", 500, json!({})).await;
    mount_login_and_key(&server).await;
    mount(
        &server,
        "POST",
        SECRETS,
        201,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], true),
    )
    .await;

    let outcome = run_with(&server).await;

    assert!(outcome.ready, "{:?}", outcome.condition);
    assert_eq!(count(&server, "POST", "/api/auth/setup/complete").await, 0);
}

#[tokio::test]
async fn login_failures_become_distinct_reasons() {
    let cases = [
        (401, json!({}), "BootstrapCredentialsRejected"),
        (403, json!({}), "BootstrapOidcOnly"),
        (
            200,
            json!({"requiresTwoFactor": true, "loginToken": "t"}),
            "BootstrapMfaRequired",
        ),
        (429, json!({}), "BootstrapRateLimited"),
    ];
    for (status, body, expected) in cases {
        let server = MockServer::start().await;
        mount_common(&server, &ADMIN).await;
        mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
        mount_key_check(&server).await;
        mount_status(&server, true).await;
        mount(&server, "POST", "/api/auth/login", status, body).await;
        let outcome = run_with(&server).await;
        assert!(!outcome.ready);
        assert_eq!(reason(&outcome), expected, "status {status}");
        assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 0);
    }
}

#[tokio::test]
async fn oidc_exclusive_mode_is_reported_before_login() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount(
        &server,
        "GET",
        "/api/auth/status",
        200,
        json!({"setupCompleted": true, "oidcExclusiveMode": true}),
    )
    .await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "BootstrapOidcOnly");
    assert_eq!(count(&server, "POST", "/api/auth/login").await, 0);
}

#[tokio::test]
async fn a_missing_admin_password_stops_before_any_account_call() {
    let server = MockServer::start().await;
    mount_common(&server, &[("username", "operator")]).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "AdminCredentialsIncomplete");
    assert_eq!(count(&server, "GET", "/api/auth/status").await, 0);
}

#[tokio::test]
async fn short_credentials_stop_before_the_create_call() {
    let server = MockServer::start().await;
    mount_common(&server, &[("username", "operator"), ("password", "short")]).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "BootstrapCredentialsInvalid");
    assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 0);
    let message = &outcome.condition.expect("condition").message;
    assert!(!message.contains("short"));
}

#[tokio::test]
async fn a_forbidden_key_write_leaves_the_account_and_retries_the_storage_only() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, true).await;
    mount_login_and_key(&server).await;
    let forbidden = json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403});
    mount(&server, "POST", SECRETS, 403, forbidden).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "ApiKeySecretWriteFailed");
    assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 0);
    assert!(outcome.retry.is_some());
}

#[tokio::test]
async fn a_create_conflict_on_the_secret_is_reported_as_a_collision() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, true).await;
    mount_login_and_key(&server).await;
    let conflict = json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"AlreadyExists","code":409});
    mount(&server, "POST", SECRETS, 409, conflict).await;

    let outcome = run_with(&server).await;

    assert!(!outcome.ready);
    assert_eq!(reason(&outcome), "ApiKeySecretConflict");
}

#[tokio::test]
async fn an_unreachable_cleanuparr_is_retried_soon() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    let key_path = format!("{SECRETS}/cleanuparr-key");
    mount(
        &server,
        "GET",
        &key_path,
        200,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], false),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/api/configuration/sonarr"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "CleanuparrUnreachable");
    assert_eq!(outcome.retry, Some(RETRY_SOON));
}

#[tokio::test]
async fn no_bootstrap_without_admin_credentials() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let mut plain = app();
    plain.spec.admin_credentials = None;

    let outcome = run(&client, &plain, Some(&server.uri()), &Default::default()).await;

    assert!(outcome.condition.is_none());
    assert!(!outcome.blocks_sync());
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[test]
fn the_route_waits_until_the_bootstrap_condition_is_true() {
    let mut waiting = app();
    assert!(holds_route(&waiting));
    let mut status = servarr_crds::ServarrAppStatus::default();
    status.set_condition(Condition::fail(
        condition_types::BOOTSTRAP_READY,
        "X",
        TenantSafeMessage::new("x"),
        "now",
    ));
    waiting.status = Some(status.clone());
    assert!(holds_route(&waiting));
    status.set_condition(Condition::ok(
        condition_types::BOOTSTRAP_READY,
        "X",
        TenantSafeMessage::new("x"),
        "now",
    ));
    waiting.status = Some(status);
    assert!(!holds_route(&waiting));
}

#[test]
fn the_route_is_never_held_without_admin_credentials_or_for_another_app() {
    let mut plain = app();
    plain.spec.admin_credentials = None;
    assert!(!holds_route(&plain));
    let mut other = app();
    other.spec.app = AppType::Sonarr;
    assert!(!holds_route(&other));
}

#[tokio::test]
async fn a_refused_create_is_reported_as_such_and_does_not_ask_for_recovery() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;
    mount(&server, "POST", "/api/auth/setup/account", 400, json!({})).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "BootstrapCreateRejected");
    assert_eq!(count(&server, "POST", "/api/auth/setup/complete").await, 0);
    assert_eq!(
        count(&server, "GET", "/api/auth/status").await,
        1,
        "no second read"
    );
}

async fn run_app(server: &MockServer, app: &ServarrApp) -> Outcome {
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    run(&client, app, Some(&server.uri()), &Default::default()).await
}

#[tokio::test]
async fn an_account_that_this_operator_made_and_did_not_close_is_closed_on_the_next_pass() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;
    mount(&server, "POST", "/api/auth/setup/account", 409, json!({})).await;
    mount(&server, "POST", "/api/auth/setup/complete", 200, json!({})).await;
    mount_login_and_key(&server).await;
    mount(
        &server,
        "POST",
        SECRETS,
        201,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], true),
    )
    .await;
    let mut previous = app();
    let mut status = servarr_crds::ServarrAppStatus::default();
    status.set_condition(Condition::fail(
        condition_types::BOOTSTRAP_READY,
        "BootstrapCompleteFailed",
        TenantSafeMessage::new("x"),
        "now",
    ));
    previous.status = Some(status);

    let outcome = run_app(&server, &previous).await;

    assert!(outcome.ready, "{:?}", outcome.condition);
    assert_eq!(count(&server, "POST", "/api/auth/setup/complete").await, 1);
}

#[tokio::test]
async fn a_later_failed_pass_does_not_lose_the_record_of_the_made_account() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;
    mount(&server, "POST", "/api/auth/setup/account", 409, json!({})).await;
    mount(&server, "POST", "/api/auth/setup/complete", 200, json!({})).await;
    mount_login_and_key(&server).await;
    mount(
        &server,
        "POST",
        SECRETS,
        201,
        secret_json("cleanuparr-key", &[("api-key", GOOD_KEY)], true),
    )
    .await;
    let mut previous = app();
    let mut status = servarr_crds::ServarrAppStatus::default();
    status.set_condition(Condition::ok(
        condition_types::ADMIN_ACCOUNT_CREATED,
        "SetupOpen",
        TenantSafeMessage::new("x"),
        "now",
    ));
    status.set_condition(Condition::fail(
        condition_types::BOOTSTRAP_READY,
        "Unreachable",
        TenantSafeMessage::new("x"),
        "now",
    ));
    previous.status = Some(status);

    let outcome = run_app(&server, &previous).await;

    assert!(outcome.ready, "{:?}", outcome.condition);
    assert_eq!(count(&server, "POST", "/api/auth/setup/complete").await, 1);
}

#[tokio::test]
async fn the_account_is_not_made_when_the_step_cannot_be_recorded() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    let forbidden = json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403});
    server.reset().await;
    mount(
        &server,
        "GET",
        &format!("{SECRETS}/cleanuparr-admin"),
        200,
        secret_json("cleanuparr-admin", &ADMIN, false),
    )
    .await;
    mount(&server, "PATCH", STATUS, 403, forbidden).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "BootstrapStatusWriteFailed");
    assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 0);
}

#[tokio::test]
async fn an_answer_that_cannot_be_used_is_not_called_unreachable() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount(&server, "GET", "/api/auth/status", 404, json!({})).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "CleanuparrUnexpectedResponse");
}

#[tokio::test]
async fn a_stored_key_with_bad_bytes_is_a_rejected_key_not_a_missing_one() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    let key_path = format!("{SECRETS}/cleanuparr-key");
    mount(
        &server,
        "GET",
        &key_path,
        200,
        secret_json("cleanuparr-key", &[("api-key", "bad\nkey")], false),
    )
    .await;
    mount_key_check(&server).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "ApiKeyMismatch");
}

#[tokio::test]
async fn a_failed_bootstrap_says_that_the_route_waits_when_the_gateway_is_on() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    let key_path = format!("{SECRETS}/cleanuparr-key");
    mount(
        &server,
        "GET",
        &key_path,
        200,
        secret_json("cleanuparr-key", &[("api-key", "stale")], false),
    )
    .await;
    mount_key_check(&server).await;
    let mut gated = app();
    gated.spec.gateway = Some(servarr_crds::GatewaySpec {
        enabled: Some(true),
        ..Default::default()
    });

    let outcome = run_app(&server, &gated).await;

    let message = outcome.condition.expect("condition").message;
    assert!(message.contains("Gateway route"), "{message}");
}

fn blocked() -> Outcome {
    Outcome {
        condition: Some(Condition::fail(
            condition_types::BOOTSTRAP_READY,
            "X",
            TenantSafeMessage::new("x"),
            "now",
        )),
        ready: false,
        retry: None,
    }
}

fn with_sync(enabled: bool) -> ServarrApp {
    let mut synced = app();
    synced.spec.cleanuparr_sync = Some(servarr_crds::CleanuparrSyncSpec {
        auto_remove: None,
        enabled,
        ..Default::default()
    });
    synced
}

#[test]
fn the_sync_waits_only_for_an_enabled_sync_of_a_cleanuparr_app_with_an_open_bootstrap() {
    let wait = sync_wait_condition(&with_sync(true), &blocked()).expect("waits");
    assert_eq!(wait.condition_type, condition_types::CLEANUPARR_SYNC_READY);
    assert_eq!(wait.reason, "WaitingForBootstrap");
    assert_eq!(wait.status, "False");

    assert!(
        sync_wait_condition(&with_sync(false), &blocked()).is_none(),
        "sync off"
    );
    assert!(
        sync_wait_condition(&app(), &blocked()).is_none(),
        "no sync spec"
    );
    let ready = Outcome {
        condition: None,
        ready: true,
        retry: None,
    };
    assert!(
        sync_wait_condition(&with_sync(true), &ready).is_none(),
        "key works"
    );
    assert!(
        sync_wait_condition(&with_sync(true), &Outcome::not_requested()).is_none(),
        "no bootstrap"
    );
    let mut other = with_sync(true);
    other.spec.app = AppType::Sonarr;
    assert!(
        sync_wait_condition(&other, &blocked()).is_none(),
        "another app"
    );
}

async fn connect_error() -> ApiError {
    // Port 1 accepts no connection, so the request fails before it is sent.
    let error = CleanuparrBootstrap::new("http://127.0.0.1:1")
        .expect("client")
        .create_account("operator", "hunter2hunter2")
        .await
        .expect_err("no listener");
    assert!(matches!(&error, ApiError::Request(e) if e.is_connect()));
    error
}

#[tokio::test]
async fn each_answer_to_the_create_request_gets_its_own_class() {
    assert!(matches!(
        classify_create(Ok(CreateOutcome::Created)),
        CreateAnswer::Made
    ));
    assert!(matches!(
        classify_create(Ok(CreateOutcome::Conflict)),
        CreateAnswer::Exists
    ));
    let limited = ApiError::RateLimited { retry_after: None };
    assert!(matches!(
        classify_create(Err(limited)),
        CreateAnswer::Limited(None)
    ));
    for status in [400, 403, 428, 430, 499] {
        let answer = classify_create(Err(ApiError::ApiResponse {
            status,
            body: String::new(),
        }));
        assert!(matches!(answer, CreateAnswer::Refused), "{status}");
    }
    for status in [500, 502, 503] {
        let answer = classify_create(Err(ApiError::ApiResponse {
            status,
            body: String::new(),
        }));
        assert!(matches!(answer, CreateAnswer::Unknown(_)), "{status}");
    }
    assert!(matches!(
        classify_create(Err(connect_error().await)),
        CreateAnswer::NotSent(_)
    ));
}

#[tokio::test]
async fn a_request_that_failed_after_the_connect_is_not_a_not_sent_answer() {
    // The listener accepts the connection and drops it, so the request may have been received.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        loop {
            drop(listener.accept().await);
        }
    });
    let error = CleanuparrBootstrap::new(&url)
        .expect("client")
        .create_account("operator", "hunter2hunter2")
        .await
        .expect_err("dropped");
    assert!(matches!(&error, ApiError::Request(e) if !e.is_connect()));
    assert!(matches!(
        classify_create(Err(error)),
        CreateAnswer::Unknown(_)
    ));
}

#[tokio::test]
async fn a_held_cleanuparr_login_is_not_sent_again() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, true).await;
    mount(&server, "POST", "/api/auth/login", 429, json!({})).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let holds = Default::default();

    run(&client, &app(), Some(&server.uri()), &holds).await;
    let second = run(&client, &app(), Some(&server.uri()), &holds).await;

    assert_eq!(count(&server, "POST", "/api/auth/login").await, 1);
    assert_eq!(reason(&second), "BootstrapRateLimited");
}

#[tokio::test]
async fn a_rate_limited_key_read_holds_the_login() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, true).await;
    let tokens = json!({"requiresTwoFactor": false, "tokens": {"accessToken": "tok", "refreshToken": "r", "expiresIn": 900}});
    mount(&server, "POST", "/api/auth/login", 200, tokens).await;
    mount(&server, "GET", "/api/account/api-key", 429, json!({})).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "BootstrapRateLimited");
}

/// A limited account request waits as long as the server asks, sends one request, and keeps
/// the record of an account that the operator made.
#[tokio::test]
async fn a_rate_limited_create_holds_the_next_request_and_keeps_the_record() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;
    Mock::given(method("POST"))
        .and(path("/api/auth/setup/account"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "900"))
        .expect(1)
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let mut app = app();
    let mut status = servarr_crds::ServarrAppStatus::default();
    status.set_condition(Condition::ok(
        condition_types::ADMIN_ACCOUNT_CREATED,
        "SetupOpen",
        TenantSafeMessage::new("made"),
        "t",
    ));
    app.status = Some(status);
    let holds = crate::login_hold::LoginHolds::default();

    for _ in 0..2 {
        let outcome = run(&client, &app, Some(&server.uri()), &holds).await;
        assert_eq!(reason(&outcome), "BootstrapCreateRateLimited");
        let record =
            crate::controller::admin_account::created_condition(&app, &outcome.condition, "t");
        assert!(record.is_some(), "the record must stay");
    }
    let uid = app.metadata.uid.as_deref().expect("uid");
    let held = holds.held(uid).expect("held").remaining();
    assert!(held > std::time::Duration::from_secs(880), "{held:?}");
    assert!(held <= std::time::Duration::from_secs(900), "{held:?}");
}

#[tokio::test]
async fn a_rate_limited_setup_close_is_not_repeated_at_once() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, false).await;
    mount(&server, "POST", "/api/auth/setup/account", 201, json!({})).await;
    mount(&server, "POST", "/api/auth/setup/complete", 429, json!({})).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let holds = crate::login_hold::LoginHolds::default();

    let mut app = app();
    let first = run(&client, &app, Some(&server.uri()), &holds).await;
    let mut status = servarr_crds::ServarrAppStatus::default();
    status.set_condition(first.condition.clone().expect("condition"));
    app.status = Some(status);
    let second = run(&client, &app, Some(&server.uri()), &holds).await;

    assert_eq!(reason(&first), "BootstrapCompleteFailed");
    assert_eq!(reason(&second), "BootstrapCompleteFailed");
    let message = second.condition.expect("condition").message;
    assert!(message.contains("did not close the setup"), "{message}");
    assert_eq!(count(&server, "POST", "/api/auth/setup/account").await, 1);
    assert_eq!(count(&server, "POST", "/api/auth/setup/complete").await, 1);
}

#[tokio::test]
async fn a_failed_key_read_is_reported_and_holds_no_login() {
    let server = MockServer::start().await;
    mount_common(&server, &ADMIN).await;
    mount_not_found(&server, &format!("{SECRETS}/cleanuparr-key")).await;
    mount_key_check(&server).await;
    mount_status(&server, true).await;
    let tokens = json!({"requiresTwoFactor": false, "tokens": {"accessToken": "tok", "refreshToken": "r", "expiresIn": 900}});
    mount(&server, "POST", "/api/auth/login", 200, tokens).await;
    mount(&server, "GET", "/api/account/api-key", 500, json!({})).await;

    let outcome = run_with(&server).await;

    assert_eq!(reason(&outcome), "BootstrapKeyUnavailable");
}
