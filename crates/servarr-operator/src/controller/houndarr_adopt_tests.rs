//! Tests for the Houndarr adoption and registration sync (#924).
//!
//! One wiremock server serves both the Kubernetes API (the registration
//! ConfigMap) and the Houndarr API (login, status, edit form), because
//! `adopt_existing` drives both clients against the same base URL.

use super::registration_map::map_name;
use super::*;
use serde_json::{Value, json};
use servarr_crds::{HoundarrSearchDefaults, HoundarrSyncSpec, ServarrAppSpec};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const NS: &str = "media";
const APP_UID: &str = "houndarr-uid";
/// `child_name(app, "registrations")` for an app named `houndarr`.
const MAP_NAME: &str = "houndarr-registrations";
const CONFIGMAPS: &str = "/api/v1/namespaces/media/configmaps";

fn app(adopt: bool, search_defaults: Option<HoundarrSearchDefaults>) -> ServarrApp {
    let mut app = ServarrApp::new(
        "houndarr",
        ServarrAppSpec {
            app: AppType::Houndarr,
            houndarr_sync: Some(HoundarrSyncSpec {
                enabled: true,
                adopt_existing_registrations: adopt,
                search_defaults,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some(NS.into());
    app.metadata.uid = Some(APP_UID.into());
    app
}

fn discovered(name: &str, app_type: AppType) -> DiscoveredApp {
    DiscoveredApp {
        name: name.into(),
        uid: format!("uid-{name}"),
        app_type,
        host: format!("{name}.media.svc"),
        port: 8989,
        api_key: "key".into(),
        instance: None,
    }
}

fn defaults(missing: bool, cutoff: bool, upgrade: bool) -> HoundarrSearchDefaults {
    HoundarrSearchDefaults {
        missing_enabled: missing,
        cutoff_enabled: cutoff,
        upgrade_enabled: upgrade,
        batch_size: None,
        hourly_cap: None,
        sonarr_search_mode: None,
    }
}

/// The edit form of one instance, in the shape Houndarr v1.13.3 serves.
fn form_html(
    name: &str,
    kind: &str,
    url: &str,
    id: i64,
    missing: bool,
    cutoff: bool,
    upgrade: bool,
) -> String {
    let checkbox = |field: &str, checked: bool| {
        if checked {
            format!(r#"<input type="checkbox" name="{field}" value="on" checked />"#)
        } else {
            format!(r#"<input type="checkbox" name="{field}" value="on" />"#)
        }
    };
    // The select submits the selected option's value, so the option that
    // carries `selected` is the one whose value is the instance kind.
    let option = |value: &str, label: &str| {
        let selected = if value == kind { " selected" } else { "" };
        format!(r#"<option value="{value}"{selected}>{label}</option>"#)
    };
    format!(
        r##"<div id="edit-instance-form-shell-{id}">
  <form id="edit-form-{id}" data-form-mode="edit" data-instance-name="{name}"
        hx-post="/settings/instances/{id}" hx-target="#instance-row-{id}" hx-swap="outerHTML">
    <input type="hidden" id="instance-connection-verified" name="connection_verified" value="false" />
    <input id="f-name" name="name" type="text" required value="{name}" />
    <select id="f-type" name="type" required>
      {}
      {}
    </select>
    <input id="f-url" name="url" type="url" required value="{url}" />
    <input id="f-api-key" name="api_key" type="password" required value="__UNCHANGED__" />
    {}
    {}
    {}
    <input type="number" name="batch_size" value="10" />
    <input type="hidden" name="instance_id" value="{id}" />
    <button id="instance-submit-btn" type="submit">Save Changes</button>
  </form>
</div>"##,
        option("sonarr", "Sonarr"),
        option("radarr", "Radarr"),
        checkbox("missing_enabled", missing),
        checkbox("cutoff_enabled", cutoff),
        checkbox("upgrade_enabled", upgrade),
    )
}

/// A ConfigMap list body holding one owned registration map.
fn configmap_list(entries: Value) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMapList",
        "metadata": {},
        "items": [{
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": MAP_NAME,
                "namespace": NS,
                "ownerReferences": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "name": "houndarr",
                    "uid": APP_UID,
                }],
            },
            "data": { "registrations.json": entries.to_string() },
        }],
    })
}

/// Log in and build a Houndarr client against the mock server.
async fn houndarr_client(server: &MockServer) -> HoundarrClient {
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
    HoundarrClient::new(&server.uri(), "operator", "hunter2hunter2")
        .await
        .expect("houndarr client")
}

async fn mount_configmap_not_found(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path(CONFIGMAPS))
        .respond_with(ResponseTemplate::new(404).set_body_json(
            json!({"kind": "Status", "apiVersion": "v1", "status": "Failure",
                 "reason": "NotFound", "code": 404}),
        ))
        .mount(server)
        .await;
}

