use super::*;
use proptest::prelude::*;
use serde_json::{Value, json};
use servarr_crds::ServarrAppSpec;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const APPS: &str = "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps";
const MAPS: &str = "/api/v1/namespaces/media/configmaps";
const MAP: &str = "/api/v1/namespaces/media/configmaps/cleanuparr-download-clients";
const CLIENTS: &str = "/api/configuration/download_client";

fn app(name: &str, app_type: AppType) -> ServarrApp {
    let mut app = ServarrApp::new(
        name,
        ServarrAppSpec {
            app: app_type,
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some(format!("uid-{name}"));
    app
}

fn record(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "typeName": "Transmission",
        "enabled": false,
        "httpAuthPassword": "mask",
        "host": "http://transmission.media.svc:9091/",
        "externalUrl": "https://tx.example.com/",
    })
}

async fn mount(server: &MockServer, verb: &str, route: &str, status: u16, body: Value) {
    Mock::given(method(verb))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

/// Mount the cluster side: one Transmission app and the saved id map.
async fn mount_cluster(server: &MockServer, ids: Value) {
    let apps = vec![app("transmission", AppType::Transmission)];
    mount(
        server,
        "GET",
        APPS,
        200,
        json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": apps }),
    )
    .await;
    let maps = if ids.is_null() {
        json!([])
    } else {
        json!([{
            "metadata": {
                "name": "cleanuparr-download-clients",
                "ownerReferences": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "name": "cleanuparr",
                    "uid": "uid-cleanuparr",
                }],
            },
            "data": ids,
        }])
    };
    mount(
        server,
        "GET",
        MAPS,
        200,
        json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": maps }),
    )
    .await;
    mount(
        server,
        "PATCH",
        MAP,
        200,
        json!({ "apiVersion": "v1", "kind": "ConfigMap", "metadata": {} }),
    )
    .await;
}

async fn run(server: &MockServer, refs: &[&str]) -> Result<(), TenantSafeMessage> {
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let api = CleanuparrClient::new(&server.uri(), "key").expect("client");
    let spec = CleanuparrDownloadClientsSpec {
        enabled: true,
        transmission_refs: refs.iter().map(ToString::to_string).collect(),
    };
    let cleanuparr = app("cleanuparr", AppType::Cleanuparr);
    sync_download_clients(&client, &cleanuparr, &spec, &api).await
}

async fn requests_to(server: &MockServer, verb: &str, route: &str) -> Vec<Value> {
    server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .filter(|r| r.method.as_str() == verb && r.url.path() == route)
        .map(|r| serde_json::from_slice(&r.body).unwrap_or(Value::Null))
        .collect()
}

