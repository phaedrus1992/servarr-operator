//! Apply-path tests for the PVC claims (#820).

use super::test_helpers::*;
use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn refuses_a_protected_config_claim_with_no_class() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let recorder = Recorder::new(
        client.clone(),
        kube::runtime::events::Reporter {
            controller: "test-controller".into(),
            instance: None,
        },
    );
    let app = protected_app();
    let plan = servarr_resources::pvc::build_all(&app, None).expect("plan");
    mount_other_claims(&server).await;
    Mock::given(method("GET"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(not_found()))
        .mount(&server)
        .await;

    let condition = apply(PvcApplyRequest {
        client: &client,
        ns: "media",
        plan,
        recorder: &recorder,
        obj_ref: &obj_ref(),
        now: "2026-01-01T00:00:00Z",
    })
    .await
    .expect("apply")
    .expect("condition");

    assert_eq!(condition.reason, "StorageClassRequired");
    assert_eq!(condition.status, "False");
    let seen: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect();
    assert!(
        !seen
            .iter()
            .any(|r| r.starts_with("PATCH ") && r.contains("media-cleanuparr-config")),
        "the refused claim must not be created: {seen:?}"
    );
}

#[tokio::test]
async fn reports_a_missing_storage_class_and_creates_nothing() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let recorder = Recorder::new(
        client.clone(),
        kube::runtime::events::Reporter {
            controller: "test-controller".into(),
            instance: None,
        },
    );
    let app = protected_app();
    let plan = servarr_resources::pvc::build_all(&app, Some("gone-class")).expect("plan");
    mount_other_claims(&server).await;

    Mock::given(method("GET"))
        .and(path("/apis/storage.k8s.io/v1/storageclasses/gone-class"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "kind": "Status",
            "apiVersion": "v1",
            "status": "Failure",
            "reason": "NotFound",
            "code": 404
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

    let condition = apply(PvcApplyRequest {
        client: &client,
        ns: "media",
        plan,
        recorder: &recorder,
        obj_ref: &obj_ref(),
        now: "2026-01-01T00:00:00Z",
    })
    .await
    .expect("apply")
    .expect("condition");

    assert_eq!(condition.reason, "StorageClassNotFound");
}

#[tokio::test]
async fn a_permission_denied_class_read_is_unknown() {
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
        .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
            "kind": "Status",
            "apiVersion": "v1",
            "status": "Failure",
            "reason": "Forbidden",
            "code": 403
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(not_found()))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "apiVersion": "v1",
            "kind": "PersistentVolumeClaim",
            "metadata": {
                "name": "media-cleanuparr-config",
                "namespace": "media"
            }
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

    assert_eq!(condition.reason, "StorageClassCheckFailed");
    assert_eq!(condition.status, "Unknown");
    let seen: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect();
    assert!(
        seen.iter()
            .any(|r| r.starts_with("PATCH ") && r.contains("media-cleanuparr-config")),
        "an unreadable class must not block claim creation: {seen:?}"
    );
}

#[tokio::test]
async fn a_blocked_config_claim_does_not_stop_the_other_claims() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let recorder = recorder_for(&client);
    // No operator default and no opt-in: the config claim is refused.
    let plan = servarr_resources::pvc::build_all(&protected_app(), None).expect("plan");

    Mock::given(method("GET"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(not_found()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-downloads",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(not_found()))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-downloads",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "apiVersion": "v1",
            "kind": "PersistentVolumeClaim",
            "metadata": {
                "name": "media-cleanuparr-downloads",
                "namespace": "media"
            }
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

    assert_eq!(condition.reason, "StorageClassRequired");
    let seen: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect();
    assert!(
        seen.iter()
            .any(|r| r.starts_with("PATCH ") && r.contains("media-cleanuparr-downloads")),
        "the resolvable claim must still be created: {seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|r| r.starts_with("PATCH ") && r.contains("media-cleanuparr-config")),
        "the refused claim must not be created: {seen:?}"
    );
}

#[tokio::test]
async fn a_refused_apply_names_the_claim() {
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
        .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
            "kind": "Status", "apiVersion": "v1", "status": "Failure",
            "reason": "Forbidden", "code": 403
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(not_found()))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
            "kind": "Status", "apiVersion": "v1", "status": "Failure",
            "reason": "Invalid", "code": 422
        })))
        .mount(&server)
        .await;

    let error = apply(PvcApplyRequest {
        client: &client,
        ns: "media",
        plan,
        recorder: &recorder,
        obj_ref: &obj_ref(),
        now: NOW,
    })
    .await
    .expect_err("the apply is refused");

    let summary = error.public_summary();
    assert!(
        summary.starts_with("cannot apply PersistentVolumeClaim "),
        "{summary}"
    );
}