async fn mount_configmap_list(server: &MockServer, body: Value) {
    Mock::given(method("GET"))
        .and(path(CONFIGMAPS))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn mount_configmap_patch_ok(server: &MockServer) {
    let patch_path = format!("{CONFIGMAPS}/{MAP_NAME}");
    Mock::given(method("PATCH"))
        .and(path(patch_path.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "ConfigMap",
            "metadata": { "name": MAP_NAME, "namespace": NS },
        })))
        .mount(server)
        .await;
}

async fn mount_status(server: &MockServer, instances: Value) {
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "instances": instances,
        })))
        .mount(server)
        .await;
}

async fn mount_edit_form(server: &MockServer, id: i64, html: String) {
    let form_path = format!("/settings/instances/{id}/edit");
    Mock::given(method("GET"))
        .and(path(form_path.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(html))
        .mount(server)
        .await;
}

async fn mount_register_ok(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/settings/instances"))
        .respond_with(ResponseTemplate::new(303).insert_header("Location", "/settings/instances"))
        .mount(server)
        .await;
}

async fn mount_update_ok(server: &MockServer, id: i64) {
    let update_path = format!("/settings/instances/{id}");
    Mock::given(method("POST"))
        .and(path(update_path.as_str()))
        .respond_with(ResponseTemplate::new(303).insert_header("Location", "/settings/instances"))
        .mount(server)
        .await;
}

#[test]
fn map_name_is_the_app_name_with_the_registrations_suffix() {
    let app = app(false, None);
    assert_eq!(map_name(&app), "houndarr-registrations");
}

#[test]
fn desired_flags_is_none_without_sync_or_defaults() {
    let mut no_sync = app(false, None);
    no_sync.spec.houndarr_sync = None;
    assert!(desired_flags(&no_sync).is_none());

    let no_defaults = app(false, None);
    assert!(desired_flags(&no_defaults).is_none());
}

#[test]
fn desired_flags_maps_the_search_defaults() {
    let app = app(false, Some(defaults(true, false, true)));
    assert_eq!(
        desired_flags(&app),
        Some(SearchModeFlags {
            missing: true,
            cutoff: false,
            upgrade: true,
        })
    );
}

#[tokio::test]
async fn read_map_treats_a_missing_configmap_as_empty() {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let map = read_map(&client, &app(false, None))
        .await
        .expect("empty map");
    assert!(map.entries.is_empty());
}

#[tokio::test]
async fn read_map_rejects_a_configmap_the_app_does_not_own() {
    let server = MockServer::start().await;
    let mut body = configmap_list(json!({ "entries": {} }));
    body["items"][0]["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "name": "other",
        "uid": "someone-else",
    }]);
    mount_configmap_list(&server, body).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let err = read_map(&client, &app(false, None))
        .await
        .expect_err("a map another owner made is an error");
    assert!(err.contains("does not own it"), "{err}");
}

#[tokio::test]
async fn read_map_rejects_unparseable_json() {
    let server = MockServer::start().await;
    mount_configmap_list(&server, configmap_list(json!("not json"))).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let error = read_map(&client, &app(false, None))
        .await
        .expect_err("an unreadable map is not an empty map");
    assert!(error.contains("does not parse"), "{error}");
}

#[tokio::test]
async fn read_map_reads_a_valid_map() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let map = read_map(&client, &app(false, None)).await.expect("map");
    assert_eq!(map.entries.get("uid-sonarr-1"), Some(&42));
}

#[tokio::test]
async fn write_map_saves_the_map_with_server_side_apply() {
    let server = MockServer::start().await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let mut map = RegistrationMap::default();
    map.entries.insert("uid-sonarr-1".into(), 42);
    write_map(&client, &app(false, None), &map)
        .await
        .expect("patch ok");

    let requests = server.received_requests().await.expect("requests");
    assert!(
        requests.iter().any(|r| r.method.as_str() == "PATCH"),
        "expected a PATCH"
    );
}

#[tokio::test]
async fn adopt_existing_registers_a_new_instance() {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    // The first /api/status read reports no instance, so the operator registers
    // one. The reads after the register report the new instance, so the confirm
    // and the ID read-back both succeed.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "instances": [{ "id": 42, "name": "sonarr-1", "type": "sonarr",
                            "missing_enabled": true, "cutoff_enabled": true,
                            "upgrade_enabled": true }],
        })))
        .mount(&server)
        .await;
    mount_register_ok(&server).await;
    mount_configmap_patch_ok(&server).await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let unmanaged = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");
    assert!(unmanaged.is_empty());

    let requests = server.received_requests().await.expect("requests");
    assert!(
        requests
            .iter()
            .any(|r| r.method.as_str() == "POST" && r.url.path() == "/settings/instances"),
        "expected a register POST"
    );
    let saved = saved_maps(&server).await;
    let last = saved.last().expect("the registration writes the map");
    assert!(
        last.contains("urls") && last.contains(&discovered("sonarr-1", AppType::Sonarr).base_url())
    );
}

