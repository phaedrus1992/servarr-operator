use super::*;
use serde_json::json;
use servarr_crds::{ApiHealthCheckSpec, ServarrAppSpec};
use std::sync::{Arc, Mutex};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const URL: &str =
    "https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist";
const CLIENT_ID: &str = "0b5c1b0e-2f0a-4c1c-9a36-3f3b0a3f6a11";
const SECTIONS: [&str; 3] = ["queue_cleaner", "download_cleaner", "malware_blocker"];

type Shared = Arc<Mutex<Value>>;
type Flag = (&'static str, fn(&mut CleanuparrConfig));

struct Get(Shared);
impl Respond for Get {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(self.0.lock().expect("lock").clone())
    }
}

/// A PUT that stores the body, or answers with `status` and stores nothing.
struct Put {
    state: Shared,
    status: u16,
    store: bool,
}
impl Respond for Put {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if self.store && self.status == 200 {
            let body: Value = serde_json::from_slice(&request.body).expect("json body");
            *self.state.lock().expect("lock") = body;
        }
        ResponseTemplate::new(self.status).set_body_json(json!({"message": "x"}))
    }
}

struct OrphanedPut(Shared, bool);
impl Respond for OrphanedPut {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let id = request
            .url
            .path()
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let body: Value = serde_json::from_slice(&request.body).expect("json body");
        let mut state = self.0.lock().expect("lock");
        if !self.1 {
            return ResponseTemplate::new(200).set_body_json(body);
        }
        if let Some(clients) = state["clients"].as_array_mut() {
            for c in clients.iter_mut().filter(|c| c["downloadClientId"] == id) {
                c["orphanedFilesConfig"] = body.clone();
            }
        }
        ResponseTemplate::new(200).set_body_json(body)
    }
}

/// The state of the fake Cleanuparr, and the faults it injects.
struct Fake {
    queue: Shared,
    download: Shared,
    malware: Shared,
    clients: Value,
    arr: bool,
    put_status: Option<(&'static str, u16)>,
    ignore_puts: bool,
}

impl Fake {
    fn new() -> Self {
        let on = |v: Value| Arc::new(Mutex::new(v));
        Self {
            queue: on(
                json!({"enabled": false, "cronExpression": "0 0/5 * * * ?", "extra": {"keep": [1]}}),
            ),
            download: on(
                json!({"enabled": false, "ignoredDownloads": ["x"], "clients": [
                    {"downloadClientId": CLIENT_ID, "downloadClientName": "transmission", "orphanedFilesConfig": null}
                ]}),
            ),
            malware: on(json!({"enabled": false, "deletePrivate": true,
                "sonarr": {"enabled": false, "blocklistType": "Whitelist", "blocklistPath": null},
                "radarr": {"enabled": false, "blocklistType": "Whitelist", "blocklistPath": null},
                "lidarr": {"enabled": false, "blocklistType": "Whitelist", "blocklistPath": "keep"}})),
            clients: json!({"clients": [{"id": CLIENT_ID, "name": "transmission", "typeName": "Transmission", "enabled": true}]}),
            arr: true,
            put_status: None,
            ignore_puts: false,
        }
    }

    fn state(&self, route: &str) -> Shared {
        match route {
            "queue_cleaner" => self.queue.clone(),
            "download_cleaner" => self.download.clone(),
            _ => self.malware.clone(),
        }
    }

    async fn mount(&self, server: &MockServer) {
        for route in SECTIONS {
            let url = format!("/api/configuration/{route}");
            Mock::given(method("GET"))
                .and(path(url.clone()))
                .respond_with(Get(self.state(route)))
                .mount(server)
                .await;
            let status = self
                .put_status
                .filter(|(r, _)| *r == route)
                .map_or(200, |(_, s)| s);
            Mock::given(method("PUT"))
                .and(path(url))
                .respond_with(Put {
                    state: self.state(route),
                    status,
                    store: !self.ignore_puts,
                })
                .mount(server)
                .await;
        }
        Mock::given(method("PUT"))
            .and(path_regex("^/api/orphaned-files-config/.+$"))
            .respond_with(OrphanedPut(self.download.clone(), !self.ignore_puts))
            .mount(server)
            .await;
        let saved = ResponseTemplate::new(200).set_body_json(self.clients.clone());
        Mock::given(method("GET"))
            .and(path("/api/configuration/download_client"))
            .respond_with(saved)
            .mount(server)
            .await;
        for kind in ARR_KINDS_FOR_TEST {
            let instances = if self.arr && kind == "sonarr" {
                json!([{"name": "Sonarr"}])
            } else {
                json!([])
            };
            Mock::given(method("GET"))
                .and(path(format!("/api/configuration/{kind}")))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({"instances": instances})),
                )
                .mount(server)
                .await;
        }
    }
}

