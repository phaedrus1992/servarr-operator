use super::*;
use crate::controller::Discovery;
use crate::login_hold::LoginHolds;
use serde_json::json;
use servarr_api::{CleanuparrClient, CrossAppSync};
use servarr_crds::HoundarrSonarrSearchMode;
use wiremock::matchers::{body_partial_json, method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn discovered(name: &str, app_type: AppType) -> DiscoveredApp {
    DiscoveredApp {
        name: name.into(),
        uid: format!("uid-{name}"),
        app_type,
        host: format!("{name}.media.svc"),
        port: 8686,
        api_key: "key".into(),
        instance: None,
    }
}

async fn cleanuparr_with_empty_lists(server: &MockServer) -> CleanuparrClient {
    Mock::given(method("GET"))
        .and(path_regex("^/api/configuration/[a-z]+$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
        .mount(server)
        .await;
    CleanuparrClient::new(&server.uri(), "key").expect("client")
}

#[tokio::test]
async fn cleanuparr_registers_each_lidarr_instance() {
    let server = MockServer::start().await;
    let client = cleanuparr_with_empty_lists(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/configuration/lidarr/instances"))
        .and(body_partial_json(
            json!({ "type": "lidarr", "version": 1.0 }),
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(2)
        .mount(&server)
        .await;

    let apps = [
        discovered("lidarr", AppType::Lidarr),
        discovered("lidarr-flac", AppType::Lidarr),
    ];
    let counts = sync_cross_app(&client, "cleanuparr", CLEANUPARR_KINDS, &apps).await;

    assert_eq!(counts.registered.get("lidarr"), Some(&2));
    assert_eq!(counts.failures, 0);
}

#[tokio::test]
async fn houndarr_kinds_never_send_lidarr() {
    let server = MockServer::start().await;
    let client = cleanuparr_with_empty_lists(&server).await;

    let apps = [discovered("lidarr", AppType::Lidarr)];
    sync_cross_app(&client, "houndarr", HOUNDARR_KINDS, &apps).await;

    let requests = server.received_requests().await.expect("requests");
    assert!(requests.iter().all(|r| !r.url.path().contains("lidarr")));
}

/// A caller list must not drift past what its client accepts.
#[tokio::test]
async fn cleanuparr_accepts_every_kind_in_its_list() {
    let server = MockServer::start().await;
    let client = cleanuparr_with_empty_lists(&server).await;
    for (_, kind) in CLEANUPARR_KINDS {
        client.list_registered(kind).await.expect("accepted kind");
    }
}

#[test]
fn a_failure_message_names_the_instances_and_counts_the_rest() {
    let failed: Vec<String> = (1..=7).map(|i| format!("sonarr s{i}: timeout")).collect();
    let message = failure_message(7, "Houndarr", &failed);
    assert!(message.starts_with("7 app(s) failed to sync into Houndarr: sonarr s1: timeout"));
    assert!(
        message.ends_with("sonarr s5: timeout and 2 more"),
        "{message}"
    );
    assert!(failure_message(1, "Houndarr", &[]).ends_with("see the operator log"));
}

#[test]
fn unreadable_names_include_only_the_kinds_of_the_caller() {
    let unreadable = [
        (AppType::Lidarr, "lidarr".to_string(), "403".to_string()),
        (AppType::Seerr, "seerr".to_string(), "403".to_string()),
    ];
    assert_eq!(unreadable_names(CLEANUPARR_KINDS, &unreadable).len(), 1);
    assert!(unreadable_names(HOUNDARR_KINDS, &unreadable).is_empty());
}

fn companion(name: &str, app_type: AppType) -> ServarrApp {
    let mut app = ServarrApp::new(
        name,
        servarr_crds::ServarrAppSpec {
            app: app_type,
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some(format!("uid-{name}"));
    app
}

async fn mount(server: &MockServer, verb: &str, route: &str, body: serde_json::Value) {
    Mock::given(method(verb))
        .and(path(route))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn mount_secret(server: &MockServer, name: &str) {
    // "dmFsdWU=" is "value" in base64.
    mount(
        server,
        "GET",
        &format!("/api/v1/namespaces/media/secrets/{name}"),
        json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": { "name": name },
            "data": { "api-key": "dmFsdWU=", "username": "dmFsdWU=", "password": "dmFsdWU=" },
        }),
    )
    .await;
}

/// Mount one Sonarr app with a readable key, and one Lidarr app whose Secret is absent.
async fn mount_apps(server: &MockServer) {
    let mut sonarr = companion("sonarr", AppType::Sonarr);
    sonarr.spec.api_key_secret = Some("sonarr-key".into());
    let mut lidarr = companion("lidarr", AppType::Lidarr);
    lidarr.spec.api_key_secret = Some("absent".into());
    mount(
        server,
        "GET",
        "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps",
        json!({
            "apiVersion": "v1", "kind": "List", "metadata": {}, "items": [sonarr, lidarr],
        }),
    )
    .await;
    mount_secret(server, "sonarr-key").await;
}

#[tokio::test]
async fn cleanuparr_sync_registers_what_it_can_and_reports_the_rest() {
    let server = MockServer::start().await;
    cleanuparr_with_empty_lists(&server).await;
    mount_apps(&server).await;
    mount_secret(&server, "cleanuparr-key").await;
    Mock::given(method("POST"))
        .and(path("/api/configuration/sonarr/instances"))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&server)
        .await;
    let mut cleanuparr = companion("cleanuparr", AppType::Cleanuparr);
    cleanuparr.spec.api_key_secret = Some("cleanuparr-key".into());
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let error = sync_cleanuparr_apps(&client, &cleanuparr, "media", Some(&server.uri()))
        .await
        .expect_err("the Lidarr Secret is unreadable");

    assert!(error.as_ref().starts_with("1 app(s) failed"), "{error:?}");
}

/// A Houndarr app with sync enabled and a legacy admin-credentials Secret.
fn houndarr_app() -> ServarrApp {
    let mut app = companion("houndarr", AppType::Houndarr);
    app.spec.houndarr_sync = Some(servarr_crds::HoundarrSyncSpec {
        auto_remove: None,
        enabled: true,
        admin_credentials_secret: Some("houndarr-admin".into()),
        ..Default::default()
    });
    app
}

async fn mount_houndarr_login(server: &MockServer) {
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

fn reach<'a>(url: &'a str, holds: &'a LoginHolds) -> Reach<'a> {
    Reach {
        url: Some(url),
        holds,
    }
}

#[tokio::test]
async fn a_rate_limited_houndarr_sync_login_holds_the_next_one() {
    let server = MockServer::start().await;
    mount_secret(&server, "houndarr-admin").await;
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(429))
        .expect(1)
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let url = server.uri();
    let holds = LoginHolds::default();
    let reach = reach(&url, &holds);

    for _ in 0..2 {
        let message = sync_houndarr_apps(&client, &houndarr_app(), "media", &reach)
            .await
            .expect_err("the login is refused");
        assert!(message.to_string().contains("request rate"), "{message}");
    }
}

#[tokio::test]
async fn houndarr_sync_logs_in_and_reports_no_unmanaged_apps() {
    let server = MockServer::start().await;
    mount_secret(&server, "houndarr-admin").await;
    // Discovery finds no *arr apps, so adoption has nothing to register.
    mount(
        &server,
        "GET",
        "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps",
        json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": [] }),
    )
    .await;
    // The registration ConfigMap is absent, so the mapping starts empty.
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/media/configmaps"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "kind": "Status", "apiVersion": "v1", "status": "Failure",
            "reason": "NotFound", "code": 404,
        })))
        .mount(&server)
        .await;
    mount_houndarr_login(&server).await;
    // Houndarr reports no instances, so there is nothing to adopt or update.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
        .mount(&server)
        .await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let unmanaged = sync_houndarr_apps(
        &client,
        &houndarr_app(),
        "media",
        &reach(&server.uri(), &LoginHolds::default()),
    )
    .await
    .expect("sync ok");
    assert!(unmanaged.is_empty());
}

#[tokio::test]
async fn houndarr_sync_reports_an_app_with_an_unreadable_secret() {
    let server = MockServer::start().await;
    mount_secret(&server, "houndarr-admin").await;
    let mut sonarr = companion("sonarr", AppType::Sonarr);
    sonarr.spec.api_key_secret = Some("absent".into());
    mount(
        &server,
        "GET",
        "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps",
        json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": [sonarr] }),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/media/configmaps"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "kind": "Status", "apiVersion": "v1", "status": "Failure",
            "reason": "NotFound", "code": 404,
        })))
        .mount(&server)
        .await;
    mount_houndarr_login(&server).await;
    mount(&server, "GET", "/api/status", json!({ "instances": [] })).await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let error = sync_houndarr_apps(
        &client,
        &houndarr_app(),
        "media",
        &reach(&server.uri(), &LoginHolds::default()),
    )
    .await
    .expect_err("the Sonarr Secret is unreadable");

    assert!(
        error
            .as_ref()
            .starts_with("1 app(s) failed to sync into Houndarr: sonarr sonarr"),
        "{error:?}"
    );
}

