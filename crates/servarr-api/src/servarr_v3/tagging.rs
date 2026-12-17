//! Tag management for Sonarr, Radarr, and Lidarr (#933).
//!
//! The loop detection feature can add a `looping` tag to the parent entity of a detected
//! item. This module provides the API methods to find or create the tag, and to add it to a
//! series, movie, or artist.

use super::{AppKind, ServarrClient};
use crate::client::ApiError;

/// The label of the tag that loop detection adds (#933).
pub const LOOPING_TAG_LABEL: &str = "looping";

impl ServarrClient {
    /// Find a tag by label, or create it. Returns the tag ID.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the list or create request fails, or when the tag has no
    /// ID after creation.
    pub async fn ensure_tag(&self, label: &str) -> Result<i32, ApiError> {
        let tags = self.list_tags().await?;
        if let Some(id) = tags.iter().find(|(l, _)| l == label).map(|(_, id)| *id) {
            return Ok(id);
        }
        self.create_tag(label).await
    }

    /// List all tags. Returns `(label, id)` pairs.
    async fn list_tags(&self) -> Result<Vec<(String, i32)>, ApiError> {
        match self.kind {
            AppKind::Sonarr => {
                let tags = sonarr::apis::tag_api::list_tag(&self.sonarr_config)
                    .await
                    .map_err(ApiError::from)?;
                Ok(tags
                    .iter()
                    .filter_map(|t| {
                        let label = t.label.as_ref().and_then(|l| l.as_deref())?;
                        let id = t.id?;
                        Some((label.to_string(), id))
                    })
                    .collect())
            }
            AppKind::Radarr => {
                let tags = radarr::apis::tag_api::list_tag(&self.radarr_config)
                    .await
                    .map_err(ApiError::from)?;
                Ok(tags
                    .iter()
                    .filter_map(|t| {
                        let label = t.label.as_ref().and_then(|l| l.as_deref())?;
                        let id = t.id?;
                        Some((label.to_string(), id))
                    })
                    .collect())
            }
            AppKind::Lidarr => {
                let tags = lidarr::apis::tag_api::list_tag(&self.lidarr_config)
                    .await
                    .map_err(ApiError::from)?;
                Ok(tags
                    .iter()
                    .filter_map(|t| {
                        let label = t.label.as_ref().and_then(|l| l.as_deref())?;
                        let id = t.id?;
                        Some((label.to_string(), id))
                    })
                    .collect())
            }
            AppKind::Prowlarr => Err(ApiError::Transport {
                kind: "tag",
                detail: "Prowlarr does not support tags".into(),
            }),
        }
    }

    /// Create a tag with the given label. Returns the tag ID.
    async fn create_tag(&self, label: &str) -> Result<i32, ApiError> {
        match self.kind {
            AppKind::Sonarr => {
                let resource = sonarr::models::TagResource {
                    id: None,
                    label: Some(Some(label.to_string())),
                };
                let created =
                    sonarr::apis::tag_api::create_tag(&self.sonarr_config, Some(resource))
                        .await
                        .map_err(ApiError::from)?;
                created.id.ok_or_else(|| ApiError::Transport {
                    kind: "tag",
                    detail: "created tag has no id".into(),
                })
            }
            AppKind::Radarr => {
                let resource = radarr::models::TagResource {
                    id: None,
                    label: Some(Some(label.to_string())),
                };
                let created =
                    radarr::apis::tag_api::create_tag(&self.radarr_config, Some(resource))
                        .await
                        .map_err(ApiError::from)?;
                created.id.ok_or_else(|| ApiError::Transport {
                    kind: "tag",
                    detail: "created tag has no id".into(),
                })
            }
            AppKind::Lidarr => {
                let resource = lidarr::models::TagResource {
                    id: None,
                    label: Some(Some(label.to_string())),
                };
                let created =
                    lidarr::apis::tag_api::create_tag(&self.lidarr_config, Some(resource))
                        .await
                        .map_err(ApiError::from)?;
                created.id.ok_or_else(|| ApiError::Transport {
                    kind: "tag",
                    detail: "created tag has no id".into(),
                })
            }
            AppKind::Prowlarr => Err(ApiError::Transport {
                kind: "tag",
                detail: "Prowlarr does not support tags".into(),
            }),
        }
    }

    /// Get the series ID of an episode (Sonarr only).
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or the episode has no series ID.
    pub async fn episode_series_id(&self, episode_id: i32) -> Result<i32, ApiError> {
        match self.kind {
            AppKind::Sonarr => {
                let episode =
                    sonarr::apis::episode_api::get_episode_by_id(&self.sonarr_config, episode_id)
                        .await
                        .map_err(ApiError::from)?;
                episode.series_id.ok_or_else(|| ApiError::Transport {
                    kind: "episode",
                    detail: format!("episode {episode_id} has no series id"),
                })
            }
            _ => Err(ApiError::Transport {
                kind: "episode",
                detail: "only Sonarr has episodes".into(),
            }),
        }
    }

    /// Get the artist ID of an album (Lidarr only).
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or the album has no artist ID.
    pub async fn album_artist_id(&self, album_id: i32) -> Result<i32, ApiError> {
        match self.kind {
            AppKind::Lidarr => {
                let album = lidarr::apis::album_api::get_album_by_id(&self.lidarr_config, album_id)
                    .await
                    .map_err(ApiError::from)?;
                album.artist_id.ok_or_else(|| ApiError::Transport {
                    kind: "album",
                    detail: format!("album {album_id} has no artist id"),
                })
            }
            _ => Err(ApiError::Transport {
                kind: "album",
                detail: "only Lidarr has albums".into(),
            }),
        }
    }

