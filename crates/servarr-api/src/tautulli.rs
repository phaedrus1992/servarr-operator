use crate::bounded_body::BoundedBody;
use crate::client::{ApiError, HttpClient};

/// Client for the web login of Tautulli.
///
/// Tautulli has no API call that sets its login. The pod writes it into `config.ini`.
#[derive(Debug, Clone)]
pub struct TautulliClient {
    http: HttpClient,
}

impl TautulliClient {
    /// Create a new Tautulli client.
    ///
    /// `base_url` should be the root URL (e.g. `http://tautulli:8181`).
    pub fn new(base_url: &str) -> Result<Self, ApiError> {
        Ok(Self {
            http: HttpClient::new(base_url, None)?,
        })
    }

    /// Try the web login with `POST /auth/signin`.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure, on a non-2xx answer, and when Tautulli answers
    /// with an error status.
    pub async fn login(&self, username: &str, password: &str) -> Result<(), ApiError> {
        let url = self.http.base_url().join("/auth/signin")?;
        let resp = self
            .http
            .inner()
            .post(url)
            .form(&[("username", username), ("password", password)])
            .send()
            .await
            .map_err(ApiError::from)?;
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            let body = resp.bounded_text().await.unwrap_or_default();
            return Err(ApiError::ApiResponse { status, body });
        }
        let body: serde_json::Value = resp.bounded_json().await?;
        if body.get("status").and_then(|s| s.as_str()) != Some("success") {
            let message = "Tautulli did not accept the login".to_string();
            return Err(ApiError::OperationFailed { message });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    async fn answering(response: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/signin"))
            .and(body_string_contains("username=admin&password=s3cr3t"))
            .respond_with(response)
            .mount(&server)
            .await;
        server
    }

    async fn login(server: &MockServer) -> Result<(), ApiError> {
        TautulliClient::new(&server.uri())
            .expect("client")
            .login("admin", "s3cr3t")
            .await
    }

    #[tokio::test]
    async fn a_success_answer_is_a_login() {
        let body = serde_json::json!({ "status": "success" });
        let server = answering(ResponseTemplate::new(200).set_body_json(body)).await;
        login(&server).await.expect("login");
    }

    #[tokio::test]
    async fn a_refusal_is_an_error() {
        let server = answering(ResponseTemplate::new(401)).await;
        let error = login(&server).await.expect_err("refused");
        assert!(
            matches!(error, ApiError::ApiResponse { status: 401, .. }),
            "{error}"
        );
        let body = serde_json::json!({ "status": "error" });
        let server = answering(ResponseTemplate::new(200).set_body_json(body)).await;
        login(&server).await.expect_err("refused");
    }

    #[tokio::test]
    async fn a_transport_error_does_not_show_the_password() {
        // Port 1 never listens, so the send fails before a response.
        let client = TautulliClient::new("http://127.0.0.1:1").expect("client");
        let error = client
            .login("admin", "s3cr3t")
            .await
            .expect_err("no server");
        assert!(!error.to_string().contains("s3cr3t"), "{error}");
    }
}