#[tokio::test]
async fn creates_tests_and_remembers_a_new_client() {
    let server = MockServer::start().await;
    mount_cluster(&server, Value::Null).await;
    mount(&server, "GET", CLIENTS, 200, json!({ "clients": [] })).await;
    mount(
        &server,
        "POST",
        CLIENTS,
        201,
        record("id-1", "transmission"),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(format!("{CLIENTS}/test")))
        .and(body_partial_json(json!({
            "clientId": "id-1",
            "typeName": "Transmission",
            "urlBase": "transmission",
            "host": "http://transmission.media.svc:9091",
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;

    run(&server, &[]).await.expect("sync");

    let saved = requests_to(&server, "PATCH", MAP).await;
    assert_eq!(saved[0]["data"]["transmission"], "id-1");
}

#[tokio::test]
async fn updates_a_managed_client_and_keeps_the_unmanaged_fields() {
    let server = MockServer::start().await;
    mount_cluster(&server, json!({ "transmission": "id-1" })).await;
    mount(
        &server,
        "GET",
        CLIENTS,
        200,
        json!({ "clients": [record("id-1", "renamed-by-user")] }),
    )
    .await;
    mount(&server, "PUT", &format!("{CLIENTS}/id-1"), 200, json!({})).await;
    mount(&server, "POST", &format!("{CLIENTS}/test"), 200, json!({})).await;

    run(&server, &["transmission"]).await.expect("sync");

    let puts = requests_to(&server, "PUT", &format!("{CLIENTS}/id-1")).await;
    assert_eq!(puts[0]["externalUrl"], "https://tx.example.com/");
    // The user disabled this client, and an update must not enable it again.
    assert_eq!(puts[0]["enabled"], false);
    assert_eq!(puts[0]["httpAuthPassword"], "mask");
    assert!(requests_to(&server, "POST", CLIENTS).await.is_empty());
}

#[tokio::test]
async fn leaves_a_same_name_client_that_it_did_not_create() {
    let server = MockServer::start().await;
    mount_cluster(&server, Value::Null).await;
    mount(
        &server,
        "GET",
        CLIENTS,
        200,
        json!({ "clients": [record("user-id", "transmission")] }),
    )
    .await;

    let error = run(&server, &[]).await.expect_err("conflict");

    assert!(error.as_ref().contains("did not create it"));
    assert!(requests_to(&server, "POST", CLIENTS).await.is_empty());
}

#[tokio::test]
async fn keeps_the_id_when_the_connection_test_fails() {
    let server = MockServer::start().await;
    mount_cluster(&server, Value::Null).await;
    mount(&server, "GET", CLIENTS, 200, json!({ "clients": [] })).await;
    mount(
        &server,
        "POST",
        CLIENTS,
        201,
        record("id-1", "transmission"),
    )
    .await;
    mount(
        &server,
        "POST",
        &format!("{CLIENTS}/test"),
        400,
        json!({ "detail": "secret-in-body" }),
    )
    .await;

    let error = run(&server, &[]).await.expect_err("test failure");

    assert!(error.as_ref().contains("connection test failed"));
    assert!(!error.as_ref().contains("secret-in-body"));
    let saved = requests_to(&server, "PATCH", MAP).await;
    assert_eq!(saved[0]["data"]["transmission"], "id-1");
}

#[tokio::test]
async fn adopts_the_record_that_a_failed_create_left_behind() {
    let server = MockServer::start().await;
    mount_cluster(&server, Value::Null).await;
    Mock::given(method("GET"))
        .and(path(CLIENTS))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "clients": [] })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    mount(
        &server,
        "GET",
        CLIENTS,
        200,
        json!({ "clients": [record("id-9", "transmission")] }),
    )
    .await;
    mount(&server, "POST", CLIENTS, 502, json!({})).await;
    mount(&server, "POST", &format!("{CLIENTS}/test"), 200, json!({})).await;

    run(&server, &[]).await.expect("adopted");

    let saved = requests_to(&server, "PATCH", MAP).await;
    assert_eq!(saved[0]["data"]["transmission"], "id-9");
}

#[tokio::test]
async fn reports_a_reference_to_an_app_that_does_not_exist() {
    let server = MockServer::start().await;
    mount_cluster(&server, Value::Null).await;
    mount(&server, "GET", CLIENTS, 200, json!({ "clients": [] })).await;

    let error = run(&server, &["absent"]).await.expect_err("missing ref");

    assert!(error.as_ref().contains("absent: no Transmission"));
}

#[test]
fn credentials_come_from_admin_credentials_before_the_legacy_auth_field() {
    let mut tx = app("transmission", AppType::Transmission);
    assert_eq!(credentials_secret(&tx), None);
    tx.spec.app_config = serde_json::from_value(json!({
        "transmission": { "auth": { "secretName": "legacy" } }
    }))
    .ok();
    // The pod reads the legacy Secret with these two keys.
    assert_eq!(credentials_secret(&tx), Some(("legacy", "USER", "PASS")));
    tx.spec.admin_credentials = serde_json::from_value(json!({ "secretName": "admin" })).ok();
    assert_eq!(
        credentials_secret(&tx),
        Some(("admin", "username", "password"))
    );
}

#[tokio::test]
async fn refuses_to_register_anonymously_when_env_sets_credentials() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let mut tx = app("transmission", AppType::Transmission);
    tx.spec.env = serde_json::from_value(json!([{ "name": "USER", "value": "x" }])).expect("env");

    let error = desired_settings(&client, &tx)
        .await
        .expect_err("anonymous registration");

    assert!(error.contains("adminCredentials"));
}

#[tokio::test]
async fn refuses_to_register_when_the_named_secret_is_not_readable() {
    let partial = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": { "name": "admin", "namespace": "media" },
        "data": { "username": "dXNlcg==" },
    });
    for (status, answer) in [(404, json!({})), (200, partial)] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/media/secrets/admin"))
            .respond_with(ResponseTemplate::new(status).set_body_json(answer))
            .expect(1)
            .mount(&server)
            .await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let mut tx = app("transmission", AppType::Transmission);
        tx.spec.admin_credentials = serde_json::from_value(json!({ "secretName": "admin" })).ok();

        assert!(desired_settings(&client, &tx).await.is_err(), "{status}");
    }
}

