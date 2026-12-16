use super::fake::{CLIENT_ID, Fake, SECTIONS};
use super::*;
use serde_json::json;
use servarr_crds::{ApiHealthCheckSpec, ServarrAppSpec};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const URL: &str =
    "https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist";

type Flag = (&'static str, fn(&mut CleanuparrConfig));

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
        .filter(|r| matches!(r.method.as_str(), "PUT" | "POST"))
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
            .contains("no saved Transmission download client with this name")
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

// ---- cleanup rules (#971) ----

fn only_rules(extra: Value) -> CleanuparrConfig {
    let mut value = json!({
        "queueCleanerEnabled": true,
        "downloadCleanerEnabled": true,
        "orphanedFilesEnabled": false,
        "contentBlockerEnabled": false
    });
    value
        .as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("object").clone());
    serde_json::from_value(value).expect("config")
}

fn names_of(list: &super::fake::Shared) -> Vec<String> {
    list.lock()
        .expect("lock")
        .as_array()
        .expect("array")
        .iter()
        .map(|r| r["name"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[tokio::test]
async fn a_fresh_install_makes_the_default_rules_and_the_failed_import_settings() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig::default();

    run_case(&server, &cfg).await.expect("applied");

    assert_eq!(names_of(&fake.stall), ["operator-stall"]);
    assert_eq!(names_of(&fake.slow), ["operator-slow"]);
    let queue = fake.queue.lock().expect("lock").clone();
    assert_eq!(queue["failedImport"]["maxStrikes"], 12);
    assert_eq!(queue["downloadingMetadataMaxStrikes"], 12);
    assert_eq!(queue["enabled"], true);
    assert_eq!(queue["extra"], json!({"keep": [1]}), "unowned fields stay");
}

#[tokio::test]
async fn the_queue_settings_are_written_before_the_queue_cleaner_is_enabled() {
    let server = MockServer::start().await;
    Fake::new().mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    run_case(&server, &CleanuparrConfig::default())
        .await
        .expect("applied");

    let queue: Vec<Value> = puts(&server)
        .await
        .into_iter()
        .filter(|(p, _)| p.ends_with("/queue_cleaner"))
        .map(|(_, b)| b)
        .collect();
    assert_eq!(queue.len(), 2);
    assert_eq!(queue[0]["enabled"], false);
    assert_eq!(queue[0]["failedImport"]["maxStrikes"], 12);
    assert_eq!(queue[1]["enabled"], true);
    assert_eq!(
        queue[1]["failedImport"]["maxStrikes"], 12,
        "the enable write keeps the settings"
    );
}

#[tokio::test]
async fn a_second_run_with_every_rule_type_writes_nothing() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = only_rules(json!({
        "downloadCleaner": {
            "seedingRules": [{"transmissionRef": "transmission", "name": "tv", "categories": ["tv-sonarr"]}],
            "deadTorrents": [{"transmissionRef": "transmission", "categories": ["tv-sonarr"]}],
            "unlinked": [{"transmissionRef": "transmission", "categories": ["tv-sonarr"]}]
        },
        "arrFailedImportMaxStrikes": {"sonarr": 12, "radarr": 0}
    }));

    run_case(&server, &cfg).await.expect("first");
    assert_eq!(names_of(&fake.seeding), ["tv"]);
    let download = fake.download.lock().expect("lock").clone();
    assert_eq!(
        download["clients"][0]["deadTorrentConfig"]["maxStrikes"],
        24
    );
    assert_eq!(
        download["clients"][0]["unlinkedConfig"]["targetCategory"],
        "cleanuparr-unlinked"
    );
    assert_eq!(fake.strikes.lock().expect("lock")["sonarr"], 12);
    assert_eq!(fake.strikes.lock().expect("lock")["radarr"], 0);
    let before = puts(&server).await.len();

    run_case(&server, &cfg).await.expect("second");

    assert_eq!(puts(&server).await.len(), before);
}

#[tokio::test]
async fn a_seeding_rule_that_differs_is_updated_in_place() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    *fake.seeding.lock().expect("lock") = json!([{
        "id": "5a1c0000-0000-0000-0000-000000000001", "name": "tv", "categories": ["tv-sonarr"], "privacyType": "Public",
        "maxRatio": 1, "minSeedTime": 0, "maxSeedTime": 168, "deleteSourceFiles": true,
        "priority": 4, "tagsAny": ["keep"]
    }]);
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = only_rules(json!({"downloadCleaner": {"seedingRules": [
        {"transmissionRef": "transmission", "name": "tv", "categories": ["tv-sonarr"]}]}}));

    run_case(&server, &cfg).await.expect("applied");

    let rules = fake.seeding.lock().expect("lock").clone();
    assert_eq!(rules.as_array().expect("array").len(), 1, "no second rule");
    assert_eq!(rules[0]["maxRatio"], 2.0);
    assert_eq!(rules[0]["priority"], 4);
    assert_eq!(rules[0]["tagsAny"], json!(["keep"]));
}