const ARR_KINDS_FOR_TEST: [&str; 3] = ["sonarr", "radarr", "lidarr"];

fn list(items: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "List", "metadata": {}, "items": items})
}

/// The cluster side: no download-client map, no CronJob, and the given apps.
async fn mount_cluster(server: &MockServer, cron: Value, apps: &[ServarrApp]) {
    let get = |route: &str, body: Value| {
        Mock::given(method("GET"))
            .and(path(route.to_owned()))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
    };
    get("/api/v1/namespaces/media/configmaps", list(json!([])))
        .mount(server)
        .await;
    get("/apis/batch/v1/namespaces/media/cronjobs", list(cron))
        .mount(server)
        .await;
    get(
        "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps",
        list(json!(apps)),
    )
    .mount(server)
    .await;
}

fn app(cfg: CleanuparrConfig) -> ServarrApp {
    let mut app = ServarrApp::new(
        "cleanuparr",
        ServarrAppSpec {
            app: AppType::Cleanuparr,
            app_config: Some(AppConfig::Cleanuparr(cfg)),
            api_key_secret: Some("cleanuparr-key".into()),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-cleanuparr".into());
    app
}

fn orphaned(paths: &[&str], quarantine: &str) -> CleanuparrOrphanedFiles {
    CleanuparrOrphanedFiles {
        transmission_ref: "transmission".into(),
        scan_directories: paths.iter().map(ToString::to_string).collect(),
        orphaned_directory: quarantine.into(),
        exclude_patterns: vec![],
        min_file_age_hours: 24,
        purge_after_hours: None,
    }
}

async fn run_case(server: &MockServer, cfg: &CleanuparrConfig) -> Result<String, Failure> {
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let api = CleanuparrClient::new(&server.uri(), "key").expect("api");
    reconcile(&client, &app(cfg.clone()), cfg, &api).await
}

async fn puts(server: &MockServer) -> Vec<(String, Value)> {
    server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .filter(|r| r.method.as_str() == "PUT")
        .map(|r| {
            (
                r.url.path().to_owned(),
                serde_json::from_slice(&r.body).unwrap_or(Value::Null),
            )
        })
        .collect()
}

fn reason(result: &Result<String, Failure>) -> &'static str {
    result.as_ref().expect_err("a failure").reason
}

#[tokio::test]
async fn a_fresh_install_turns_all_features_on_and_keeps_unknown_fields() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig::default();

    let summary = run_case(&server, &cfg).await.expect("applied");

    assert!(
        summary.contains("queueCleaner: configured on, effective on"),
        "{summary}"
    );
    assert!(plan::is_enabled(&fake.queue.lock().expect("lock")));
    assert!(plan::is_enabled(&fake.download.lock().expect("lock")));
    let malware = fake.malware.lock().expect("lock").clone();
    assert!(plan::is_enabled(&malware) && plan::has_blocklist(&malware, URL));
    assert_eq!(malware["deletePrivate"], true, "unknown fields stay");
    assert_eq!(
        malware["lidarr"]["blocklistPath"], "keep",
        "Lidarr is not touched"
    );
    assert_eq!(
        fake.queue.lock().expect("lock")["extra"],
        json!({"keep": [1]})
    );
    assert_eq!(
        fake.download.lock().expect("lock")["ignoredDownloads"],
        json!(["x"])
    );
}

