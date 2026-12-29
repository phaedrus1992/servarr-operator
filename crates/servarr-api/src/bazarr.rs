//! Bazarr API client for subtitle manager configuration.

use crate::bounded_body::BoundedBody;
use std::time::Duration;

use reqwest::Client;

use crate::ApiError;

/// Client for the Bazarr subtitle management API.
#[derive(Debug, Clone)]
pub struct BazarrClient {
    base_url: String,
    api_key: String,
    http: Client,
}

impl BazarrClient {
    /// Create a new `BazarrClient`.
    ///
    /// # Errors
    ///
    /// Returns `ApiError::InvalidApiKey` if `api_key` contains non-visible-ASCII characters.
    /// Returns `ApiError::Request` if the underlying HTTP client cannot be built.
    pub fn new(base_url: &str, api_key: &str) -> Result<Self, ApiError> {
        if api_key.bytes().any(|b| !(0x21..=0x7e).contains(&b)) {
            return Err(ApiError::InvalidApiKey);
        }
        // 30s request timeout and 10s connect timeout to match other API clients.
        let http = Client::builder()
            .redirect(crate::redirect::same_origin())
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            http,
        })
    }

    /// POST form data to `/api/system/settings`.
    ///
    /// Bazarr settings are form-encoded, not JSON. The caller assembles the form fields.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` if the request fails or the server returns a non-2xx status.
    pub(crate) async fn post_settings(&self, form: &[(&str, &str)]) -> Result<(), ApiError> {
        let url = format!("{}/api/system/settings", self.base_url);
        let request = self.http.post(&url).header("X-API-KEY", &self.api_key);
        Self::send_form(request, form).await
    }

    async fn send_form(
        request: reqwest::RequestBuilder,
        form: &[(&str, &str)],
    ) -> Result<(), ApiError> {
        let resp = request.form(form).send().await?;
        let status = resp.status().as_u16();
        if resp.status().is_success() {
            Ok(())
        } else {
            let body = resp.bounded_text().await.unwrap_or_default();
            Err(ApiError::ApiResponse { status, body })
        }
    }

    /// Try the form login. Bazarr answers 204 for a good account and 403 for a wrong one.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure or non-2xx response.
    pub async fn login(&self, username: &str, password: &str) -> Result<(), ApiError> {
        let url = format!("{}/api/system/account", self.base_url);
        let form = [
            ("action", "login"),
            ("username", username),
            ("password", password),
        ];
        Self::send_form(self.http.post(&url), &form).await
    }

    /// Configure Bazarr to use a Sonarr instance.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure or non-2xx response.
    pub async fn configure_sonarr(
        &self,
        host: &str,
        port: i32,
        api_key: &str,
    ) -> Result<(), ApiError> {
        self.post_settings(&[
            ("settings-general-use_sonarr", "true"),
            ("settings-sonarr-ip", host),
            ("settings-sonarr-port", &port.to_string()),
            ("settings-sonarr-base_url", "/"),
            ("settings-sonarr-ssl", "false"),
            ("settings-sonarr-apikey", api_key),
        ])
        .await
    }

    /// Configure Bazarr to use a Radarr instance.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure or non-2xx response.
    pub async fn configure_radarr(
        &self,
        host: &str,
        port: i32,
        api_key: &str,
    ) -> Result<(), ApiError> {
        self.post_settings(&[
            ("settings-general-use_radarr", "true"),
            ("settings-radarr-ip", host),
            ("settings-radarr-port", &port.to_string()),
            ("settings-radarr-base_url", "/"),
            ("settings-radarr-ssl", "false"),
            ("settings-radarr-apikey", api_key),
        ])
        .await
    }

    /// Disable Sonarr in Bazarr.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure or non-2xx response.
    pub async fn disable_sonarr(&self) -> Result<(), ApiError> {
        self.post_settings(&[("settings-general-use_sonarr", "false")])
            .await
    }

    /// The hosts of the Sonarr and the Radarr that Bazarr holds.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure, a non-2xx response or a body that is not JSON.
    pub async fn arr_hosts(&self) -> Result<(String, String), ApiError> {
        let url = format!("{}/api/system/settings", self.base_url);
        let request = self.http.get(&url).header("X-API-KEY", &self.api_key);
        let response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            let body = response.bounded_text().await.unwrap_or_default();
            return Err(ApiError::ApiResponse {
                status: status.as_u16(),
                body,
            });
        }
        let settings: serde_json::Value = response.bounded_json().await?;
        let host = |kind: &str| settings[kind]["ip"].as_str().unwrap_or_default().to_owned();
        Ok((host("sonarr"), host("radarr")))
    }

    /// Disable Radarr in Bazarr.
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure or non-2xx response.
    pub async fn disable_radarr(&self) -> Result<(), ApiError> {
        self.post_settings(&[("settings-general-use_radarr", "false")])
            .await
    }

    /// Turn on the form login with this name and password.
    ///
    /// Send the plain password. Bazarr hashes the value that it receives, so a hash here
    /// makes a login that the password does not open (#1159).
    ///
    /// # Errors
    ///
    /// Returns `ApiError` on request failure or non-2xx response.
    pub async fn set_credentials(&self, username: &str, password: &str) -> Result<(), ApiError> {
        self.post_settings(&[
            ("settings-auth-type", "form"),
            ("settings-auth-username", username),
            ("settings-auth-password", password),
        ])
        .await
    }
}