proptest! {
    #[test]
    fn filter_targets_accounts_for_every_reference(
        refs in prop::collection::vec("[ab]", 0..4),
        names in prop::collection::btree_set("[abc]", 0..3),
    ) {
        let apps = names.iter().map(|n| app(n, AppType::Transmission)).collect();
        let (targets, missing) = filter_targets(apps, &refs);
        for name in &refs {
            let found = targets.iter().any(|a| &a.name_any() == name);
            prop_assert_eq!(found, names.contains(name));
        }
        let absent = refs.iter().filter(|r| !names.contains(*r)).count();
        prop_assert_eq!(missing.len(), absent);
    }
}

#[tokio::test]
async fn refuses_an_id_map_that_another_owner_made() {
    let server = MockServer::start().await;
    let apps = vec![app("transmission", AppType::Transmission)];
    mount(
        &server,
        "GET",
        APPS,
        200,
        json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": apps }),
    )
    .await;
    mount(
        &server,
        "GET",
        MAPS,
        200,
        json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": [
            { "metadata": { "name": "cleanuparr-download-clients" }, "data": {} }
        ]}),
    )
    .await;

    let error = run(&server, &[]).await.expect_err("foreign map");

    assert!(error.as_ref().contains("does not own it"));
    assert!(requests_to(&server, "PATCH", MAP).await.is_empty());
}

#[tokio::test]
async fn the_client_of_a_deleted_app_is_removed() {
    use wiremock::matchers::{method, path};
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(method("DELETE"))
        .and(path("/api/configuration/download_client/gone-id"))
        .respond_with(wiremock::ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let api = servarr_api::CleanuparrClient::new(&server.uri(), "key").expect("client");
    let mut ids = std::collections::BTreeMap::from([
        ("gone".to_string(), "gone-id".to_string()),
        ("live".to_string(), "live-id".to_string()),
    ]);

    let failed = remove_deleted_clients(&api, &mut ids, &["live".to_string()]).await;

    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(ids.keys().collect::<Vec<_>>(), ["live"]);
}

#[tokio::test]
async fn a_client_is_forgotten_only_when_cleanuparr_no_longer_holds_it() {
    use wiremock::matchers::method;
    for (status, kept) in [(404, 0), (500, 1)] {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("DELETE"))
            .respond_with(wiremock::ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let api = servarr_api::CleanuparrClient::new(&server.uri(), "key").expect("client");
        let mut ids =
            std::collections::BTreeMap::from([("gone".to_string(), "gone-id".to_string())]);

        let failed = remove_deleted_clients(&api, &mut ids, &[]).await;

        assert_eq!(ids.len(), kept, "{status}");
        assert_eq!(failed.len(), kept, "{status}");
    }
}
