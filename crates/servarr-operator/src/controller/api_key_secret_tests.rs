use super::*;
use k8s_openapi::ByteString;
use serde_json::{Value, json};
use servarr_crds::{AdminCredentialsSpec, ServarrAppSpec};
use std::collections::BTreeMap;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SECRETS: &str = "/api/v1/namespaces/media/secrets";

fn app(kind: AppType, key_secret: Option<&str>, admin: bool) -> ServarrApp {
    let mut app = ServarrApp::new(
        "app",
        ServarrAppSpec {
            app: kind,
            api_key_secret: key_secret.map(str::to_owned),
            admin_credentials: admin.then(|| AdminCredentialsSpec {
                secret_name: "admin".into(),
            }),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-app".into());
    app
}

fn not_found() -> Value {
    json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404})
}

fn existing(name: &str) -> Value {
    let secret = Secret {
        metadata: kube::api::ObjectMeta {
            name: Some(name.into()),
            ..Default::default()
        },
        data: Some(BTreeMap::from([(
            "api-key".to_string(),
            ByteString(b"k".to_vec()),
        )])),
        ..Default::default()
    };
    serde_json::to_value(secret).expect("secret json")
}

async fn mount_get(server: &MockServer, name: &str, status: u16, body: Value) {
    Mock::given(method("GET"))
        .and(path(format!("{SECRETS}/{name}")))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

async fn mount_create(server: &MockServer, status: u16) {
    Mock::given(method("POST"))
        .and(path(SECRETS))
        .respond_with(ResponseTemplate::new(status).set_body_json(existing("made")))
        .mount(server)
        .await;
}

async fn run_for(server: &MockServer, app: &ServarrApp) -> Result<(), Error> {
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    ensure_api_key_secret(&client, app).await
}

async fn created(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path() == SECRETS)
        .map(|r| serde_json::from_slice(&r.body).expect("json"))
        .collect()
}

#[tokio::test]
async fn a_cleanuparr_app_with_admin_credentials_makes_no_key() {
    let server = MockServer::start().await;
    run_for(&server, &app(AppType::Cleanuparr, Some("key"), true))
        .await
        .expect("ok");
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn a_cleanuparr_app_without_admin_credentials_still_gets_a_key() {
    let server = MockServer::start().await;
    mount_get(&server, "key", 404, not_found()).await;
    mount_create(&server, 201).await;

    run_for(&server, &app(AppType::Cleanuparr, Some("key"), false))
        .await
        .expect("ok");

    assert_eq!(created(&server).await.len(), 1);
}

#[tokio::test]
async fn an_app_with_no_key_secret_makes_nothing() {
    let server = MockServer::start().await;
    run_for(&server, &app(AppType::Sonarr, None, false))
        .await
        .expect("ok");
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn an_existing_secret_is_never_replaced() {
    let server = MockServer::start().await;
    mount_get(&server, "key", 200, existing("key")).await;

    run_for(&server, &app(AppType::Sonarr, Some("key"), false))
        .await
        .expect("ok");

    assert!(created(&server).await.is_empty());
}

#[tokio::test]
async fn a_missing_secret_is_made_with_a_32_character_key_and_the_app_as_owner() {
    let server = MockServer::start().await;
    mount_get(&server, "key", 404, not_found()).await;
    mount_create(&server, 201).await;

    run_for(&server, &app(AppType::Sonarr, Some("key"), false))
        .await
        .expect("ok");

    let bodies = created(&server).await;
    assert_eq!(bodies.len(), 1);
    let key = bodies[0]["stringData"]["api-key"].as_str().expect("key");
    assert_eq!(key.len(), 32);
    assert!(key.chars().all(|c| c.is_ascii_alphanumeric()));
    assert_eq!(
        bodies[0]["metadata"]["ownerReferences"][0]["uid"],
        "uid-app"
    );
}

#[tokio::test]
async fn bazarr_gets_the_derived_secret_name_whatever_the_spec_says() {
    let server = MockServer::start().await;
    mount_get(&server, "app-api-key", 404, not_found()).await;
    mount_create(&server, 201).await;

    run_for(&server, &app(AppType::Bazarr, None, false))
        .await
        .expect("ok");

    let bodies = created(&server).await;
    assert_eq!(bodies[0]["metadata"]["name"], "app-api-key");
}

#[tokio::test]
async fn a_failed_read_or_a_failed_create_is_an_error() {
    let server = MockServer::start().await;
    mount_get(&server, "unreadable", 500, json!({})).await;
    assert!(
        run_for(&server, &app(AppType::Sonarr, Some("unreadable"), false))
            .await
            .is_err()
    );

    mount_get(&server, "key", 404, not_found()).await;
    mount_create(&server, 403).await;
    assert!(
        run_for(&server, &app(AppType::Sonarr, Some("key"), false))
            .await
            .is_err()
    );
}
