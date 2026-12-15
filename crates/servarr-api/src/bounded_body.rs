//! Read a response body with a size limit (#936).
//!
//! An app image that a tenant selects can answer with a very large body. The generated SDK
//! crates read their own responses, so this limit does not cover them.

use serde::de::DeserializeOwned;

use crate::client::ApiError;

/// Larger than any list that the operator reads, and far below the memory of the operator.
pub(crate) const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

pub(crate) trait BoundedBody: Sized {
    async fn bounded_bytes(self, limit: usize) -> Result<Vec<u8>, ApiError>;

    async fn bounded_text(self) -> Result<String, ApiError> {
        let bytes = self.bounded_bytes(MAX_BODY_BYTES).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn bounded_json<T: DeserializeOwned>(self) -> Result<T, ApiError> {
        let bytes = self.bounded_bytes(MAX_BODY_BYTES).await?;
        serde_json::from_slice(&bytes).map_err(|error| ApiError::Transport {
            kind: "cannot decode the response",
            detail: error.to_string(),
        })
    }
}

/// The SDK crates and this crate use two versions of `reqwest`.
macro_rules! bounded_body {
    ($($response:ty),+) => {$(
        impl BoundedBody for $response {
    async fn bounded_bytes(mut self, limit: usize) -> Result<Vec<u8>, ApiError> {
        let mut body = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            if body.len().saturating_add(chunk.len()) > limit {
                return Err(ApiError::IncompleteSnapshot(
                    "the response body is too large",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
        }
    )+};
}

bounded_body!(reqwest::Response, reqwest012::Response);

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn response(body: &str) -> reqwest::Response {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        reqwest::get(server.uri()).await.expect("response")
    }

    #[tokio::test]
    async fn a_body_over_the_limit_is_an_error() {
        let error = response("123456").await.bounded_bytes(5).await;
        assert!(error.is_err_and(|e| e.log_summary().contains("too large")));
        let whole = response("12345").await.bounded_bytes(5).await;
        assert_eq!(whole.expect("body"), b"12345");
    }

    #[tokio::test]
    async fn a_body_that_is_not_json_is_a_decode_error() {
        let error = response("<html>").await.bounded_json::<u32>().await;
        assert!(error.is_err_and(|e| e.log_summary().contains("cannot decode")));
    }
}
