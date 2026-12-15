use super::*;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client(server: &MockServer) -> CleanuparrBootstrap {
    CleanuparrBootstrap::new(&server.uri()).expect("should construct")
}

fn login_ok(token: &str) -> serde_json::Value {
    serde_json::json!({
        "requiresTwoFactor": false,
        "loginToken": null,
        "tokens": {"accessToken": token, "refreshToken": "r", "expiresIn": 900}
    })
}

#[test]
fn validate_account_accepts_the_limits() {
    assert!(validate_account("abc", "12345678").is_ok());
    assert!(validate_account(&"u".repeat(50), &"p".repeat(128)).is_ok());
}

#[test]
fn validate_account_rejects_outside_the_limits_without_echoing_input() {
    for (user, pass) in [
        ("ab", "12345678"),
        ("abc", "1234567"),
        (&*"u".repeat(51), "12345678"),
        ("abc", &*"p".repeat(129)),
        ("", ""),
    ] {
        let message = validate_account(user, pass).expect_err("limits must hold");
        assert!(!message.contains(pass) || pass.is_empty());
    }
}

#[test]
fn session_token_debug_is_redacted() {
    let token = SessionToken("secret-token".into());
    assert!(!format!("{token:?}").contains("secret-token"));
    let outcome = LoginOutcome::Session(token);
    assert!(!format!("{outcome:?}").contains("secret-token"));
}

#[tokio::test]
async fn status_reads_setup_completed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/auth/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "setupCompleted": true, "plexLinked": false, "authBypassActive": false,
            "oidcEnabled": false, "oidcProviderName": "", "oidcExclusiveMode": false
        })))
        .expect(1)
        .mount(&server)
        .await;
    let status = client(&server).await.status().await.expect("status");
    assert!(status.setup_completed);
    assert!(!status.oidc_exclusive_mode);
}

#[tokio::test]
async fn status_rejects_an_answer_with_no_setup_flag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/auth/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    assert!(client(&server).await.status().await.is_err());
}

#[tokio::test]
async fn create_account_201_is_created_and_sends_credentials() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/setup/account"))
        .and(body_json(
            serde_json::json!({"username": "operator", "password": "hunter2hunter2"}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({"userId": "x"})))
        .expect(1)
        .mount(&server)
        .await;
    let outcome = client(&server)
        .await
        .create_account("operator", "hunter2hunter2")
        .await
        .expect("create");
    assert_eq!(outcome, CreateOutcome::Created);
}

#[tokio::test]
async fn create_account_409_is_conflict() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/setup/account"))
        .respond_with(ResponseTemplate::new(409))
        .mount(&server)
        .await;
    let outcome = client(&server)
        .await
        .create_account("operator", "hunter2hunter2")
        .await
        .expect("conflict is an outcome");
    assert_eq!(outcome, CreateOutcome::Conflict);
}

#[tokio::test]
async fn create_account_other_status_is_an_error_without_a_body() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/setup/account"))
        .respond_with(ResponseTemplate::new(400).set_body_string("echo hunter2hunter2"))
        .mount(&server)
        .await;
    let err = client(&server)
        .await
        .create_account("operator", "hunter2hunter2")
        .await
        .expect_err("400 is an error");
    assert!(!err.to_string().contains("hunter2"));
}

#[tokio::test]
async fn create_account_timeout_is_an_error_not_an_outcome() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/setup/account"))
        .respond_with(ResponseTemplate::new(201).set_delay(Duration::from_secs(2)))
        .mount(&server)
        .await;
    let short = CleanuparrBootstrap {
        base_url: server.uri(),
        client: reqwest::Client::builder()
            .timeout(Duration::from_millis(100))
            .build()
            .expect("client"),
    };
    let err = short
        .create_account("operator", "hunter2hunter2")
        .await
        .expect_err("timeout");
    assert!(matches!(err, ApiError::Request(_)));
}

#[tokio::test]
async fn complete_setup_posts_and_maps_conflict_to_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/setup/complete"))
        .respond_with(ResponseTemplate::new(200))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/auth/setup/complete"))
        .respond_with(ResponseTemplate::new(409))
        .mount(&server)
        .await;
    let bootstrap = client(&server).await;
    bootstrap.complete_setup().await.expect("first call");
    assert!(bootstrap.complete_setup().await.is_err());
}

#[tokio::test]
async fn login_returns_the_session_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(login_ok("tok")))
        .mount(&server)
        .await;
    let outcome = client(&server)
        .await
        .login("operator", "pw")
        .await
        .expect("login");
    assert_eq!(outcome, LoginOutcome::Session(SessionToken("tok".into())));
}

