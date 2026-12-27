use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use kube::Client;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::webhook::validation::{validate_media_stack, validate_spec};

#[derive(Clone)]
pub(super) struct WebhookState {
    pub(super) client: Client,
}

// --- Admission API types ---

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AdmissionReview {
    api_version: String,
    kind: String,
    request: Option<AdmissionRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AdmissionRequest {
    uid: String,
    #[serde(default)]
    operation: String,
    #[serde(default)]
    namespace: String,
    object: serde_json::Value,
    #[serde(default)]
    old_object: Option<serde_json::Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AdmissionReviewResponse {
    api_version: String,
    kind: String,
    response: AdmissionResponse,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AdmissionResponse {
    uid: String,
    allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<AdmissionStatus>,
}

#[derive(Serialize)]
struct AdmissionStatus {
    message: String,
}

pub(super) async fn validate_handler(
    State(_state): State<Arc<WebhookState>>,
    Json(review): Json<AdmissionReview>,
) -> impl IntoResponse {
    let request = match review.request {
        Some(req) => req,
        None => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": "missing request"})),
            );
        }
    };

    let uid = request.uid.clone();
    let old_object = request.old_object.as_ref();
    let validation_result = if request.object["kind"] == "MediaStack" {
        validate_media_stack(&request.object, old_object)
    } else {
        validate_spec(
            &request.object,
            old_object,
            &request.operation,
            &request.namespace,
            &_state.client,
        )
        .await
    };

    let response = AdmissionReviewResponse {
        api_version: review.api_version,
        kind: review.kind,
        response: match validation_result {
            Ok(()) => AdmissionResponse {
                uid,
                allowed: true,
                status: None,
            },
            Err(msg) => {
                warn!(%msg, "admission rejected");
                AdmissionResponse {
                    uid,
                    allowed: false,
                    status: Some(AdmissionStatus { message: msg }),
                }
            }
        },
    };

    (
        StatusCode::OK,
        Json(serde_json::to_value(response).unwrap()),
    )
}

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;
