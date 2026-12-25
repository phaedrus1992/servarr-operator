use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::json;

use super::{AdmissionRequest, AdmissionReview, WebhookState, validate_handler};
use crate::testutils::build_mock_client;

fn review_with(request: Option<AdmissionRequest>) -> AdmissionReview {
    AdmissionReview {
        api_version: "admission.k8s.io/v1".to_string(),
        kind: "AdmissionReview".to_string(),
        request,
    }
}

fn request_with(object: serde_json::Value, operation: &str) -> AdmissionRequest {
    AdmissionRequest {
        uid: "test-uid".to_string(),
        operation: operation.to_string(),
        namespace: String::new(),
        object,
        old_object: None,
    }
}

// Drives the handler directly and returns the HTTP status plus the parsed JSON body.
// The UPDATE operation skips the duplicate-instance check, so the client is never dialed.
async fn call_handler(review: AdmissionReview) -> (StatusCode, serde_json::Value) {
    let client = build_mock_client("http://127.0.0.1:1").await;
    let state = Arc::new(WebhookState { client });
    let response = validate_handler(State(state), Json(review))
        .await
        .into_response();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1_048_576)
        .await
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    (status, parsed)
}

#[tokio::test]
async fn missing_request_returns_bad_request() {
    let (status, body) = call_handler(review_with(None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("missing request"));
}

#[tokio::test]
async fn valid_spec_on_update_is_allowed() {
    let object = json!({ "spec": { "app": "Sonarr" } });
    let (status, body) = call_handler(review_with(Some(request_with(object, "UPDATE")))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["response"]["allowed"], json!(true));
    assert_eq!(body["response"]["uid"], json!("test-uid"));
    assert!(body["response"]["status"].is_null());
}

#[tokio::test]
async fn invalid_spec_is_denied_with_message() {
    // A missing "spec" field fails validate_spec before any API call.
    let object = json!({});
    let (status, body) = call_handler(review_with(Some(request_with(object, "UPDATE")))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["response"]["allowed"], json!(false));
    let message = body["response"]["status"]["message"].as_str().unwrap();
    assert!(message.contains("missing spec"), "got: {message}");
}

#[tokio::test]
async fn a_media_stack_goes_to_the_stack_check() {
    let object = json!({
        "kind": "MediaStack",
        "spec": { "nfs": { "storageSize": "lots" }, "apps": [] }
    });
    let (_, body) = call_handler(review_with(Some(request_with(object, "UPDATE")))).await;
    let message = body["response"]["status"]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(message.contains("nfs.storageSize"), "{body}");
}
