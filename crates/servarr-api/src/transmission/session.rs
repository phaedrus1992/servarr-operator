//! Read the session settings and the transfer statistics of the daemon.

use super::{ApiError, SessionStats, TransmissionClient};

impl TransmissionClient {
    /// Fetch transfer statistics via `session-stats`.
    pub async fn session_stats(&self) -> Result<SessionStats, ApiError> {
        self.rpc_call("session-stats", None).await
    }

    /// Fetch every setting that `session-get` returns, by its key.
    pub async fn session_settings(
        &self,
    ) -> Result<serde_json::Map<String, serde_json::Value>, ApiError> {
        self.rpc_call("session-get", None).await
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn session_settings_returns_every_key() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": { "speed-limit-down": 100, "speed-limit-down-enabled": true },
            })))
            .mount(&server)
            .await;

        let client = TransmissionClient::new(&server.uri(), None).unwrap();
        let settings = client.session_settings().await.unwrap();

        assert_eq!(
            settings.get("speed-limit-down"),
            Some(&serde_json::json!(100))
        );
        assert_eq!(settings.len(), 2);
    }
}