#[tokio::test]
async fn adopt_existing_adopts_a_name_only_instance() {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    // The name-only instance already exists in Houndarr.
    mount_status(
        &server,
        json!([{ "id": 42, "name": "sonarr-1", "type": "sonarr",
                                   "missing_enabled": false, "cutoff_enabled": false,
                                   "upgrade_enabled": false }]),
    )
    .await;
    mount_edit_form(
        &server,
        42,
        form_html(
            "sonarr-1",
            "sonarr",
            "http://sonarr-1.media.svc:8989",
            42,
            false,
            false,
            false,
        ),
    )
    .await;
    mount_configmap_patch_ok(&server).await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let unmanaged = adopt_existing(&client, &app(true, None), &houndarr, &apps)
        .await
        .expect("sync ok");
    assert!(
        unmanaged.is_empty(),
        "the instance is adopted, not unmanaged"
    );

    let requests = server.received_requests().await.expect("requests");
    assert!(
        requests.iter().any(|r| r.method.as_str() == "PATCH"),
        "the mapping is written before the settings write"
    );
}

#[tokio::test]
async fn adopt_existing_reports_an_unmanaged_instance_when_adopt_is_off() {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    mount_status(
        &server,
        json!([{ "id": 42, "name": "sonarr-1", "type": "sonarr",
                                   "missing_enabled": false, "cutoff_enabled": false,
                                   "upgrade_enabled": false }]),
    )
    .await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let unmanaged = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");
    assert_eq!(unmanaged, vec!["sonarr-1".to_string()]);
}

#[tokio::test]
async fn adopt_existing_updates_the_modes_of_a_mapped_instance() {
    let server = MockServer::start().await;
    mount_configmap_patch_ok(&server).await;
    // The mapping already points at instance 42.
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    // The first read reports the old modes, so the operator writes the form.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "instances": [{ "id": 42, "name": "sonarr-1", "type": "sonarr",
                            "missing_enabled": false, "cutoff_enabled": false,
                            "upgrade_enabled": false }],
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    // The read after the write reports the desired modes, so the confirm passes.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "instances": [{ "id": 42, "name": "sonarr-1", "type": "sonarr",
                            "missing_enabled": true, "cutoff_enabled": false,
                            "upgrade_enabled": true }],
        })))
        .mount(&server)
        .await;
    mount_edit_form(
        &server,
        42,
        form_html(
            "sonarr-1",
            "sonarr",
            "http://sonarr-1.media.svc:8989",
            42,
            false,
            false,
            false,
        ),
    )
    .await;
    mount_update_ok(&server, 42).await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];
    // Desired: missing on, cutoff off, upgrade on — differs from the form.
    let app = app(false, Some(defaults(true, false, true)));

    let unmanaged = adopt_existing(&client, &app, &houndarr, &apps)
        .await
        .expect("sync ok");
    assert!(unmanaged.is_empty());

    let requests = server.received_requests().await.expect("requests");
    assert!(
        requests
            .iter()
            .any(|r| { r.method.as_str() == "POST" && r.url.path() == "/settings/instances/42" }),
        "expected a mode update POST"
    );
}

#[tokio::test]
async fn adopt_existing_reports_a_failed_list_for_a_kind() {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    // /api/status fails, so listing instances for a kind fails.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let err = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect_err("a failed list aborts the sync");
    assert!(err.as_ref().contains("failed to sync"), "{err:?}");
}

/// The paths of the POST requests that changed Houndarr.
async fn posted_paths(server: &MockServer) -> Vec<String> {
    let requests = server.received_requests().await.expect("requests");
    requests
        .iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path() != "/login")
        .map(|r| r.url.path().to_string())
        .collect()
}

#[tokio::test]
async fn adopt_existing_registers_again_when_the_mapped_instance_is_gone() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    mount_status(
        &server,
        json!([{ "id": 43, "name": "sonarr-1", "type": "sonarr" }]),
    )
    .await;
    mount_register_ok(&server).await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");

    assert_eq!(posted_paths(&server).await, ["/settings/instances"]);
}

#[tokio::test]
async fn adopt_existing_does_not_write_modes_onto_a_reset_database_instance() {
    let server = MockServer::start().await;
    // The mapping points at instance 42, but a reset database handed that ID
    // to a different app. No instance holds the sonarr-1 name.
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "instances": [{ "id": 42, "name": "sonarr-2", "type": "sonarr",
                            "missing_enabled": false, "cutoff_enabled": false,
                            "upgrade_enabled": false }],
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    // The edit form of instance 42 is sonarr-2's, so the identity check fails.
    mount_edit_form(
        &server,
        42,
        form_html(
            "sonarr-2",
            "sonarr",
            "http://sonarr-2.media.svc:8989",
            42,
            false,
            false,
            false,
        ),
    )
    .await;
    // After the stale entry is dropped, the app registers again and the
    // read-back reports the new instance.
    mount_status(
        &server,
        json!([{ "id": 43, "name": "sonarr-1", "type": "sonarr" }]),
    )
    .await;
    mount_register_ok(&server).await;
    mount_configmap_patch_ok(&server).await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];
    // Desired modes differ from the form, so a trusted ID would write them.
    let app = app(false, Some(defaults(true, false, true)));

    let unmanaged = adopt_existing(&client, &app, &houndarr, &apps)
        .await
        .expect("sync ok");
    assert_eq!(
        unmanaged,
        ["sonarr-2 (Houndarr id 42, not managed by any app)"]
    );

    // The operator must not write modes onto the unrelated instance 42.
    assert_eq!(posted_paths(&server).await, ["/settings/instances"]);
    // The unrelated instance is reported, and the map remembers it.
    let saved = saved_maps(&server).await;
    assert!(!saved.is_empty(), "the pass writes the map");
    assert!(saved.iter().any(|m| m.contains("orphaned")), "{saved:?}");
}