#[tokio::test]
async fn an_empty_rule_list_makes_no_queue_rule() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = only_rules(json!({"queueCleaner": {"stallRules": [], "slowRules": []}}));

    run_case(&server, &cfg).await.expect("applied");

    assert!(names_of(&fake.stall).is_empty());
    assert!(names_of(&fake.slow).is_empty());
}

#[tokio::test]
async fn a_turned_off_queue_cleaner_gets_no_rules() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = CleanuparrConfig {
        queue_cleaner_enabled: false,
        ..CleanuparrConfig::default()
    };

    run_case(&server, &cfg).await.expect("applied");

    assert!(names_of(&fake.stall).is_empty());
    assert!(fake.queue.lock().expect("lock")["failedImport"].is_null());
}

#[tokio::test]
async fn a_rule_for_an_unknown_client_needs_configuration_and_writes_nothing_else() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let cfg = only_rules(json!({"downloadCleaner": {"deadTorrents": [
        {"transmissionRef": "gone", "categories": ["tv"]}]}}));

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert!(result.expect_err("failure").message.contains("gone"));
    assert!(puts(&server).await.is_empty());
}

#[tokio::test]
async fn no_rule_is_written_while_a_prerequisite_is_missing() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.clients = json!({"clients": []});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "PrerequisiteMissing");
    assert!(puts(&server).await.is_empty(), "no PUT and no POST");
}

#[tokio::test]
async fn a_rejected_rule_write_names_the_rule_and_stops_before_enabling() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.rule_status = 400;
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ApplyFailed");
    let message = result.expect_err("failure").message;
    assert!(message.contains("stallRule/operator-stall"), "{message}");
    assert!(
        !plan::is_enabled(&fake.queue.lock().expect("lock")),
        "enabling did not start"
    );
}

#[tokio::test]
async fn rules_that_do_not_stick_fail_the_readback_and_name_the_rules() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.ignore_puts = true;
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ReadbackMismatch");
    let message = result.expect_err("failure").message;
    assert!(message.contains("stallRule/operator-stall"), "{message}");
    assert!(message.contains("queueCleaner settings"), "{message}");
}

fn saved(id: &str, name: &str) -> servarr_api::SavedDownloadClient {
    serde_json::from_value(json!({
        "id": id, "name": name, "typeName": "Transmission", "enabled": true
    }))
    .expect("saved client")
}

#[test]
fn a_client_is_found_by_its_saved_id_and_the_name_is_the_fallback() {
    let ids = std::collections::BTreeMap::from([("alias".to_owned(), "id-1".to_owned())]);
    let clients = [saved("id-1", "first"), saved("id-2", "second")];
    let by_id = super::rule_sync::find_client(&ids, &clients, "alias").expect("lookup");
    assert_eq!(by_id.as_deref(), Some("id-1"));
    let by_name = super::rule_sync::find_client(&ids, &clients, "second").expect("lookup");
    assert_eq!(by_name.as_deref(), Some("id-2"));
    let stale = std::collections::BTreeMap::from([("alias".to_owned(), "gone".to_owned())]);
    let none = super::rule_sync::find_client(&stale, &clients, "alias").expect("lookup");
    assert_eq!(none, None, "a saved id that Cleanuparr lost is not a match");
}

#[tokio::test]
async fn a_rule_list_that_is_not_a_list_stops_the_run_before_any_write() {
    let server = MockServer::start().await;
    let fake = Fake::new();
    *fake.stall.lock().expect("lock") = json!({"rules": []});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ReadFailed");
    assert!(puts(&server).await.is_empty(), "no copy of a rule is made");
}
