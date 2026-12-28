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
    /// Tautulli refuses a POST without the CSRF token of a session, so the login page is read
    /// first.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure, on a non-2xx answer, when the login page holds no
    /// token, and when Tautulli answers with an error status.
    pub async fn login(&self, username: &str, password: &str) -> Result<(), ApiError> {
        let (cookie, token) = self.session().await?;
        let url = self.http.base_url().join("/auth/signin")?;
        let resp = self
            .http
            .inner()
            .post(url)
            .header(reqwest::header::COOKIE, cookie)
            .header("X-CSRF-Token", token)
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
            return Err(ApiError::UnexpectedPage(message));
        }
        Ok(())
    }

    /// The session cookie of the login page, and its CSRF token.
    async fn session(&self) -> Result<(String, String), ApiError> {
        let url = self.http.base_url().join("/auth/login")?;
        let resp = self
            .http
            .inner()
            .get(url)
            .send()
            .await
            .map_err(ApiError::from)?;
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            let body = resp.bounded_text().await.unwrap_or_default();
            return Err(ApiError::ApiResponse { status, body });
        }
        let cookie = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok()?.split(';').next())
            .collect::<Vec<_>>()
            .join("; ");
        let page = resp.bounded_text().await?;
        let token = csrf_token(&page).ok_or_else(|| {
            ApiError::UnexpectedPage("the Tautulli login page holds no CSRF token".to_string())
        })?;
        Ok((cookie, token.to_string()))
    }
}

/// The content of the `csrf-token` meta tag.
fn csrf_token(page: &str) -> Option<&str> {
    let (_, rest) = page.split_once(r#"name="csrf-token" content=""#)?;
    let (token, _) = rest.split_once('"')?;
    (!token.is_empty()).then_some(token)
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    async fn answering(response: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        let page = r#"<meta name="csrf-token" content="tok-1">"#;
        Mock::given(method("GET"))
            .and(path("/auth/login"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Set-Cookie", "session_id=abc; Path=/; HttpOnly")
                    .set_body_string(page),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/auth/signin"))
            .and(header("X-CSRF-Token", "tok-1"))
            .and(header("Cookie", "session_id=abc"))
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
        let error = login(&server).await.expect_err("refused");
        assert_eq!(error.log_summary(), "Tautulli did not accept the login");
    }

    proptest::proptest! {
        #[test]
        fn a_token_in_the_meta_tag_is_read(token in "[A-Za-z0-9+/=_-]{1,64}") {
            let page = format!(r#"<head><meta name="csrf-token" content="{token}"></head>"#);
            proptest::prop_assert_eq!(csrf_token(&page), Some(token.as_str()));
        }

        #[test]
        fn any_page_is_read_without_a_panic(page in ".*") {
            let _ = csrf_token(&page);
        }
    }

    #[test]
    fn a_page_without_a_token_gives_none() {
        assert_eq!(csrf_token("<html></html>"), None);
        assert_eq!(csrf_token(r#"<meta name="csrf-token" content="">"#), None);
    }

    #[tokio::test]
    async fn a_login_page_that_cannot_be_read_is_an_error() {
        for (response, expected) in [
            (ResponseTemplate::new(503), "HTTP API error (status: 503)"),
            (
                ResponseTemplate::new(200).set_body_string("<html></html>"),
                "the Tautulli login page holds no CSRF token",
            ),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/auth/login"))
                .respond_with(response)
                .mount(&server)
                .await;
            let error = login(&server).await.expect_err("no token");
            assert_eq!(error.log_summary(), expected);
        }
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
