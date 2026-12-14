//! Check that Transmission asks for the RPC credentials, and that they work.

use kube::ResourceExt;
use kube::runtime::events::{EventType, Recorder};
use servarr_api::{ApiError, TenantSafeMessage, TransmissionClient};
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};
use tracing::warn;

use super::{TenantEvent, TransmissionAccess, publish_event, transmission_verify_client};

/// Confirm that the daemon asks for the credentials, and that these credentials work.
///
/// The pod writes them at start. `session-set` ignores the authentication keys.
pub(super) async fn verify_credentials(
    access: Option<&Result<TransmissionAccess, String>>,
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    let anonymous = TransmissionClient::new(base_url, None).map_err(|e| e.log_summary())?;
    match anonymous.session_get().await {
        Err(ApiError::ApiResponse { status: 401, .. }) => {
            let client = transmission_verify_client(access, base_url, username, password)
                .map_err(|e| e.log_summary())?;
            client
                .session_get()
                .await
                .map(|_| ())
                .map_err(|e| e.log_summary())
        }
        Ok(_) => Err(
            "Transmission does not ask for credentials. Read the transmission-auth lines of the \
             pod log, then delete the pod"
                .to_string(),
        ),
        Err(e) => Err(e.log_summary()),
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
        Err(e) => {
            let hint = match e {
                ApiError::ApiResponse { status: 403, .. } => {
                    ". Add the address of the operator pod to rpc-whitelist"
                }
                ApiError::ApiResponse { status: 421, .. } => {
                    ". Add the Service name to rpc-host-whitelist"
                }
                _ => "",
            };
            warn!(error = %e.log_summary(), "cannot check that Transmission asks for credentials");
            Condition::unknown(
                kind,
                "CheckFailed",
                TenantSafeMessage::new(format!("{}{hint}", e.log_summary())),
                now,
            )
        }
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