#[tokio::test]
async fn login_maps_each_failure_status() {
    let cases = [
        (401, LoginOutcome::InvalidCredentials),
        (403, LoginOutcome::PasswordLoginDisabled),
    ];
    for (status, expected) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/auth/login"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let outcome = client(&server).await.login("u", "p").await.expect("login");
        assert_eq!(outcome, expected, "status {status}");
    }
}

#[tokio::test]
async fn login_reports_two_factor_without_a_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "requiresTwoFactor": true, "loginToken": "lt"
        })))
        .mount(&server)
        .await;
    let outcome = client(&server).await.login("u", "p").await.expect("login");
    assert_eq!(outcome, LoginOutcome::TwoFactorRequired);
}

#[tokio::test]
async fn login_200_without_tokens_is_an_error() {
    let server = MockServer::start().await;
    for body in [
        serde_json::json!({"requiresTwoFactor": false}),
        serde_json::json!({"requiresTwoFactor": false, "tokens": {"accessToken": ""}}),
    ] {
        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/api/auth/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        assert!(client(&server).await.login("u", "p").await.is_err());
    }
}

#[tokio::test]
async fn login_rate_limit_reads_retry_after() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/login"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "120"))
        .mount(&server)
        .await;
    let outcome = client(&server).await.login("u", "p").await.expect("login");
    assert_eq!(
        outcome,
        LoginOutcome::RateLimited {
            retry_after: Some(Duration::from_secs(120))
        }
    );
}

#[tokio::test]
async fn login_rate_limit_ignores_a_bad_retry_after() {
    for value in ["soon", "-1", "99999999"] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/auth/login"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", value))
            .mount(&server)
            .await;
        let outcome = client(&server).await.login("u", "p").await.expect("login");
        assert_eq!(outcome, LoginOutcome::RateLimited { retry_after: None });
    }
}

#[tokio::test]
async fn login_unknown_status_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/login"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    assert!(client(&server).await.login("u", "p").await.is_err());
}

#[tokio::test]
async fn api_key_sends_the_bearer_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/account/api-key"))
        .and(header("Authorization", "Bearer tok"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"apiKey": "abc123"})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let key = client(&server)
        .await
        .api_key(&SessionToken("tok".into()))
        .await
        .expect("key");
    assert_eq!(key, "abc123");
}

#[tokio::test]
async fn api_key_rejects_an_empty_key_and_a_401() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/account/api-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"apiKey": " "})))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/account/api-key"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let bootstrap = client(&server).await;
    let token = SessionToken("tok".into());
    assert!(bootstrap.api_key(&token).await.is_err());
    assert!(bootstrap.api_key(&token).await.is_err());
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/login"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "http://evil.invalid/"))
        .mount(&server)
        .await;
    assert!(client(&server).await.login("u", "p").await.is_err());
}

mod properties {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn retry_after_never_panics_and_never_exceeds_the_cap(text in ".{0,40}") {
            if let Some(d) = parse_retry_after(&text) {
                prop_assert!(d.as_secs() <= MAX_RETRY_AFTER_SECS);
            }
        }

        #[test]
        fn retry_after_reads_every_number_within_the_cap(
            n in 0u64..=MAX_RETRY_AFTER_SECS,
            lead in "[ \t]{0,3}",
            trail in "[ \t]{0,3}",
        ) {
            let parsed = parse_retry_after(&format!("{lead}{n}{trail}"));
            prop_assert_eq!(parsed, Some(Duration::from_secs(n)));
        }

        #[test]
        fn retry_after_refuses_every_number_above_the_cap(n in (MAX_RETRY_AFTER_SECS + 1)..=u64::MAX) {
            prop_assert_eq!(parse_retry_after(&n.to_string()), None);
        }

        #[test]
        fn account_limits_count_characters_not_bytes(
            user in "[a-zé世🙂]{0,60}",
            pass in "[a-zé世🙂]{0,140}",
        ) {
            let user_ok = (3..=50).contains(&user.chars().count());
            let pass_ok = (8..=128).contains(&pass.chars().count());
            prop_assert_eq!(validate_account(&user, &pass).is_ok(), user_ok && pass_ok);
        }
    }

    #[test]
    fn three_multibyte_characters_are_a_valid_user_name() {
        assert!(validate_account("世世世", "世世世世世世世世").is_ok());
    }
}

#[test]
fn the_session_token_debug_names_the_type_and_hides_the_value() {
    let text = format!("{:?}", SessionToken("secret-token".into()));
    assert!(text.contains("SessionToken"), "{text}");
    assert!(text.contains("redacted"), "{text}");
}
