//! A redirect must never carry an API key to another host (#1022).

use servarr_api::transmission::{BasicCredentials, TransmissionClient};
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
    let error = client.get::<serde_json::Value>("api").await.unwrap_err();
    assert_eq!(
        error.log_summary(),
        "HTTP request failed (redirect refused: the target is not on the configured server)"
    );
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
    let error = client.delete_application(1).await.unwrap_err();
    assert_eq!(
        error.log_summary(),
        "redirect refused: the target is not on the configured server"
    );
    assert!(error.is_redirect_refused());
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

#[tokio::test]
async fn the_transmission_client_does_not_follow_a_redirect() {
    let (origin, _target) = redirecting_pair().await;
    let credentials = BasicCredentials::new("admin", "secret");
    let client = TransmissionClient::new(&origin.uri(), Some(&credentials)).unwrap();
    let error = client.session_get().await.unwrap_err();
    assert_eq!(
        error.log_summary(),
        "HTTP request failed (redirect refused: the target is not on the configured server)"
    );
}

#[tokio::test]
async fn a_redirect_loop_on_the_same_server_stops() {
    let server = MockServer::start().await;
    Mock::given(path("/api"))
        .respond_with(ResponseTemplate::new(307).insert_header("location", "/api"))
        .expect(6)
        .mount(&server)
        .await;
    let client = HttpClient::new(&server.uri(), Some("secret-key")).unwrap();
    let error = client.get::<serde_json::Value>("api").await.unwrap_err();
    assert_eq!(
        error.log_summary(),
        "HTTP request failed (redirect refused: more than 5 redirects)"
    );
}

#[tokio::test]
async fn a_refusal_names_its_reason() {
    let server = MockServer::start().await;
    Mock::given(path("/api"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/base/api"))
        .mount(&server)
        .await;
    let client = HttpClient::new(&server.uri(), Some("secret-key")).unwrap();
    let error = client.get::<serde_json::Value>("api").await.unwrap_err();
    assert_eq!(
        error.log_summary(),
        "HTTP request failed (redirect refused: only 307 and 308 keep the request method)"
    );
    assert!(error.is_redirect_refused());
}