#[tokio::test]
async fn adopt_existing_maps_a_pending_registration_without_the_adopt_flag() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({ "pending": ["uid-sonarr-1"] })),
    )
    .await;
    mount_status(
        &server,
        json!([{ "id": 42, "name": "sonarr-1", "type": "sonarr" }]),
    )
    .await;
    let url = "http://sonarr-1.media.svc:8989";
    let html = form_html("sonarr-1", "sonarr", url, 42, false, false, false);
    mount_edit_form(&server, 42, html).await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let unmanaged = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");

    assert!(unmanaged.is_empty(), "{unmanaged:?}");
}

/// Run a sync with no mapping and give back its failure message.
async fn failed_sync(server: &MockServer, adopt: bool) -> String {
    mount_configmap_not_found(server).await;
    mount_configmap_patch_ok(server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];
    adopt_existing(&client, &app(adopt, None), &houndarr, &apps)
        .await
        .expect_err("the sync fails")
        .as_ref()
        .to_string()
}

#[tokio::test]
async fn adopt_existing_reports_a_refused_registration() {
    let server = MockServer::start().await;
    mount_status(&server, json!([])).await;

    let error = failed_sync(&server, false).await;

    assert!(error.contains("sonarr-1"), "{error}");
}

#[tokio::test]
async fn adopt_existing_reports_a_registration_that_leaves_two_instances() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let twin = json!({ "id": 42, "name": "sonarr-1", "type": "sonarr" });
    mount_status(&server, json!([twin, twin])).await;
    mount_register_ok(&server).await;

    let error = failed_sync(&server, false).await;

    assert!(error.contains("sonarr-1"), "{error}");
}

#[tokio::test]
async fn adopt_existing_reports_an_unreadable_edit_form() {
    let server = MockServer::start().await;
    mount_status(
        &server,
        json!([{ "id": 42, "name": "sonarr-1", "type": "sonarr" }]),
    )
    .await;

    let error = failed_sync(&server, true).await;

    assert!(error.contains("edit form"), "{error}");
}

#[tokio::test]
async fn adopt_existing_skips_an_app_with_no_uid() {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    mount_status(&server, json!([])).await;
    mount_register_ok(&server).await;
    mount_configmap_patch_ok(&server).await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let mut no_uid = discovered("sonarr-1", AppType::Sonarr);
    no_uid.uid = String::new();

    let error = adopt_existing(
        &client,
        &app(false, None),
        &houndarr,
        &[no_uid, discovered("sonarr-2", AppType::Sonarr)],
    )
    .await
    .expect_err("an app with no uid is a reported failure");
    assert!(error.to_string().contains("no metadata.uid"), "{error}");

    let requests = server.received_requests().await.expect("requests");
    let registered: Vec<_> = requests
        .iter()
        .filter(|r| r.url.path() == "/settings/instances")
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert!(
        registered.iter().any(|body| body.contains("sonarr-2")),
        "{registered:?}"
    );
    assert!(
        !registered.iter().any(|body| body.contains("sonarr-1")),
        "{registered:?}"
    );
}

#[tokio::test]
async fn adopt_existing_reports_a_name_that_matches_two_instances() {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    // Two instances share the name, so the name-only path cannot pick one.
    let twin = json!({ "id": 42, "name": "sonarr-1", "type": "sonarr" });
    let twin2 = json!({ "id": 43, "name": "sonarr-1", "type": "sonarr" });
    mount_status(&server, json!([twin, twin2])).await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let error = adopt_existing(&client, &app(true, None), &houndarr, &apps)
        .await
        .expect_err("the sync fails")
        .as_ref()
        .to_string();

    assert!(error.contains("more than one instance"), "{error}");
}

/// Instance 42, named `name`, reports old search modes once and the desired ones after that.
/// Its edit form and its update are mounted.
async fn mount_mode_change(server: &MockServer, name: &str, others: &[Value]) {
    let status = |on: bool| {
        let mut instances = vec![json!({
            "id": 42, "name": name, "type": "sonarr",
            "missing_enabled": on, "cutoff_enabled": false, "upgrade_enabled": on,
        })];
        instances.extend_from_slice(others);
        ResponseTemplate::new(200).set_body_json(json!({ "instances": instances }))
    };
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(status(false))
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(status(true))
        .mount(server)
        .await;
    let url = "http://sonarr-1.media.svc:8989";
    let html = form_html(name, "sonarr", url, 42, false, false, false);
    mount_edit_form(server, 42, html).await;
    mount_update_ok(server, 42).await;
}

