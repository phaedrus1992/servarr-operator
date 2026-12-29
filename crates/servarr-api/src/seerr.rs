use crate::client::ApiError;
use crate::sdk::sdk_client;

/// Client for the Seerr settings API.
///
/// Wraps the `overseerr` crate (Seerr kept Overseerr's REST API surface
/// unchanged) to manage Sonarr/Radarr server registrations in Seerr for
/// media request routing.
pub struct SeerrClient {
    config: overseerr::apis::configuration::Configuration,
}

impl SeerrClient {
    /// Create a new Seerr API client.
    ///
    /// `base_url` should be the root URL (e.g. `http://seerr:5055`).
    /// `api_key` is sent as the `X-Api-Key` header.
    pub fn new(base_url: &str, api_key: &str) -> Self {
        let mut config = overseerr::apis::configuration::Configuration::new();
        config.client = sdk_client();
        // The SDK adds only the path of each route, such as `/settings/sonarr` (#1182).
        config.base_path = format!("{}/api/v1", base_url.trim_end_matches('/'));
        config.api_key = Some(overseerr::apis::configuration::ApiKey {
            prefix: None,
            key: api_key.to_string(),
        });
        Self { config }
    }

    /// List all Sonarr server registrations.
    pub async fn list_sonarr(&self) -> Result<Vec<overseerr::models::SonarrSettings>, ApiError> {
        overseerr::apis::settings_api::list_sonarr(&self.config)
            .await
            .map_err(ApiError::from)
    }

    /// Register a new Sonarr server.
    pub async fn create_sonarr(
        &self,
        settings: overseerr::models::SonarrSettings,
    ) -> Result<overseerr::models::SonarrSettings, ApiError> {
        overseerr::apis::settings_api::create_sonarr(&self.config, settings)
            .await
            .map_err(ApiError::from)
    }

    /// Update an existing Sonarr server registration.
    pub async fn update_sonarr(
        &self,
        id: i32,
        settings: overseerr::models::SonarrSettings,
    ) -> Result<overseerr::models::SonarrSettings, ApiError> {
        // Seerr takes the id from the path, and refuses a body that has one.
        let settings = overseerr::models::SonarrSettings {
            id: None,
            ..settings
        };
        overseerr::apis::settings_api::update_sonarr(&self.config, id, settings)
            .await
            .map_err(ApiError::from)
    }

    /// Remove a Sonarr server registration.
    pub async fn delete_sonarr(&self, id: i32) -> Result<(), ApiError> {
        overseerr::apis::settings_api::delete_sonarr(&self.config, id)
            .await
            .map_err(ApiError::from)
            .map(|_| ())
    }

    /// List all Radarr server registrations.
    pub async fn list_radarr(&self) -> Result<Vec<overseerr::models::RadarrSettings>, ApiError> {
        overseerr::apis::settings_api::list_radarr(&self.config)
            .await
            .map_err(ApiError::from)
    }

    /// Register a new Radarr server.
    pub async fn create_radarr(
        &self,
        settings: overseerr::models::RadarrSettings,
    ) -> Result<overseerr::models::RadarrSettings, ApiError> {
        overseerr::apis::settings_api::create_radarr(&self.config, settings)
            .await
            .map_err(ApiError::from)
    }

    /// Update an existing Radarr server registration.
    pub async fn update_radarr(
        &self,
        id: i32,
        settings: overseerr::models::RadarrSettings,
    ) -> Result<overseerr::models::RadarrSettings, ApiError> {
        // Seerr takes the id from the path, and refuses a body that has one.
        let settings = overseerr::models::RadarrSettings {
            id: None,
            ..settings
        };
        overseerr::apis::settings_api::update_radarr(&self.config, id, settings)
            .await
            .map_err(ApiError::from)
    }

    /// Remove a Radarr server registration.
    pub async fn delete_radarr(&self, id: i32) -> Result<(), ApiError> {
        overseerr::apis::settings_api::delete_radarr(&self.config, id)
            .await
            .map_err(ApiError::from)
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seerr_client_new_constructs() {
        let client = SeerrClient::new("http://localhost:5055", "test-key");
        assert_eq!(client.config.base_path, "http://localhost:5055/api/v1");
        assert!(client.config.api_key.is_some());
        let api_key = client.config.api_key.as_ref().unwrap();
        assert_eq!(api_key.key, "test-key");
        assert!(api_key.prefix.is_none());
    }

    #[test]
    fn seerr_client_new_trims_trailing_slash() {
        let client = SeerrClient::new("http://localhost:5055/", "key");
        assert_eq!(client.config.base_path, "http://localhost:5055/api/v1");
    }
}
