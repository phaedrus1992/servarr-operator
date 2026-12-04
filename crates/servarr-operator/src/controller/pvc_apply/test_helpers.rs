//! Shared fixtures for the `pvc_apply` tests.

use super::*;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::{AppType, PersistenceSpec, PvcVolume, ServarrApp, ServarrAppSpec};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub(super) fn protected_app() -> ServarrApp {
    let mut app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("media-cleanuparr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-820".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Cleanuparr,
            ..Default::default()
        },
        status: None,
    };
    app.spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "config".into(),
            mount_path: "/config".into(),
            size: "1Gi".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    app
}

pub(super) const NOW: &str = "2026-01-01T00:00:00Z";

pub(super) fn recorder_for(client: &Client) -> Recorder {
    Recorder::new(
        client.clone(),
        kube::runtime::events::Reporter {
            controller: "test-controller".into(),
            instance: None,
        },
    )
}

pub(super) fn not_found() -> serde_json::Value {
    serde_json::json!({
        "kind": "Status",
        "apiVersion": "v1",
        "status": "Failure",
        "reason": "NotFound",
        "code": 404
    })
}

/// The default persistence set for these apps also carries a `downloads` claim. Give it a
/// discoverable 404 and a successful create so the test only exercises the config claim.
pub(super) async fn mount_other_claims(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path(
            "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-downloads",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(not_found()))
        .mount(server)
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
        .mount(server)
        .await;
}

pub(super) fn obj_ref() -> ObjectReference {
    ObjectReference {
        kind: Some("ServarrApp".into()),
        name: Some("media-cleanuparr".into()),
        namespace: Some("media".into()),
        uid: Some("app-uid-1".into()),
        ..Default::default()
    }
}

/// Answer the cluster-scoped StorageClass read with a class that exists.
pub(super) async fn mount_class_present(server: &MockServer, name: &str) {
    Mock::given(method("GET"))
        .and(path(format!(
            "/apis/storage.k8s.io/v1/storageclasses/{name}"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "apiVersion": "storage.k8s.io/v1",
            "kind": "StorageClass",
            "metadata": {"name": name}
        })))
        .mount(server)
        .await;
}