/// A mapping of `uid-sonarr-1` to 42, where instance 42 now has `name`.
async fn mapped_to_42_named(server: &MockServer, name: &str) {
    mount_configmap_list(
        server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    mount_status(
        server,
        json!([{ "id": 42, "name": name, "type": "sonarr" }]),
    )
    .await;
    mount_configmap_patch_ok(server).await;
}

#[tokio::test]
async fn adopt_existing_keeps_the_id_of_a_renamed_instance() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    mount_mode_change(&server, "renamed", &[]).await;
    mount_configmap_patch_ok(&server).await;
    mount_register_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];
    let app = app(false, Some(defaults(true, false, true)));

    adopt_existing(&client, &app, &houndarr, &apps)
        .await
        .expect("sync ok");

    assert_eq!(posted_paths(&server).await, ["/settings/instances/42"]);
}

/// The URL that a saved map records for `uid-sonarr-1`.
fn saved_url(patch: &str) -> String {
    let body: Value = serde_json::from_str(patch).expect("patch body");
    let data = body["data"]["registrations.json"]
        .as_str()
        .expect("map data");
    let map: Value = serde_json::from_str(data).expect("map");
    map["urls"]["uid-sonarr-1"]
        .as_str()
        .expect("a recorded URL for uid-sonarr-1")
        .to_owned()
}

const APP_URL: &str = "http://sonarr-1.media.svc:8989";
const OLD_URL: &str = "http://sonarr-1.media.svc:1234";

/// The result of one sync pass over the mapped instance 42.
struct Pass {
    report: Vec<String>,
    posted: Vec<String>,
    saved: Vec<String>,
}

/// Run a sync where instance 42 is `name` of `kind` at `url`, and the map records `recorded`.
async fn sync_mapped(name: &str, kind: &str, url: &str, recorded: Option<&str>) -> Pass {
    let server = MockServer::start().await;
    let mut map = json!({ "entries": { "uid-sonarr-1": 42 } });
    if let Some(recorded) = recorded {
        map["urls"] = json!({ "uid-sonarr-1": recorded });
    }
    mount_configmap_list(&server, configmap_list(map)).await;
    mount_status(
        &server,
        json!([{ "id": 42, "name": name, "type": "sonarr" }]),
    )
    .await;
    let html = form_html(name, kind, url, 42, false, false, false);
    mount_edit_form(&server, 42, html).await;
    mount_register_ok(&server).await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let report = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .unwrap_or_else(|e| vec![e.as_ref().to_string()]);
    Pass {
        report,
        posted: posted_paths(&server).await,
        saved: saved_maps(&server).await,
    }
}

#[tokio::test]
async fn a_renamed_instance_with_the_recorded_url_is_not_registered_again() {
    let pass = sync_mapped("renamed", "sonarr", OLD_URL, Some(OLD_URL)).await;

    let report = pass.report.join(", ");
    assert!(report.contains("id 42 has an old URL"), "{report}");
    assert!(pass.posted.is_empty(), "{:?}", pass.posted);
}

#[tokio::test]
async fn a_renamed_instance_that_is_not_proven_ours_is_left_alone() {
    let other = "http://other.media.svc:8989";
    for (kind, url, recorded) in [
        ("sonarr", other, Some(OLD_URL)),
        ("radarr", OLD_URL, Some(OLD_URL)),
        ("sonarr", OLD_URL, None),
    ] {
        let pass = sync_mapped("renamed", kind, url, recorded).await;

        assert_eq!(pass.posted, ["/settings/instances"], "{kind} {url}");
    }
}

#[tokio::test]
async fn a_corrected_instance_updates_the_recorded_url() {
    for name in ["renamed", "sonarr-1"] {
        let pass = sync_mapped(name, "sonarr", APP_URL, Some(OLD_URL)).await;

        assert!(pass.report.is_empty(), "{name}: {:?}", pass.report);
        assert_eq!(pass.saved.len(), 1, "{name}: {:?}", pass.saved);
        assert_eq!(saved_url(&pass.saved[0]), APP_URL, "{name}");
    }
}

#[tokio::test]
async fn a_url_that_is_not_the_url_of_the_app_is_not_recorded() {
    let typed = "http://user:secret@elsewhere:8989";

    let pass = sync_mapped("sonarr-1", "sonarr", typed, None).await;

    assert!(pass.saved.is_empty(), "{:?}", pass.saved);
    assert!(pass.report.is_empty(), "{:?}", pass.report);
}

#[tokio::test]
async fn an_instance_that_keeps_its_name_and_an_old_url_is_reported() {
    let pass = sync_mapped("sonarr-1", "sonarr", OLD_URL, Some(OLD_URL)).await;

    let report = pass.report.join(", ");
    assert!(report.contains("id 42 has an old URL"), "{report}");
}

