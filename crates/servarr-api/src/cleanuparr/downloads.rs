//! Cleanuparr download-client registration (#793).
//!
//! Contract verified against Cleanuparr v2.11.3, `DownloadClientController`.

use crate::bounded_body::BoundedBody;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{CleanuparrClient, SavedDownloadClient};
use crate::client::ApiError;

/// The fields that the operator sets on a download client.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadClientSettings {
    pub enabled: bool,
    pub name: String,
    pub type_name: String,
    pub host: String,
    pub username: String,
    pub password: String,
    pub url_base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_auth_type: Option<String>,
    pub http_auth_username: Option<String>,
    pub http_auth_password: Option<String>,
    /// The operator does not manage these three fields. An update sends them back as saved.
    pub external_url: Option<String>,
    pub download_directory_source: Option<String>,
    pub download_directory_target: Option<String>,
}

impl std::fmt::Debug for DownloadClientSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadClientSettings")
            .field("name", &self.name)
            .field("host", &self.host)
            .field("password", &"<redacted>")
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct ClientList {
    clients: Vec<SavedDownloadClient>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TestRequest<'a> {
    client_id: &'a str,
    #[serde(flatten)]
    settings: &'a DownloadClientSettings,
}

impl CleanuparrClient {
    fn download_url(&self, suffix: &str) -> String {
        format!(
            "{}/api/configuration/download_client{suffix}",
            self.base_url
        )
    }

    /// List the saved download clients.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or Cleanuparr rejects it.
    pub async fn list_download_clients(&self) -> Result<Vec<SavedDownloadClient>, ApiError> {
        let list: ClientList = send_json(self.client.get(self.download_url(""))).await?;
        Ok(list.clients)
    }

    /// Save a new download client and return the saved record.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or Cleanuparr rejects it.
    pub async fn create_download_client(
        &self,
        settings: &DownloadClientSettings,
    ) -> Result<SavedDownloadClient, ApiError> {
        send_json(self.client.post(self.download_url("")).json(settings)).await
    }

    /// Remove a saved download client.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or Cleanuparr rejects it.
    pub async fn delete_download_client(&self, id: &str) -> Result<(), ApiError> {
        let url = self.download_url(&format!("/{id}"));
        send(self.client.delete(url)).await.map(drop)
    }

    /// Replace the settings of a saved download client.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or Cleanuparr rejects it.
    pub async fn update_download_client(
        &self,
        id: &str,
        settings: &DownloadClientSettings,
    ) -> Result<(), ApiError> {
        let url = self.download_url(&format!("/{id}"));
        send(self.client.put(url).json(settings)).await.map(drop)
    }

    /// Ask Cleanuparr to connect to the download client with these settings.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when Cleanuparr cannot connect.
    pub async fn test_download_client(
        &self,
        id: &str,
        settings: &DownloadClientSettings,
    ) -> Result<(), ApiError> {
        let body = TestRequest {
            client_id: id,
            settings,
        };
        send(self.client.post(self.download_url("/test")).json(&body))
            .await
            .map(drop)
    }
}

pub(super) async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, ApiError> {
    checked(request.send().await.map_err(ApiError::from)?).await
}

/// The answer, or the error of a status other than success.
pub(super) async fn checked(response: reqwest::Response) -> Result<reqwest::Response, ApiError> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status().as_u16();
    let body = response.bounded_text().await.unwrap_or_else(|e| {
        tracing::debug!(error = %e, "failed to read Cleanuparr error response body");
        String::new()
    });
    Err(ApiError::ApiResponse { status, body })
}

async fn send_json<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T, ApiError> {
    send(request).await?.bounded_json().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_hides_the_password() {
        let settings = DownloadClientSettings {
            enabled: true,
            name: "transmission".into(),
            type_name: "Transmission".into(),
            host: "http://tx:9091".into(),
            username: "admin".into(),
            password: "super-secret".into(),
            url_base: "transmission".into(),
            http_auth_type: None,
            http_auth_username: None,
            http_auth_password: None,
            external_url: None,
            download_directory_source: None,
            download_directory_target: None,
        };
        assert!(!format!("{settings:?}").contains("super-secret"));
    }
}