#[tokio::test]
async fn the_blocklist_is_written_before_the_blocker_is_enabled() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    run_case(&server, &CleanuparrConfig::default())
        .await
        .expect("applied");

    let malware: Vec<Value> = puts(&server)
        .await
        .into_iter()
        .filter(|(p, _)| p.ends_with("malware_blocker"))
        .map(|(_, b)| b)
        .collect();
    assert_eq!(malware.len(), 2);
    assert_eq!(
        malware[0]["enabled"], false,
        "the first write keeps the blocker off"
    );
    assert_eq!(malware[0]["sonarr"]["blocklistPath"], URL);
    assert_eq!(malware[1]["enabled"], true);
}

#[tokio::test]
async fn a_second_run_writes_nothing() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig::default();
    run_case(&server, &cfg).await.expect("first");
    let before = puts(&server).await.len();

    run_case(&server, &cfg).await.expect("second");

    assert_eq!(puts(&server).await.len(), before);
}

#[tokio::test]
async fn each_false_flag_keeps_its_feature_off() {
    let flags: [Flag; 3] = [
        ("queue_cleaner", |c| c.queue_cleaner_enabled = false),
        ("download_cleaner", |c| c.download_cleaner_enabled = false),
        ("malware_blocker", |c| c.content_blocker_enabled = false),
    ];
    for (route, set_off) in flags {
        let server = MockServer::start().await;
        let fake = Fake::new();
        fake.mount(&server).await;
        mount_cluster(&server, json!([]), &[]).await;
        let mut cfg = CleanuparrConfig::default();
        set_off(&mut cfg);

        run_case(&server, &cfg).await.expect("applied");

        for section in SECTIONS {
            let on = plan::is_enabled(&fake.state(section).lock().expect("lock"));
            assert_eq!(on, section != route, "{route} off -> {section}");
        }
    }
}

#[tokio::test]
async fn an_explicit_disable_is_written_even_when_a_prerequisite_is_missing() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.clients = json!({"clients": []});
    *fake.queue.lock().expect("lock") = json!({"enabled": true});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        queue_cleaner_enabled: false,
        ..Default::default()
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "PrerequisiteMissing");
    assert!(!plan::is_enabled(&fake.queue.lock().expect("lock")));
    assert!(
        !plan::is_enabled(&fake.download.lock().expect("lock")),
        "nothing else is enabled"
    );
}

#[tokio::test]
async fn no_download_client_means_no_enabling_write() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.clients = json!({"clients": []});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "PrerequisiteMissing");
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn no_arr_instance_means_no_enabling_write() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.arr = false;
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "PrerequisiteMissing");
    assert!(puts(&server).await.is_empty());
}

fn cron(suspend: bool) -> Value {
    json!([{"metadata": {"name": "download-cleanup"}, "spec": {"schedule": "0 1 * * *", "suspend": suspend, "jobTemplate": {"spec": {"template": {"spec": {"containers": []}}}}}}])
}

#[tokio::test]
async fn an_active_legacy_cronjob_blocks_every_enabling_write() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    mount_cluster(&server, cron(false), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "CompetingCleanupOwner");
    assert!(
        result
            .expect_err("failure")
            .message
            .contains("download-cleanup")
    );
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn a_suspended_legacy_cronjob_is_not_a_conflict() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    mount_cluster(&server, cron(true), &[]).await;

    run_case(&server, &CleanuparrConfig::default())
        .await
        .expect("applied");
}

#[tokio::test]
async fn transmission_orphan_removal_is_a_competing_owner() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    let mut tx = ServarrApp::new(
        "transmission",
        ServarrAppSpec {
            app: AppType::Transmission,
            api_health_check: Some(ApiHealthCheckSpec {
                enabled: true,
                auto_remove_orphaned_torrents: true,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    tx.metadata.namespace = Some("media".into());
    mount_cluster(&server, json!([]), &[tx]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "CompetingCleanupOwner");
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn orphaned_files_are_written_for_the_named_client_and_enabled_last() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        orphaned_files: vec![orphaned(&["/downloads/complete"], "/downloads/.orphaned")],
        ..Default::default()
    };

    run_case(&server, &cfg).await.expect("applied");

    let writes: Vec<Value> = puts(&server)
        .await
        .into_iter()
        .filter(|(p, _)| p.contains("orphaned-files-config"))
        .map(|(_, b)| b)
        .collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0]["enabled"], false);
    assert_eq!(writes[1]["enabled"], true);
    assert_eq!(writes[1]["scanDirectories"], json!(["/downloads/complete"]));
    assert_eq!(writes[1]["minFileAgeHours"], 24);
    assert!(writes[1]["purgeAfterHours"].is_null());
}