#[tokio::test]
async fn a_failed_url_read_does_not_fail_the_sync() {
    let server = MockServer::start().await;
    mapped_to_42_named(&server, "sonarr-1").await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let report = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");

    assert!(report.is_empty(), "{report:?}");
    assert!(saved_maps(&server).await.is_empty());
}

#[tokio::test]
async fn adopt_existing_keeps_the_mapping_when_the_edit_form_read_fails() {
    let server = MockServer::start().await;
    mapped_to_42_named(&server, "renamed").await;
    mount_register_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let error = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect_err("the sync fails")
        .as_ref()
        .to_string();

    assert!(error.contains("edit form"), "{error}");
    assert!(posted_paths(&server).await.is_empty());
    let requests = server.received_requests().await.expect("requests");
    assert!(requests.iter().all(|r| r.method.as_str() != "PATCH"));
}

#[tokio::test]
async fn adopt_existing_manages_a_mapped_instance_whose_name_has_a_twin() {
    let server = MockServer::start().await;
    mount_configmap_patch_ok(&server).await;
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    let twin = json!({ "id": 43, "name": "sonarr-1", "type": "sonarr" });
    mount_mode_change(&server, "sonarr-1", &[twin]).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];
    let app = app(false, Some(defaults(true, false, true)));

    adopt_existing(&client, &app, &houndarr, &apps)
        .await
        .expect("sync ok");

    assert_eq!(posted_paths(&server).await, ["/settings/instances/42"]);
    // The one write records the URL of the mapping, and keeps the instance.
    let saved = saved_maps(&server).await;
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved_url(&saved[0]), "http://sonarr-1.media.svc:8989");
}

#[tokio::test]
async fn adopt_existing_keeps_the_saved_mapping_when_it_only_observes() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    let renamed = json!({ "id": 42, "name": "other", "type": "sonarr" });
    let namesake = json!({ "id": 43, "name": "sonarr-1", "type": "sonarr" });
    mount_status(&server, json!([renamed, namesake])).await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");

    let posted = posted_paths(&server).await;
    assert!(posted.is_empty(), "{posted:?}");
    let requests = server.received_requests().await.expect("requests");
    assert!(requests.iter().all(|r| r.method.as_str() != "PATCH"));
}

/// The bodies of the writes of the registration map, in order.
async fn saved_maps(server: &MockServer) -> Vec<String> {
    let requests = server.received_requests().await.expect("requests");
    requests
        .iter()
        .filter(|r| r.method.as_str() == "PATCH")
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect()
}

/// Register one app against a Houndarr that answers the create form with `status`.
async fn saved_maps_after_a_register_answer(status: u16) -> Vec<String> {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    mount_status(&server, json!([])).await;
    mount_configmap_patch_ok(&server).await;
    Mock::given(method("POST"))
        .and(path("/settings/instances"))
        .respond_with(ResponseTemplate::new(status))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect_err("the registration fails");

    saved_maps(&server).await
}

#[tokio::test]
async fn a_rejected_registration_records_the_refusal() {
    // 200 with no instance is how Houndarr rejects a form.
    for status in [400, 422, 200] {
        let saved = saved_maps_after_a_register_answer(status).await;

        let last = saved.last().expect("a write");
        assert!(last.contains("refused"), "{status}: {saved:?}");
    }
}

#[tokio::test]
async fn an_ambiguous_registration_failure_keeps_the_pending_marker() {
    for status in [408, 500, 502] {
        let saved = saved_maps_after_a_register_answer(status).await;

        let last = saved.last().expect("a write");
        assert!(last.contains("uid-sonarr-1"), "{status}: {saved:?}");
        assert!(!last.contains("refused"), "{status}: {saved:?}");
    }
}

/// A map that records a refused registration of `uid-sonarr-1`.
async fn mount_refused_map(server: &MockServer) {
    mount_configmap_list(
        server,
        configmap_list(json!({ "pending": ["uid-sonarr-1"], "refused": ["uid-sonarr-1"] })),
    )
    .await;
    mount_configmap_patch_ok(server).await;
}

#[tokio::test]
async fn a_repeated_refusal_does_not_change_the_map() {
    let server = MockServer::start().await;
    mount_refused_map(&server).await;
    mount_status(&server, json!([])).await;
    Mock::given(method("POST"))
        .and(path("/settings/instances"))
        .respond_with(ResponseTemplate::new(422))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect_err("the registration fails");

    // The one write is the one before the create call.
    let saved = saved_maps(&server).await;
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(saved[0].contains("refused"), "{saved:?}");
}

