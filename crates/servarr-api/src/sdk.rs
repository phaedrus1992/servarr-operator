//! What the generated SDK clients share: the timeouts and the error mapping (#928).

use std::time::Duration;

use crate::client::ApiError;

/// The same limits as [`crate::client::HttpClient`], because the SDK default has no timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The HTTP client for an SDK `Configuration`. The SDK crates use `reqwest` 0.12.
#[expect(
    clippy::expect_used,
    reason = "the SDK default panics on the same build failure, and has no timeout"
)]
pub(crate) fn sdk_client() -> reqwest012::Client {
    reqwest012::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(crate::redirect::same_origin_012())
        .build()
        .expect("cannot build the SDK HTTP client: check the TLS setup of the image")
}

/// The class of a request that got no usable answer. The text is safe to log.
pub(crate) fn transport_kind(error: &reqwest012::Error) -> &'static str {
    if error.is_redirect() {
        crate::redirect::reason_of(error)
    } else if error.is_timeout() {
        "request timed out"
    } else if error.is_connect() {
        "connection failed"
    } else if error.is_decode() {
        "cannot decode the response"
    } else {
        "request failed"
    }
}

impl From<reqwest012::Error> for ApiError {
    fn from(error: reqwest012::Error) -> Self {
        let kind = transport_kind(&error);
        // The message of reqwest does not include its cause.
        let error = error.without_url();
        let causes = std::iter::successors(std::error::Error::source(&error), |e| e.source());
        let detail = causes.fold(error.to_string(), |text, cause| format!("{text}: {cause}"));
        Self::Transport { kind, detail }
    }
}

// Each SDK crate has its own error type with the same variants.
macro_rules! sdk_error {
    ($($sdk:ident),+) => {$(
        impl<T: std::fmt::Debug> From<$sdk::apis::Error<T>> for ApiError {
            fn from(error: $sdk::apis::Error<T>) -> Self {
                // The direct conversion strips the URL, which can hold credentials.
                if let $sdk::apis::Error::Reqwest(cause) = error {
                    return cause.into();
                }
                let detail = format!("{error:?}");
                let kind = match &error {
                    $sdk::apis::Error::ResponseError(response) => {
                        return ApiError::ApiResponse {
                            status: response.status.as_u16(),
                            body: detail,
                        };
                    }
                    $sdk::apis::Error::Serde(_) => "cannot decode the response",
                    $sdk::apis::Error::Reqwest(_) | $sdk::apis::Error::Io(_) => {
                        "request failed"
                    }
                };
                ApiError::Transport { kind, detail }
            }
        }
    )+};
}

sdk_error!(sonarr, radarr, lidarr, prowlarr, overseerr);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_response_error_keeps_the_status() {
        let error = sonarr::apis::Error::ResponseError(sonarr::apis::ResponseContent {
            status: reqwest012::StatusCode::UNAUTHORIZED,
            content: "invalid api key".to_string(),
            entity: None::<()>,
        });
        match ApiError::from(error) {
            ApiError::ApiResponse { status, body } => {
                assert_eq!(status, 401);
                assert!(body.contains("invalid api key"));
            }
            other => panic!("expected ApiResponse, got {other:?}"),
        }
    }

    #[test]
    fn a_decode_error_is_not_a_status() {
        let cause = serde_json::from_str::<()>("not json").unwrap_err();
        let error: sonarr::apis::Error<()> = sonarr::apis::Error::Serde(cause);
        let summary = ApiError::from(error).log_summary();
        assert_eq!(summary, "cannot decode the response");
    }

    #[tokio::test]
    async fn a_refused_connection_is_named() {
        let error = sdk_client()
            .get("http://127.0.0.1:1")
            .send()
            .await
            .expect_err("nothing listens on port 1");
        assert_eq!(transport_kind(&error), "connection failed");
    }

    #[tokio::test]
    async fn a_transport_error_converts_to_api_error() {
        let error = sdk_client()
            .get("http://127.0.0.1:1")
            .send()
            .await
            .expect_err("nothing listens on port 1");
        match ApiError::from(error) {
            ApiError::Transport { kind, detail } => {
                assert_eq!(kind, "connection failed");
                assert!(!detail.is_empty());
                // The URL must not appear in the detail (#976).
                assert!(
                    !detail.contains("127.0.0.1"),
                    "detail leaked the URL: {detail}"
                );
            }
            other => panic!("expected Transport, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_sdk_transport_error_keeps_the_message_without_the_url() {
        let cause = sdk_client()
            .get("http://127.0.0.1:1/path?apikey=secret")
            .send()
            .await
            .expect_err("nothing listens on port 1");
        let error: sonarr::apis::Error<()> = sonarr::apis::Error::Reqwest(cause);
        match ApiError::from(error) {
            ApiError::Transport { kind, detail } => {
                assert_eq!(kind, "connection failed");
                assert!(detail.contains("Connection refused"), "no cause: {detail}");
                assert!(!detail.contains("secret"), "detail leaked: {detail}");
                assert!(!detail.contains("127.0.0.1"), "detail leaked: {detail}");
            }
            other => panic!("expected Transport, got {other:?}"),
        }
    }
}
