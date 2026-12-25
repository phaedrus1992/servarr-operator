use k8s_openapi::api::core::v1::PersistentVolumeClaim;
use kube::api::Api;
use serde_json::json;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{DetachFailureCause, detach_pvc_owner_refs};

/// The API server answers 422 to the patch, and `owners` to the read that follows.
async fn detach_against(
    owners: serde_json::Value,
    uid: Option<&str>,
) -> Option<DetachFailureCause> {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "apiVersion": "v1", "kind": "Status", "metadata": {}, "status": "Failure",
            "message": "invalid", "reason": "Invalid", "code": 422
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "PersistentVolumeClaim",
            "metadata": { "name": "config", "namespace": "media", "ownerReferences": owners }
        })))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let api: Api<PersistentVolumeClaim> = Api::namespaced(client, "media");
    detach_pvc_owner_refs(&api, "stack", "child", uid, ["config"].into_iter()).await
}

#[tokio::test]
async fn a_claim_with_no_owner_counts_as_detached() {
    assert!(detach_against(json!([]), Some("child-uid")).await.is_none());
}

#[tokio::test]
async fn a_refused_patch_on_an_owned_claim_is_a_failure() {
    let owners = json!([{
        "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
        "name": "child", "uid": "child-uid"
    }]);

    assert!(detach_against(owners, Some("child-uid")).await.is_some());
}

#[tokio::test]
async fn a_child_with_no_uid_is_a_failure() {
    assert!(detach_against(json!([]), None).await.is_some());
}

#[tokio::test]
async fn a_detach_deletes_only_the_owner_reference_of_the_child() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "PersistentVolumeClaim",
            "metadata": { "name": "config", "namespace": "media" }
        })))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let api: Api<PersistentVolumeClaim> = Api::namespaced(client, "media");

    let uid = Some("child-uid");
    let failure = detach_pvc_owner_refs(&api, "stack", "child", uid, ["config"].into_iter()).await;

    assert!(failure.is_none());
    let requests = server.received_requests().await.unwrap_or_default();
    let body: serde_json::Value = requests[0].body_json().expect("a JSON patch");
    assert_eq!(
        body,
        json!({ "metadata": { "ownerReferences": [{ "$patch": "delete", "uid": "child-uid" }] } })
    );
}
