//! A redirect must never carry an API key to another host (#1022).

use servarr_api::{BazarrClient, HttpClient, MaintainerrClient, ProwlarrClient};
use wiremock::matchers::{any, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A server that answers every request with a 302 to a second server.
/// The second server fails the test if it receives anything.
async fn redirecting_pair() -> (MockServer, MockServer) {
    let target = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .expect(0)
        .mount(&target)
        .await;
    // `localhost` differs from the `127.0.0.1` of the origin, so the redirect is cross-host.
    let location = format!("http://localhost:{}/stolen", target.address().port());
    let origin = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(302).insert_header("location", location.as_str()))
        .expect(1)
        .mount(&origin)
        .await;
    (origin, target)
}

#[tokio::test]
async fn the_generic_client_does_not_follow_a_redirect() {
    let (origin, _target) = redirecting_pair().await;
    let client = HttpClient::new(&origin.uri(), Some("secret-key")).unwrap();
    assert!(client.get::<serde_json::Value>("api").await.is_err());
}

#[tokio::test]
async fn the_bazarr_client_does_not_follow_a_redirect() {
    let (origin, _target) = redirecting_pair().await;
    let client = BazarrClient::new(&origin.uri(), "secret-key").unwrap();
    assert!(client.disable_sonarr().await.is_err());
}

#[tokio::test]
async fn the_maintainerr_client_does_not_follow_a_redirect() {
    let (origin, _target) = redirecting_pair().await;
    let client = MaintainerrClient::new(&origin.uri(), "secret-key").unwrap();
    assert!(client.list_sonarr().await.is_err());
}

#[tokio::test]
async fn an_sdk_client_does_not_follow_a_redirect() {
    let (origin, _target) = redirecting_pair().await;
    let client = ProwlarrClient::new(&origin.uri(), "secret-key").unwrap();
    // A bare 302 reads as success in the generated code, so it must be an error.
    assert!(client.delete_application(1).await.is_err());
}

#[tokio::test]
async fn a_redirect_on_the_same_server_is_followed() {
    let server = MockServer::start().await;
    Mock::given(path("/api"))
        .respond_with(ResponseTemplate::new(307).insert_header("location", "/base/api"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/base/api"))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .expect(1)
        .mount(&server)
        .await;
    let client = HttpClient::new(&server.uri(), Some("secret-key")).unwrap();
    client.get::<serde_json::Value>("api").await.unwrap();
}