#[tokio::test]
async fn houndarr_sync_reports_missing_admin_credentials() {
    let server = MockServer::start().await;
    let mut app = companion("houndarr", AppType::Houndarr);
    app.spec.houndarr_sync = Some(servarr_crds::HoundarrSyncSpec {
        auto_remove: None,
        enabled: true,
        ..Default::default()
    });
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let error = sync_houndarr_apps(
        &client,
        &app,
        "media",
        &reach(&server.uri(), &LoginHolds::default()),
    )
    .await
    .expect_err("no admin credentials Secret is set");
    assert!(
        error.as_ref().contains("admin credentials Secret"),
        "{error:?}"
    );
}

#[test]
fn search_modes_follow_the_search_defaults() {
    let mut app = houndarr_app();
    for (mode, text) in [
        (HoundarrSonarrSearchMode::Episode, "episode"),
        (HoundarrSonarrSearchMode::SeasonContext, "season_context"),
    ] {
        let sync = app.spec.houndarr_sync.as_mut().expect("sync");
        sync.search_defaults = Some(servarr_crds::HoundarrSearchDefaults {
            missing_enabled: true,
            cutoff_enabled: false,
            upgrade_enabled: true,
            batch_size: Some(3),
            hourly_cap: Some(5),
            sonarr_search_mode: Some(mode),
        });

        let modes = search_modes(&app);

        assert_eq!(
            (modes.missing, modes.cutoff, modes.upgrade),
            (true, false, true)
        );
        assert_eq!((modes.batch_size, modes.hourly_cap), (Some(3), Some(5)));
        assert_eq!(modes.sonarr_search_mode, Some(text));
    }
}