#[tokio::test]
async fn an_entry_without_paths_needs_configuration_and_enables_nothing() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        orphaned_files: vec![orphaned(&[], "")],
        ..Default::default()
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn a_scan_root_outside_the_downloads_mount_is_refused() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        orphaned_files: vec![orphaned(&["/etc"], "/downloads/.orphaned")],
        ..Default::default()
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn an_entry_for_an_unknown_client_needs_configuration() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.clients = json!({"clients": [{"id": "abc", "name": "other", "typeName": "Transmission", "enabled": true}]});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        orphaned_files: vec![orphaned(&["/downloads/c"], "/downloads/.q")],
        ..Default::default()
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert!(
        result
            .expect_err("failure")
            .message
            .contains("transmission")
    );
}

#[tokio::test]
async fn a_failed_read_is_reported_and_writes_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/configuration/queue_cleaner"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ReadFailed");
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn malformed_json_is_a_read_failure() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/configuration/queue_cleaner"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    mount_cluster(&server, json!([]), &[]).await;

    assert_eq!(
        reason(&run_case(&server, &CleanuparrConfig::default()).await),
        "ReadFailed"
    );
}

#[tokio::test]
async fn a_rejected_write_names_the_section_and_stops_before_enabling() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.put_status = Some(("malware_blocker", 409));
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ApplyFailed");
    let message = result.expect_err("failure").message;
    assert!(message.contains("failed: [contentBlocker]"), "{message}");
    assert!(
        !plan::is_enabled(&fake.queue.lock().expect("lock")),
        "enabling did not start"
    );
}

#[tokio::test]
async fn a_write_that_does_not_stick_fails_the_readback() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.ignore_puts = true;
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ReadbackMismatch");
}

#[tokio::test]
async fn an_absent_cleanuparr_object_makes_no_request() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let mut legacy = app(CleanuparrConfig::default());
    legacy.spec.app_config = None;
    let bootstrap = cleanuparr_bootstrap::run(&client, &legacy, Some(&server.uri())).await;

    let condition = check(&client, &legacy, &bootstrap, Some(&server.uri())).await;

    assert!(condition.is_none());
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn an_unfinished_bootstrap_stops_all_writes() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let waiting = Outcome {
        condition: Some(Condition::fail(
            "BootstrapReady",
            "X",
            TenantSafeMessage::new("x"),
            "now",
        )),
        key_ready: false,
        retry: None,
    };

    let condition = check(&client, &app(CleanuparrConfig::default()), &waiting, None)
        .await
        .expect("condition");

    assert_eq!(condition.status, "False");
    assert_eq!(condition.reason, "WaitingForBootstrap");
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn invalid_config_is_refused_without_a_request() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let cfg = CleanuparrConfig {
        blocklist_url: "https://evil.example/list".into(),
        ..Default::default()
    };
    let ready = Outcome {
        condition: None,
        key_ready: true,
        retry: None,
    };

    let condition = check(&client, &app(cfg), &ready, Some(&server.uri()))
        .await
        .expect("condition");

    assert_eq!(condition.reason, "InvalidConfiguration");
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn a_blocker_that_stays_on_after_a_disable_fails_the_readback() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.ignore_puts = true;
    *fake.malware.lock().expect("lock") = json!({"enabled": true});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        queue_cleaner_enabled: false,
        download_cleaner_enabled: false,
        orphaned_files_enabled: false,
        content_blocker_enabled: false,
        ..Default::default()
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ReadbackMismatch");
}

