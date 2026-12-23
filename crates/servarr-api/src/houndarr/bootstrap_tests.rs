//! Tests for the Houndarr first-run bootstrap client (#786).

use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn validate_account_accepts_a_valid_name_and_password() {
    assert!(validate_account("admin", "password123").is_ok());
    assert!(validate_account("test_user", "longpassword").is_ok());
    assert!(validate_account("user.name", "12345678").is_ok());
    assert!(validate_account("user-name", "abcdefgh").is_ok());
}

#[test]
fn validate_account_rejects_a_short_username() {
    let err = validate_account("ab", "password123").unwrap_err();
    assert!(err.contains("3 to 32"), "got: {err}");
}

#[test]
fn validate_account_rejects_a_long_username() {
    let long_name = "a".repeat(33);
    let err = validate_account(&long_name, "password123").unwrap_err();
    assert!(err.contains("3 to 32"), "got: {err}");
}

#[test]
fn validate_account_rejects_uppercase_in_username() {
    let err = validate_account("Admin", "password123").unwrap_err();
    assert!(err.contains("lowercase"), "got: {err}");
}

#[test]
fn validate_account_rejects_invalid_chars_in_username() {
    let err = validate_account("user@name", "password123").unwrap_err();
    assert!(
        err.contains("lowercase letters, digits, underscore, dot, or dash"),
        "got: {err}"
    );
}

#[test]
fn validate_account_rejects_a_short_password() {
    let err = validate_account("admin", "short").unwrap_err();
    assert!(err.contains("at least 8"), "got: {err}");
}

#[tokio::test]
async fn status_detects_uninitialized_instance() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/setup"))
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let status = bootstrap.status().await.unwrap();
    assert_eq!(status, HoundarrSetupStatus::Uninitialized);
}

#[tokio::test]
async fn status_detects_initialized_instance() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>login page</html>"))
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let status = bootstrap.status().await.unwrap();
    assert_eq!(status, HoundarrSetupStatus::Initialized);
}

#[tokio::test]
async fn status_refuses_an_unexpected_redirect() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/dashboard"))
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let error = bootstrap.status().await.unwrap_err();
    assert!(error.to_string().contains("unexpected location"), "{error}");
}

#[tokio::test]
async fn create_account_returns_created_on_303() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/setup"))
        .respond_with(ResponseTemplate::new(303).insert_header("Location", "/login"))
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let outcome = bootstrap
        .create_account("admin", "password123")
        .await
        .unwrap();
    assert_eq!(outcome, HoundarrCreateOutcome::Created);
}

#[tokio::test]
async fn create_account_returns_conflict_on_302() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/setup"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/login"))
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let outcome = bootstrap
        .create_account("admin", "password123")
        .await
        .unwrap();
    assert_eq!(outcome, HoundarrCreateOutcome::Conflict);
}

#[tokio::test]
async fn create_account_rejects_422_with_a_clear_message() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/setup"))
        .respond_with(ResponseTemplate::new(422).set_body_string("Invalid input"))
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let err = bootstrap
        .create_account("admin", "short")
        .await
        .unwrap_err();
    assert!(
        matches!(err, ApiError::ApiResponse { status: 422, .. }),
        "got: {err}"
    );
}

#[tokio::test]
async fn login_succeeds_when_both_cookies_are_present() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(
            ResponseTemplate::new(303)
                .insert_header("Location", "/")
                .append_header(
                    "Set-Cookie",
                    "houndarr_session=sess-token; Path=/; HttpOnly",
                )
                .append_header("Set-Cookie", "houndarr_csrf=csrf-token; Path=/"),
        )
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let outcome = bootstrap.login("admin", "password123").await.unwrap();
    assert_eq!(outcome, HoundarrLoginOutcome::Success);
}

#[tokio::test]
async fn login_fails_when_session_cookie_is_missing() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(
            ResponseTemplate::new(303)
                .insert_header("Location", "/")
                .append_header("Set-Cookie", "houndarr_csrf=csrf-token; Path=/"),
        )
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let err = bootstrap.login("admin", "password123").await.unwrap_err();
    match err {
        ApiError::OperationFailed { message } => {
            assert!(message.contains("session or CSRF cookie"), "got: {message}");
        }
        other => panic!("expected OperationFailed, got: {other}"),
    }
}

#[tokio::test]
async fn login_fails_when_session_cookie_is_cleared() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(
            ResponseTemplate::new(303)
                .insert_header("Location", "/")
                .append_header("Set-Cookie", "houndarr_session=; Path=/; Max-Age=0")
                .append_header("Set-Cookie", "houndarr_csrf=csrf-token; Path=/"),
        )
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let err = bootstrap.login("admin", "password123").await.unwrap_err();
    match err {
        ApiError::OperationFailed { message } => {
            assert!(message.contains("session or CSRF cookie"), "got: {message}");
        }
        other => panic!("expected OperationFailed, got: {other}"),
    }
}

#[tokio::test]
async fn login_detects_invalid_credentials() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(ResponseTemplate::new(401).set_body_string("Invalid credentials"))
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let outcome = bootstrap.login("admin", "wrong").await.unwrap();
    assert_eq!(outcome, HoundarrLoginOutcome::InvalidCredentials);
}

#[tokio::test]
async fn login_detects_rate_limiting() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "60")
                .set_body_string("Too many attempts"),
        )
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let outcome = bootstrap.login("admin", "password123").await.unwrap();
    match outcome {
        HoundarrLoginOutcome::RateLimited { retry_after } => {
            assert_eq!(retry_after, Some(std::time::Duration::from_secs(60)));
        }
        other => panic!("expected RateLimited, got: {other:?}"),
    }
}

#[tokio::test]
async fn login_ignores_an_unreasonable_retry_after() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "999999")
                .set_body_string("Too many attempts"),
        )
        .mount(&server)
        .await;

    let bootstrap = HoundarrBootstrap::new(&server.uri()).unwrap();
    let outcome = bootstrap.login("admin", "password123").await.unwrap();
    match outcome {
        HoundarrLoginOutcome::RateLimited { retry_after } => {
            assert_eq!(retry_after, None);
        }
        other => panic!("expected RateLimited, got: {other:?}"),
    }
}

mod retry_after_properties {
    use super::super::{MAX_RETRY_AFTER_SECS, parse_retry_after};
    use proptest::prelude::*;
    use std::time::Duration;

    proptest! {
        #[test]
        fn never_panics_and_never_exceeds_the_cap(text in ".{0,40}") {
            if let Some(d) = parse_retry_after(&text) {
                prop_assert!(d.as_secs() <= MAX_RETRY_AFTER_SECS);
            }
        }

        #[test]
        fn reads_every_number_within_the_cap(n in 0u64..=MAX_RETRY_AFTER_SECS) {
            let parsed = parse_retry_after(&format!(" {n} "));
            prop_assert_eq!(parsed, Some(Duration::from_secs(n)));
        }
    }
}
