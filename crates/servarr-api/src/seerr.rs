use crate::client::{ApiError, HttpClient};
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

    /// The SDK models drop the fields that they don't know, such as `tags`, and Seerr replaces
    /// the whole server on a PUT. The merge is therefore on the JSON that Seerr returns.
    async fn update_server(
        &self,
        kind: &str,
        id: i32,
        changes: serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), ApiError> {
        let key = self.config.api_key.as_ref().map(|k| k.key.as_str());
        let http = HttpClient::new(&format!("{}/", self.config.base_path), key)?;
        let path = format!("settings/{kind}");
        let servers: Vec<serde_json::Map<String, serde_json::Value>> = http.get(&path).await?;
        let server = servers
            .into_iter()
            .find(|s| s.get("id").and_then(serde_json::Value::as_f64) == Some(f64::from(id)))
            .ok_or_else(|| ApiError::ApiResponse {
                status: 404,
                body: String::new(),
            })?;
        let body = merged_server(server, changes);
        let _: serde_json::Value = http.put(&format!("{path}/{id}"), &body).await?;
        Ok(())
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

    /// Set `changes` on the stored Sonarr server `id`, and keep its other fields.
    ///
    /// # Errors
    ///
    /// Returns an error when Seerr refuses a call or holds no server with this id.
    pub async fn update_sonarr(
        &self,
        id: i32,
        changes: serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), ApiError> {
        self.update_server("sonarr", id, changes).await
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

    /// Set `changes` on the stored Radarr server `id`, and keep its other fields.
    ///
    /// # Errors
    ///
    /// Returns an error when Seerr refuses a call or holds no server with this id.
    pub async fn update_radarr(
        &self,
        id: i32,
        changes: serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), ApiError> {
        self.update_server("radarr", id, changes).await
    }

    /// Remove a Radarr server registration.
    pub async fn delete_radarr(&self, id: i32) -> Result<(), ApiError> {
        overseerr::apis::settings_api::delete_radarr(&self.config, id)
            .await
            .map_err(ApiError::from)
            .map(|_| ())
    }
}

/// The stored server with `changes` on top.
fn merged_server(
    mut server: serde_json::Map<String, serde_json::Value>,
    changes: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    server.extend(changes);
    // Seerr takes the id from the path, and refuses a body that has one.
    server.remove("id");
    server
}

#[cfg(test)]
mod merge_tests {
    use super::merged_server;
    use proptest::prelude::*;

    fn fields() -> impl Strategy<Value = serde_json::Map<String, serde_json::Value>> {
        proptest::collection::btree_map("(id|[a-e])", any::<i64>(), 0..6)
            .prop_map(|m| m.into_iter().map(|(k, v)| (k, v.into())).collect())
    }

    proptest! {
        #[test]
        fn a_change_wins_and_every_other_field_stays(stored in fields(), changes in fields()) {
            let body = merged_server(stored.clone(), changes.clone());
            prop_assert!(!body.contains_key("id"));
            for key in stored.keys().chain(changes.keys()).filter(|k| *k != "id") {
                prop_assert_eq!(body.get(key), changes.get(key).or_else(|| stored.get(key)));
            }
        }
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
