//! The RPC credentials of Transmission: set them, and check that the daemon asks for them.

use kube::ResourceExt;
use kube::runtime::events::{EventType, Recorder};
use servarr_api::{ApiError, TenantSafeMessage, TransmissionClient};
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};
use tracing::{info, warn};

use super::{TenantEvent, TransmissionAccess, publish_event, transmission_verify_client};

/// Enable RPC authentication, or confirm that the credentials work when it is already on.
pub(super) async fn sync_credentials(
    app: &ServarrApp,
    access: Option<&Result<TransmissionAccess, String>>,
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    let anonymous = TransmissionClient::new(base_url, None).map_err(|e| e.log_summary())?;
    // Transmission starts with authentication off when the image does not set it.
    match anonymous.session_set_auth(username, password).await {
        Ok(()) => {
            info!(app = %app.name_any(), "admin-credentials: Transmission RPC auth is now on");
            Ok(())
        }
        Err(ApiError::ApiResponse { status: 401, .. }) => {
            let client = transmission_verify_client(access, base_url, username, password)
                .map_err(|e| e.log_summary())?;
            client
                .session_get()
                .await
                .map(|_| ())
                .map_err(|e| e.log_summary())
        }
        Err(e) => {
            warn!(app = %app.name_any(), error = %e.log_summary(), "admin-credentials: Transmission session-set failed");
            Err(e.log_summary())
        }
    }
}

/// The condition that one request without credentials leads to.
fn condition(answer: Result<(), ApiError>, now: &str) -> Condition {
    let kind = condition_types::RPC_AUTH_ENFORCED;
    match answer {
        Err(ApiError::ApiResponse { status: 401, .. }) => Condition::ok(
            kind,
            "CredentialsRequired",
            TenantSafeMessage::new("Transmission refuses a request without credentials"),
            now,
        ),
        Ok(()) => Condition::fail(
            kind,
            "NoCredentialsRequired",
            TenantSafeMessage::new(
                "Transmission accepts RPC requests without credentials, although adminCredentials is set",
            ),
            now,
        ),
        Err(e) => Condition {
            condition_type: kind.to_string(),
            status: "Unknown".to_string(),
            reason: "CheckFailed".to_string(),
            message: e.log_summary(),
            last_transition_time: now.to_string(),
        },
    }
}

/// `None` when the app is not Transmission with `adminCredentials`.
pub(super) async fn check(
    app: &ServarrApp,
    base_url: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    now: &str,
) -> Option<Condition> {
    if app.spec.app != AppType::Transmission || app.spec.admin_credentials.is_none() {
        return None;
    }
    let answer = match TransmissionClient::new(base_url, None) {
        Ok(client) => client.session_get().await.map(|_| ()),
        Err(e) => Err(e),
    };
    let condition = condition(answer, now);
    if condition.status == "False" {
        warn!(app = %app.name_any(), "Transmission RPC accepts requests without credentials");
        publish_event(
            recorder,
            obj_ref,
            TenantEvent {
                type_: EventType::Warning,
                reason: "RpcAuthNotEnforced",
                note: TenantSafeMessage::new(condition.message.clone()),
                action: "RpcAuthCheck",
            },
        )
        .await;
    }
    Some(condition)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(code: u16) -> Result<(), ApiError> {
        Err(ApiError::ApiResponse {
            status: code,
            body: String::new(),
        })
    }

    #[test]
    fn only_a_401_shows_that_the_daemon_asks_for_credentials() {
        let cases = [
            (status(401), "True", "CredentialsRequired"),
            (Ok(()), "False", "NoCredentialsRequired"),
            (status(403), "Unknown", "CheckFailed"),
            (status(500), "Unknown", "CheckFailed"),
        ];
        for (answer, expected, reason) in cases {
            let condition = condition(answer, "now");
            assert_eq!(
                (condition.status.as_str(), condition.reason.as_str()),
                (expected, reason)
            );
        }
    }
}
