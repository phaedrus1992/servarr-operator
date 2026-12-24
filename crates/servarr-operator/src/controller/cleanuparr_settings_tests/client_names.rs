//! Tests for how an `orphanedFiles` entry finds its download client.

use super::*;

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
            .contains("more than one saved Transmission download client")
    );
    assert!(!wrote(&server, "orphaned-files-config").await);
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

#[tokio::test]
async fn a_duplicate_client_name_is_reported_when_the_scans_are_off() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.clients = json!({"clients": [
        {"id": CLIENT_ID, "name": "transmission", "typeName": "Transmission", "enabled": true},
        {"id": "abc", "name": "transmission", "typeName": "Transmission", "enabled": true}
    ]});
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

    let result = run_case(&server, &cfg).await;

    let failure = result.expect_err("the scan cannot be turned off");
    assert!(
        failure.message.contains("more than one"),
        "{}",
        failure.message
    );
}

#[tokio::test]
async fn a_disabled_download_cleaner_ignores_a_duplicate_client_name() {
    let server = MockServer::start().await;
    let mut fake = Fake::new();
    fake.clients = json!({"clients": [
        {"id": CLIENT_ID, "name": "transmission", "typeName": "Transmission", "enabled": true},
        {"id": "abc", "name": "transmission", "typeName": "Transmission", "enabled": true}
    ]});
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    let mut cfg: CleanuparrConfig = serde_json::from_value(json!({"downloadCleaner": {
        "seedingRules": [{"transmissionRef": "transmission", "name": "r", "categories": ["tv"]}]
    }}))
    .expect("config");
    cfg.download_cleaner_enabled = false;

    let result = run_case(&server, &cfg).await;

    assert!(result.is_ok(), "{:?}", result.map_err(|f| f.message));
}