#[tokio::test]
async fn one_scan_that_stays_on_after_a_disable_fails_the_readback() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.ignore_puts = true;
    *fake.download.lock().expect("lock") = json!({"enabled": false, "clients": [
        {"downloadClientId": CLIENT_ID, "orphanedFilesConfig": {
            "enabled": true, "scanDirectories": ["/downloads/c"], "orphanedDirectory": "/downloads/.q"}}
    ]});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        queue_cleaner_enabled: false,
        download_cleaner_enabled: false,
        orphaned_files_enabled: false,
        content_blocker_enabled: false,
        orphaned_files: vec![
            orphaned(&["/downloads/c"], "/downloads/.q"),
            orphaned(&["/downloads/d"], "/downloads/.r"),
        ],
        ..Default::default()
    };
    // The second entry has the same ref, so the webhook would refuse it; use one entry only.
    let cfg = CleanuparrConfig {
        orphaned_files: vec![cfg.orphaned_files[0].clone()],
        ..cfg
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ReadbackMismatch");
}

#[tokio::test]
async fn a_quarantine_outside_the_downloads_mount_is_refused() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        orphaned_files: vec![orphaned(&["/downloads/complete"], "/tmp/orphaned")],
        ..Default::default()
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert!(
        result
            .expect_err("failure")
            .message
            .contains("/tmp/orphaned")
    );
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn a_section_that_is_not_an_object_is_a_read_failure() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    *fake.queue.lock().expect("lock") = json!(null);
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ReadFailed");
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn two_clients_with_one_name_are_not_guessed() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.clients = json!({"clients": [
        {"id": CLIENT_ID, "name": "transmission", "typeName": "Transmission", "enabled": true},
        {"id": "abc", "name": "transmission", "typeName": "Transmission", "enabled": true}
    ]});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        orphaned_files: vec![orphaned(&["/downloads/c"], "/downloads/.q")],
        ..Default::default()
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert!(
        result
            .expect_err("failure")
            .message
            .contains("more than one")
    );
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn an_entry_that_matches_no_client_is_named_when_the_scans_are_off() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.clients = json!({"clients": []});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        queue_cleaner_enabled: false,
        download_cleaner_enabled: false,
        orphaned_files_enabled: false,
        content_blocker_enabled: false,
        orphaned_files: vec![orphaned(&["/downloads/c"], "/downloads/.q")],
        ..Default::default()
    };

    let summary = run_case(&server, &cfg).await.expect("applied");

    assert!(
        summary.contains("1 orphanedFiles entries match no download client"),
        "{summary}"
    );
}

fn key_secret(value: &str) -> Value {
    let secret = k8s_openapi::api::core::v1::Secret {
        metadata: kube::api::ObjectMeta {
            name: Some("cleanuparr-key".into()),
            ..Default::default()
        },
        data: Some(std::collections::BTreeMap::from([(
            "api-key".to_string(),
            k8s_openapi::ByteString(value.as_bytes().to_vec()),
        )])),
        ..Default::default()
    };
    serde_json::to_value(secret).expect("secret json")
}

fn ready() -> Outcome {
    Outcome {
        condition: None,
        key_ready: true,
        retry: None,
    }
}

#[tokio::test]
async fn check_reads_the_key_secret_and_applies_the_settings() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/media/secrets/cleanuparr-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(key_secret("key")))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;

    let condition = check(
        &client,
        &app(CleanuparrConfig::default()),
        &ready(),
        Some(&server.uri()),
    )
    .await
    .expect("condition");

    assert_eq!(condition.status, "True", "{}", condition.message);
    assert_eq!(condition.reason, "Applied");
    assert!(plan::is_enabled(&fake.queue.lock().expect("lock")));
}

#[tokio::test]
async fn check_reports_a_missing_key_secret_name_and_an_unreadable_secret() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let mut unnamed = app(CleanuparrConfig::default());
    unnamed.spec.api_key_secret = None;

    let condition = check(&client, &unnamed, &ready(), Some(&server.uri()))
        .await
        .expect("condition");
    assert_eq!(condition.reason, "ApiKeySecretMissing");

    let missing = json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404});
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/media/secrets/cleanuparr-key"))
        .respond_with(ResponseTemplate::new(404).set_body_json(missing))
        .mount(&server)
        .await;
    let condition = check(
        &client,
        &app(CleanuparrConfig::default()),
        &ready(),
        Some(&server.uri()),
    )
    .await
    .expect("condition");
    assert_eq!(condition.reason, "ApiKeyUnreadable");
    assert!(
        condition
            .message
            .starts_with("Cannot read the Cleanuparr API key")
    );
}