#[tokio::test]
async fn an_accepted_retry_clears_the_refusal_before_the_id_read() {
    let server = MockServer::start().await;
    mount_refused_map(&server).await;
    // The read before the create and the read-back of the registration succeed.
    // The read of the new instance ID fails.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "instances": [{ "id": 42, "name": "sonarr-1", "type": "sonarr",
                            "missing_enabled": true, "cutoff_enabled": true,
                            "upgrade_enabled": true }],
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/settings/instances"))
        .respond_with(ResponseTemplate::new(303).insert_header("Location", "/settings"))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let error = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect_err("the read-back fails");
    let message = error.to_string();
    assert!(message.contains("read back sonarr-1: "), "{message}");
    assert!(message.contains("500"), "{message}");

    let saved = saved_maps(&server).await;
    let last = saved.last().expect("a write");
    assert!(last.contains("uid-sonarr-1"), "{saved:?}");
    assert!(!last.contains("refused"), "{saved:?}");
}

#[tokio::test]
async fn an_accepted_retry_records_the_instance_and_clears_the_refusal() {
    let server = MockServer::start().await;
    mount_refused_map(&server).await;
    // The new instance is listed only after the create call.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    mount_status(
        &server,
        json!([{ "id": 42, "name": "sonarr-1", "type": "sonarr",
                 "missing_enabled": true, "cutoff_enabled": true,
                 "upgrade_enabled": true }]),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/settings/instances"))
        .respond_with(ResponseTemplate::new(303).insert_header("Location", "/settings"))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("the retry succeeds");

    let saved = saved_maps(&server).await;
    let last = saved.last().expect("a write");
    assert!(last.contains("42"), "{saved:?}");
    assert!(!last.contains("refused"), "{saved:?}");
}

#[tokio::test]
async fn a_refused_app_does_not_adopt_a_later_instance_of_its_name() {
    let server = MockServer::start().await;
    mount_refused_map(&server).await;
    mount_status(
        &server,
        json!([{ "id": 42, "name": "sonarr-1", "type": "sonarr" }]),
    )
    .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");

    assert!(posted_paths(&server).await.is_empty());
    assert!(saved_maps(&server).await.is_empty());
}

proptest::proptest! {
    #[test]
    fn only_a_client_error_other_than_a_timeout_is_a_rejection(status in 100u16..600) {
        let error = ApiError::ApiResponse { status, body: String::new() };

        let expected = (400..500).contains(&status) && status != 408;

        proptest::prop_assert_eq!(super::is_rejection(&error), expected);
    }
}

#[tokio::test]
async fn adopt_existing_reports_the_instance_that_a_rename_leaves_behind() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    let old = json!({ "id": 42, "name": "old-name", "type": "sonarr" });
    let taken = json!({ "id": 43, "name": "sonarr-1", "type": "sonarr" });
    mount_status(&server, json!([old, taken])).await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let unmanaged = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");

    assert!(
        unmanaged
            .iter()
            .any(|u| u.contains("old-name") && u.contains("id 42")),
        "{unmanaged:?}"
    );
    assert!(posted_paths(&server).await.is_empty());
}

#[tokio::test]
async fn adopt_existing_reports_a_left_instance_on_a_later_pass() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({
            "entries": { "uid-sonarr-1": 43, "uid-deleted": 42 },
            "orphaned": { "42": "sonarr", "99": "sonarr" },
        })),
    )
    .await;
    let old = json!({ "id": 42, "name": "old-name", "type": "sonarr" });
    let taken = json!({ "id": 43, "name": "sonarr-1", "type": "sonarr" });
    mount_status(&server, json!([old, taken])).await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let unmanaged = adopt_existing(&client, &app(false, None), &houndarr, &apps)
        .await
        .expect("sync ok");

    // Instance 99 is gone from Houndarr, so only instance 42 is named.
    let left: Vec<_> = unmanaged
        .iter()
        .filter(|u| u.contains("not managed by any app"))
        .collect();
    assert_eq!(left.len(), 1, "{unmanaged:?}");
    assert!(left[0].contains("old-name"), "{left:?}");
}

#[tokio::test]
async fn adopt_existing_saves_the_left_instance_when_it_adopts_the_new_name() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({ "entries": { "uid-sonarr-1": 42 } })),
    )
    .await;
    let old = json!({ "id": 42, "name": "old-name", "type": "sonarr" });
    let taken = json!({ "id": 43, "name": "sonarr-1", "type": "sonarr" });
    mount_status(&server, json!([old, taken])).await;
    let url = "http://sonarr-1.media.svc:8989";
    let html = form_html("sonarr-1", "sonarr", url, 43, false, false, false);
    mount_edit_form(&server, 43, html).await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [discovered("sonarr-1", AppType::Sonarr)];

    let unmanaged = adopt_existing(&client, &app(true, None), &houndarr, &apps)
        .await
        .expect("adopt");

    assert_eq!(
        unmanaged,
        ["old-name (Houndarr id 42, not managed by any app)"]
    );
    let saved = last_saved_map(&server).await;
    assert_eq!(saved["entries"], json!({ "uid-sonarr-1": 43 }));
    assert_eq!(saved["orphaned"], json!({ "42": "sonarr" }));
}

