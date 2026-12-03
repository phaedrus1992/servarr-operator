//! Migration-advisory tests for an existing protected claim (#820).

use super::test_helpers::*;
use super::*;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn advises_migration_for_an_existing_claim_on_another_class() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let recorder = recorder_for(&client);
    let plan = servarr_resources::pvc::build_all(&protected_app(), Some("openebs-hostpath"))
        .expect("plan");

    mount_other_claims(&server).await;
    Mock::given(method("GET"))
        .and(path(
            "/apis/storage.k8s.io/v1/storageclasses/openebs-hostpath",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "apiVersion": "storage.k8s.io/v1",
            "kind": "StorageClass",
            "metadata": {"name": "openebs-hostpath"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "apiVersion": "v1",
            "kind": "PersistentVolumeClaim",
            "metadata": {
                "name": "media-cleanuparr-config",
                "namespace": "media"
            },
            "spec": {"storageClassName": "nfs-synology"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/apis/events.k8s.io/v1/namespaces/media/events"))
        .and(body_partial_json(serde_json::json!({
            "reason": "ConfigStorageMigrationAdvisory"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "apiVersion": "events.k8s.io/v1",
            "kind": "Event",
            "metadata": {"name": "advisory", "namespace": "media"},
            "reason": "ConfigStorageMigrationAdvisory"
        })))
        .mount(&server)
        .await;

    let condition = apply(PvcApplyRequest {
        client: &client,
        ns: "media",
        plan,
        recorder: &recorder,
        obj_ref: &obj_ref(),
        now: NOW,
    })
    .await
    .expect("apply")
    .expect("condition");

    assert_eq!(condition.reason, "StorageClassMigrationRequired");
    assert_eq!(condition.status, "False");
    assert!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| r.url.path().ends_with("/events")),
        "the advisory event must be published"
    );
}

#[tokio::test]
async fn existing_claim_on_the_same_class_publishes_nothing() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let recorder = recorder_for(&client);
    let plan = servarr_resources::pvc::build_all(&protected_app(), Some("openebs-hostpath"))
        .expect("plan");

    mount_other_claims(&server).await;
    Mock::given(method("GET"))
        .and(path(
            "/apis/storage.k8s.io/v1/storageclasses/openebs-hostpath",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "apiVersion": "storage.k8s.io/v1",
            "kind": "StorageClass",
            "metadata": {"name": "openebs-hostpath"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "apiVersion": "v1",
            "kind": "PersistentVolumeClaim",
            "metadata": {
                "name": "media-cleanuparr-config",
                "namespace": "media"
            },
            "spec": {"storageClassName": "openebs-hostpath"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/apis/events.k8s.io/v1/namespaces/media/events"))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;

    let condition = apply(PvcApplyRequest {
        client: &client,
        ns: "media",
        plan,
        recorder: &recorder,
        obj_ref: &obj_ref(),
        now: NOW,
    })
    .await
    .expect("apply");

    assert!(condition.is_none());
}