    /// Add a tag to a series, keeping all existing tags (Sonarr only).
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the read or update request fails.
    pub async fn add_tag_to_series(&self, series_id: i32, tag_id: i32) -> Result<(), ApiError> {
        match self.kind {
            AppKind::Sonarr => {
                let series = sonarr::apis::series_api::get_series_by_id(
                    &self.sonarr_config,
                    series_id,
                    None,
                )
                .await
                .map_err(ApiError::from)?;
                let mut tags = series.tags.and_then(|t| t).unwrap_or_default();
                if !tags.contains(&tag_id) {
                    tags.push(tag_id);
                }
                let resource = sonarr::models::SeriesResource {
                    tags: Some(Some(tags)),
                    ..Default::default()
                };
                sonarr::apis::series_api::update_series(
                    &self.sonarr_config,
                    &series_id.to_string(),
                    None,
                    Some(resource),
                )
                .await
                .map_err(ApiError::from)?;
                Ok(())
            }
            _ => Err(ApiError::Transport {
                kind: "series",
                detail: "only Sonarr has series".into(),
            }),
        }
    }

    /// Add a tag to a movie, keeping all existing tags (Radarr only).
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the read or update request fails.
    pub async fn add_tag_to_movie(&self, movie_id: i32, tag_id: i32) -> Result<(), ApiError> {
        match self.kind {
            AppKind::Radarr => {
                let movie = radarr::apis::movie_api::get_movie_by_id(&self.radarr_config, movie_id)
                    .await
                    .map_err(ApiError::from)?;
                let mut tags = movie.tags.and_then(|t| t).unwrap_or_default();
                if !tags.contains(&tag_id) {
                    tags.push(tag_id);
                }
                let resource = radarr::models::MovieResource {
                    tags: Some(Some(tags)),
                    ..Default::default()
                };
                radarr::apis::movie_api::update_movie(
                    &self.radarr_config,
                    &movie_id.to_string(),
                    None,
                    Some(resource),
                )
                .await
                .map_err(ApiError::from)?;
                Ok(())
            }
            _ => Err(ApiError::Transport {
                kind: "movie",
                detail: "only Radarr has movies".into(),
            }),
        }
    }

    /// Add a tag to an artist, keeping all existing tags (Lidarr only).
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the read or update request fails.
    pub async fn add_tag_to_artist(&self, artist_id: i32, tag_id: i32) -> Result<(), ApiError> {
        match self.kind {
            AppKind::Lidarr => {
                let artist =
                    lidarr::apis::artist_api::get_artist_by_id(&self.lidarr_config, artist_id)
                        .await
                        .map_err(ApiError::from)?;
                let mut tags = artist.tags.and_then(|t| t).unwrap_or_default();
                if !tags.contains(&tag_id) {
                    tags.push(tag_id);
                }
                let resource = lidarr::models::ArtistResource {
                    tags: Some(Some(tags)),
                    ..Default::default()
                };
                lidarr::apis::artist_api::update_artist(
                    &self.lidarr_config,
                    &artist_id.to_string(),
                    None,
                    Some(resource),
                )
                .await
                .map_err(ApiError::from)?;
                Ok(())
            }
            _ => Err(ApiError::Transport {
                kind: "artist",
                detail: "only Lidarr has artists".into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer, kind: AppKind) -> ServarrClient {
        ServarrClient::new(&server.uri(), "key", kind).expect("client")
    }

    #[tokio::test]
    async fn ensure_tag_finds_existing_tag() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/tag"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": 1, "label": "looping" },
                { "id": 2, "label": "other" }
            ])))
            .mount(&server)
            .await;

        let id = client(&server, AppKind::Sonarr)
            .ensure_tag("looping")
            .await
            .expect("tag id");
        assert_eq!(id, 1);
    }

    #[tokio::test]
    async fn ensure_tag_creates_missing_tag() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/tag"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v3/tag"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 42,
                "label": "looping"
            })))
            .mount(&server)
            .await;

        let id = client(&server, AppKind::Radarr)
            .ensure_tag("looping")
            .await
            .expect("tag id");
        assert_eq!(id, 42);
    }

    #[tokio::test]
    async fn ensure_tag_fails_on_prowlarr() {
        let server = MockServer::start().await;
        let result = client(&server, AppKind::Prowlarr)
            .ensure_tag("looping")
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn episode_series_id_fails_on_radarr() {
        let server = MockServer::start().await;
        let result = client(&server, AppKind::Radarr).episode_series_id(1).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn album_artist_id_fails_on_sonarr() {
        let server = MockServer::start().await;
        let result = client(&server, AppKind::Sonarr).album_artist_id(1).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn add_tag_to_series_fails_on_radarr() {
        let server = MockServer::start().await;
        let result = client(&server, AppKind::Radarr)
            .add_tag_to_series(1, 2)
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn add_tag_to_movie_fails_on_sonarr() {
        let server = MockServer::start().await;
        let result = client(&server, AppKind::Sonarr)
            .add_tag_to_movie(1, 2)
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn add_tag_to_artist_fails_on_radarr() {
        let server = MockServer::start().await;
        let result = client(&server, AppKind::Radarr)
            .add_tag_to_artist(1, 2)
            .await;
        assert!(result.is_err());
    }
}