#[tokio::test]
async fn houndarr_sync_reports_an_absent_admin_secret_and_a_failed_login() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let url = server.uri();

    let error = sync_houndarr_apps(
        &client,
        &houndarr_app(),
        "media",
        &reach(&url, &LoginHolds::default()),
    )
    .await
    .expect_err("the admin Secret is absent");
    assert!(
        error.as_ref().contains("Houndarr admin account"),
        "{error:?}"
    );

    mount_secret(&server, "houndarr-admin").await;
    let error = sync_houndarr_apps(
        &client,
        &houndarr_app(),
        "media",
        &reach(&url, &LoginHolds::default()),
    )
    .await
    .expect_err("Houndarr refuses the login");
    assert!(error.as_ref().contains("log in to Houndarr"), "{error:?}");
}

fn sonarr_app() -> DiscoveredApp {
    DiscoveredApp {
        port: 8989,
        ..discovered("sonarr", AppType::Sonarr)
    }
}

#[tokio::test]
async fn only_the_registration_of_a_deleted_app_is_removed() {
    use wiremock::matchers::{method, path};
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/configuration/sonarr"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "instances": [
                { "id": "live", "name": "sonarr", "url": "http://sonarr.media.svc:8989/" },
                { "id": "gone", "name": "old", "url": "http://old.media.svc:8989/" },
                { "id": "mine", "name": "by-hand", "url": "http://192.168.1.5:8989/" },
                { "id": "far", "name": "other", "url": "http://old.other.svc:8989/" },
            ]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/configuration/sonarr/instances/gone"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let client = servarr_api::CleanuparrClient::new(&server.uri(), "key").expect("client");
    let discovery = Discovery {
        apps: vec![sonarr_app()],
        unreadable: Vec::new(),
        keyless: Vec::new(),
        primaries: Vec::new(),
    };
    let kinds: Kinds = &[(AppType::Sonarr, "sonarr")];

    let failed = remove_left_over(&client, "cleanuparr", kinds, &discovery, "media").await;

    assert!(failed.is_empty(), "{failed:?}");
    let requests = server.received_requests().await.expect("requests");
    let deletes = requests.iter().filter(|r| r.method.as_str() == "DELETE");
    assert_eq!(deletes.count(), 1);
}

#[tokio::test]
async fn nothing_is_removed_while_an_app_has_no_key() {
    let server = MockServer::start().await;
    let client = servarr_api::CleanuparrClient::new(&server.uri(), "key").expect("client");
    let discovery = Discovery {
        apps: Vec::new(),
        unreadable: Vec::new(),
        keyless: vec![(AppType::Sonarr, "sonarr".into())],
        primaries: Vec::new(),
    };
    let kinds: Kinds = &[(AppType::Sonarr, "sonarr")];

    let failed = remove_left_over(&client, "cleanuparr", kinds, &discovery, "media").await;

    assert!(failed.is_empty());
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}