/// The registration map of the last write.
async fn last_saved_map(server: &MockServer) -> Value {
    let saved = saved_maps(server).await;
    let body: Value = serde_json::from_str(saved.last().expect("a write")).expect("body");
    serde_json::from_str(body["data"]["registrations.json"].as_str().expect("map")).expect("map")
}

#[tokio::test]
async fn an_orphan_that_an_app_manages_again_leaves_the_record() {
    let server = MockServer::start().await;
    mount_configmap_list(
        &server,
        configmap_list(json!({
            "entries": { "uid-sonarr-1": 42 }, "orphaned": { "42": "sonarr" }
        })),
    )
    .await;
    let instance = json!({ "id": 42, "name": "sonarr-1", "type": "sonarr" });
    // Radarr runs after Sonarr, so its adoption writes the map after the record is dropped.
    let other = json!({ "id": 44, "name": "radarr-1", "type": "radarr" });
    mount_status(&server, json!([instance, other])).await;
    let url = "http://radarr-1.media.svc:8989";
    let html = form_html("radarr-1", "radarr", url, 44, false, false, false);
    mount_edit_form(&server, 44, html).await;
    mount_configmap_patch_ok(&server).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let apps = [
        discovered("sonarr-1", AppType::Sonarr),
        discovered("radarr-1", AppType::Radarr),
    ];

    let unmanaged = adopt_existing(&client, &app(true, None), &houndarr, &apps)
        .await
        .expect("adopt");

    assert!(unmanaged.is_empty(), "{unmanaged:?}");
    let saved = last_saved_map(&server).await;
    assert_eq!(saved.get("orphaned"), None, "{saved}");
}

#[tokio::test]
async fn an_instance_with_another_name_or_url_is_not_adopted() {
    for (name, url) in [
        ("other", "http://sonarr-1.media.svc:8989"),
        ("sonarr-1", "http://elsewhere.media.svc:8989"),
    ] {
        let server = MockServer::start().await;
        mount_configmap_not_found(&server).await;
        let listed = json!([{ "id": 42, "name": "sonarr-1", "type": "sonarr",
                              "missing_enabled": false, "cutoff_enabled": false,
                              "upgrade_enabled": false }]);
        mount_status(&server, listed).await;
        let form = form_html(name, "sonarr", url, 42, false, false, false);
        mount_edit_form(&server, 42, form).await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let houndarr = houndarr_client(&server).await;
        let apps = [discovered("sonarr-1", AppType::Sonarr)];

        let unmanaged = adopt_existing(&client, &app(true, None), &houndarr, &apps)
            .await
            .expect("sync ok");

        assert_eq!(unmanaged, ["sonarr-1"], "{name} {url}");
        assert!(saved_maps(&server).await.is_empty(), "{name} {url}");
    }
}

#[tokio::test]
async fn a_connect_failure_is_a_rejection() {
    let client = servarr_api::HttpClient::new("http://127.0.0.1:1", None).expect("a client");
    let error = client
        .get::<Value>("api")
        .await
        .expect_err("nothing listens");

    assert!(super::is_rejection(&error), "{error:?}");
}

#[tokio::test]
async fn a_failure_after_a_sent_request_is_not_a_rejection() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not JSON"))
        .mount(&server)
        .await;
    let client = servarr_api::HttpClient::new(&server.uri(), None).expect("a client");
    let error = client
        .get::<Value>("api")
        .await
        .expect_err("the body is not JSON");

    assert!(!super::is_rejection(&error), "{error:?}");
}

#[tokio::test]
async fn the_instance_of_a_deleted_app_is_removed_only_while_it_has_its_address() {
    // (address that the instance has, DELETE status, deletes, failures, saves of the map)
    let mine = format!("http://gone.{NS}.svc:8989");
    for (held, status, deletes, failures, saves) in [
        (mine.as_str(), 200, 1, 0, 1),
        (mine.as_str(), 500, 1, 1, 0),
        ("http://192.168.1.5:8989", 200, 0, 0, 1),
    ] {
        let server = MockServer::start().await;
        mount_configmap_list(
            &server,
            configmap_list(json!({
                "entries": { "gone-uid": 7 },
                "urls": { "gone-uid": mine },
            })),
        )
        .await;
        mount_configmap_patch_ok(&server).await;
        let client = houndarr_client(&server).await;
        mount_edit_form(
            &server,
            7,
            form_html("gone", "sonarr", held, 7, true, true, true),
        )
        .await;
        Mock::given(method("DELETE"))
            .and(path("/settings/instances/7"))
            .respond_with(ResponseTemplate::new(status))
            .expect(deletes)
            .mount(&server)
            .await;
        let kube = crate::testutils::build_mock_client(&server.uri()).await;

        let failed = remove_deleted(&kube, &app(false, None), &client, &[], NS).await;

        assert_eq!(failed.len(), failures, "{held} {status}: {failed:?}");
        let requests = server.received_requests().await.expect("requests");
        let saved = requests.iter().filter(|r| r.method.as_str() == "PATCH");
        assert_eq!(saved.count(), saves, "{held} {status}");
    }
}
