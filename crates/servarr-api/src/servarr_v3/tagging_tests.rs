use super::*;
use serde_json::{Value, json};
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
    assert!(matches!(
        result,
        Err(ApiError::Transport { kind: "tag", .. })
    ));
}

#[tokio::test]
async fn episode_series_id_fails_on_radarr() {
    let server = MockServer::start().await;
    let result = client(&server, AppKind::Radarr).episode_series_id(1).await;
    assert!(matches!(
        result,
        Err(ApiError::Transport {
            kind: "episode",
            ..
        })
    ));
}

#[tokio::test]
async fn album_artist_id_fails_on_sonarr() {
    let server = MockServer::start().await;
    let result = client(&server, AppKind::Sonarr).album_artist_id(1).await;
    assert!(matches!(
        result,
        Err(ApiError::Transport { kind: "album", .. })
    ));
}

#[tokio::test]
async fn add_tag_to_series_fails_on_radarr() {
    let server = MockServer::start().await;
    let result = client(&server, AppKind::Radarr)
        .add_tag_to_series(1, 2)
        .await;
    assert!(matches!(
        result,
        Err(ApiError::Transport { kind: "series", .. })
    ));
}

#[tokio::test]
async fn add_tag_to_movie_fails_on_sonarr() {
    let server = MockServer::start().await;
    let result = client(&server, AppKind::Sonarr)
        .add_tag_to_movie(1, 2)
        .await;
    assert!(matches!(
        result,
        Err(ApiError::Transport { kind: "movie", .. })
    ));
}

#[tokio::test]
async fn add_tag_to_artist_fails_on_radarr() {
    let server = MockServer::start().await;
    let result = client(&server, AppKind::Radarr)
        .add_tag_to_artist(1, 2)
        .await;
    assert!(matches!(
        result,
        Err(ApiError::Transport { kind: "artist", .. })
    ));
}

#[tokio::test]
async fn ensure_tag_finds_existing_tag_on_lidarr() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/tag"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": 5, "label": "looping" }
        ])))
        .mount(&server)
        .await;

    let id = client(&server, AppKind::Lidarr)
        .ensure_tag("looping")
        .await
        .expect("tag id");
    assert_eq!(id, 5);
}

#[tokio::test]
async fn ensure_tag_creates_tag_on_sonarr() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v3/tag"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v3/tag"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 7,
            "label": "looping"
        })))
        .mount(&server)
        .await;

    let id = client(&server, AppKind::Sonarr)
        .ensure_tag("looping")
        .await
        .expect("tag id");
    assert_eq!(id, 7);
}

#[tokio::test]
async fn ensure_tag_creates_tag_on_lidarr() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/tag"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v1/tag"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 9,
            "label": "looping"
        })))
        .mount(&server)
        .await;

    let id = client(&server, AppKind::Lidarr)
        .ensure_tag("looping")
        .await
        .expect("tag id");
    assert_eq!(id, 9);
}

#[tokio::test]
async fn ensure_tag_fails_when_the_created_tag_has_no_id() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v3/tag"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v3/tag"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "label": "looping"
        })))
        .mount(&server)
        .await;

    let result = client(&server, AppKind::Sonarr).ensure_tag("looping").await;
    assert!(result.is_err());
}

#[tokio::test]
async fn episode_series_id_returns_the_series() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v3/episode/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7,
            "seriesId": 3
        })))
        .mount(&server)
        .await;

    let series_id = client(&server, AppKind::Sonarr)
        .episode_series_id(7)
        .await
        .expect("series id");
    assert_eq!(series_id, 3);
}

#[tokio::test]
async fn episode_series_id_fails_when_the_episode_has_no_series() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v3/episode/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 7 })))
        .mount(&server)
        .await;

    let result = client(&server, AppKind::Sonarr).episode_series_id(7).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn album_artist_id_returns_the_artist() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/album/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 9,
            "artistId": 4
        })))
        .mount(&server)
        .await;

    let artist_id = client(&server, AppKind::Lidarr)
        .album_artist_id(9)
        .await
        .expect("artist id");
    assert_eq!(artist_id, 4);
}

#[tokio::test]
async fn album_artist_id_fails_when_the_album_has_no_artist() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/album/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 9 })))
        .mount(&server)
        .await;

    let result = client(&server, AppKind::Lidarr).album_artist_id(9).await;
    assert!(result.is_err());
}

/// The body of the first PUT request the server received.
async fn put_body(server: &MockServer) -> Value {
    let requests = server.received_requests().await.expect("requests");
    let put = requests
        .iter()
        .find(|r| r.method.as_str() == "PUT")
        .expect("put");
    serde_json::from_slice(&put.body).expect("body")
}

#[tokio::test]
async fn add_tag_to_series_keeps_existing_tags() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v3/series/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1,
            "tags": [2],
            "path": "/tv/show",
            "qualityProfileId": 4
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v3/series/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 1 })))
        .mount(&server)
        .await;

    client(&server, AppKind::Sonarr)
        .add_tag_to_series(1, 5)
        .await
        .expect("tag added");
    let body = put_body(&server).await;
    assert_eq!(body["tags"], json!([2, 5]));
    assert_eq!(body["path"], json!("/tv/show"));
    assert_eq!(body["qualityProfileId"], json!(4));
}

#[tokio::test]
async fn add_tag_to_series_skips_a_tag_it_holds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v3/series/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1,
            "tags": [5]
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v3/series/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 1 })))
        .mount(&server)
        .await;

    client(&server, AppKind::Sonarr)
        .add_tag_to_series(1, 5)
        .await
        .expect("tag added");
    let requests = server.received_requests().await.expect("requests");
    assert!(requests.iter().all(|r| r.method.as_str() != "PUT"));
}

#[tokio::test]
async fn add_tag_to_movie_keeps_existing_tags() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v3/movie/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 5,
            "tags": [1],
            "path": "/movies/film",
            "qualityProfileId": 4
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v3/movie/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 5 })))
        .mount(&server)
        .await;

    client(&server, AppKind::Radarr)
        .add_tag_to_movie(5, 6)
        .await
        .expect("tag added");
    let body = put_body(&server).await;
    assert_eq!(body["tags"], json!([1, 6]));
    assert_eq!(body["path"], json!("/movies/film"));
    assert_eq!(body["qualityProfileId"], json!(4));
}

#[tokio::test]
async fn add_tag_to_artist_starts_from_no_tags() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/artist/3"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "id": 3, "path": "/music/band", "qualityProfileId": 4 })),
        )
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v1/artist/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 3 })))
        .mount(&server)
        .await;

    client(&server, AppKind::Lidarr)
        .add_tag_to_artist(3, 7)
        .await
        .expect("tag added");
    let body = put_body(&server).await;
    assert_eq!(body["tags"], json!([7]));
    assert_eq!(body["path"], json!("/music/band"));
    assert_eq!(body["qualityProfileId"], json!(4));
}
