//! Tests for claims that already exist, and for non-protected claims (#820).

use super::test_helpers::*;
use super::*;
use servarr_crds::{PersistenceSpec, PvcVolume};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn creates_a_claim_when_the_class_exists() {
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
            },
            "spec": {"storageClassName": "openebs-hostpath"}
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
    .expect("apply");

    assert!(condition.is_none(), "a resolved class reports nothing");
}

#[tokio::test]
async fn an_existing_claim_survives_a_deleted_storage_class() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let recorder = recorder_for(&client);
    let plan =
        servarr_resources::pvc::build_all(&protected_app(), Some("gone-class")).expect("plan");

    // The config claim already exists, so its class is never read.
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
            "spec": {"storageClassName": "gone-class"}
        })))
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
    Mock::given(method("POST"))
        .and(path("/apis/events.k8s.io/v1/namespaces/media/events"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "apiVersion": "events.k8s.io/v1",
            "kind": "Event",
            "metadata": {"name": "advisory", "namespace": "media"}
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
    .expect("apply");

    assert!(
        condition.is_none(),
        "an existing bound claim must not report a missing class"
    );
}

#[tokio::test]
async fn an_existing_refused_claim_reports_no_problem() {
    // The app got its config claim under an operator default that has since been removed.
    // The claim still works, so dropping the setting must not report the app as broken.
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let recorder = recorder_for(&client);
    let plan = servarr_resources::pvc::build_all(&protected_app(), None).expect("plan");

    mount_other_claims(&server).await;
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

    assert!(
        condition.is_none(),
        "a refused volume whose claim exists is healthy"
    );
}

#[tokio::test]
async fn a_non_protected_claim_is_not_class_checked() {
    // Only a protected config claim feeds `ConfigStorageReady`. Every other volume keeps the
    // historical behavior: the claim is created with whatever class the spec names (#820).
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let recorder = recorder_for(&client);
    let mut app = protected_app();
    app.spec.persistence = Some(PersistenceSpec {
        volumes: vec![
            PvcVolume {
                name: "config".into(),
                mount_path: "/config".into(),
                allow_cluster_default: true,
                ..Default::default()
            },
            PvcVolume {
                name: "downloads".into(),
                mount_path: "/downloads".into(),
                storage_class: "not-a-real-class".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let plan = servarr_resources::pvc::build_all(&app, None).expect("plan");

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
            }
        })))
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
    .expect("apply");

    assert!(condition.is_none());
    let seen: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect();
    assert!(
        !seen.iter().any(|r| r.contains("/storageclasses/")),
        "a non-protected claim must not be class-checked: {seen:?}"
    );
    assert!(
        seen.iter()
            .any(|r| r.starts_with("PATCH ") && r.contains("media-cleanuparr-downloads")),
        "the claim must still be created: {seen:?}"
    );
}
