//! Cleanuparr first-run account setup and API-key retrieval (#785).
//!
//! Contract verified against Cleanuparr v2.11.3: `AuthController` (`/api/auth/...`) and
//! `AccountController` (`/api/account/api-key`). The setup routes need no authentication.
//! The account routes need the bearer token that `login` returns.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::downloads;
use crate::bounded_body::BoundedBody;
use crate::client::ApiError;

/// Cleanuparr rejects a shorter or longer user name (`CreateAccountRequest`).
const USERNAME_LEN: std::ops::RangeInclusive<usize> = 3..=50;
/// Cleanuparr rejects a shorter or longer password (`CreateAccountRequest`).
const PASSWORD_LEN: std::ops::RangeInclusive<usize> = 8..=128;
/// A `Retry-After` value larger than this is not a plausible lockout time.
const MAX_RETRY_AFTER_SECS: u64 = 86_400;

/// Client for the unauthenticated setup routes and the login route of Cleanuparr.
#[derive(Clone, Debug)]
pub struct CleanuparrBootstrap {
    base_url: String,
    client: reqwest::Client,
}

/// What `GET /api/auth/status` tells about the account.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub setup_completed: bool,
    /// Password login is off, because the account uses OIDC only.
    #[serde(default)]
    pub oidc_exclusive_mode: bool,
}

/// The answer to `POST /api/auth/setup/account`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateOutcome {
    /// Cleanuparr answered 201, so this call made the account.
    Created,
    /// Cleanuparr answered 409, so an account exists. The caller cannot tell who made it.
    Conflict,
}

/// A bearer token for the account routes. `Debug` does not print it.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(String);

impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionToken(<redacted>)")
    }
}

/// The answer to `POST /api/auth/login`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginOutcome {
    Session(SessionToken),
    /// The account has a second factor, which the operator cannot supply.
    TwoFactorRequired,
    InvalidCredentials,
    /// Cleanuparr answered 403: password login is off.
    PasswordLoginDisabled,
    /// Cleanuparr answered 429 or locked the account.
    RateLimited {
        retry_after: Option<Duration>,
    },
}

#[derive(Serialize)]
struct Credentials<'a> {
    username: &'a str,
    password: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginBody {
    requires_two_factor: bool,
    tokens: Option<TokenBody>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenBody {
    access_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiKeyBody {
    api_key: String,
}

/// Check the limits that Cleanuparr puts on a new account, before any request is sent.
///
/// # Errors
///
/// Returns a fixed sentence that names the limit. It holds no part of the input.
pub fn validate_account(username: &str, password: &str) -> Result<(), &'static str> {
    if !USERNAME_LEN.contains(&username.chars().count()) {
        return Err("the Cleanuparr user name must have 3 to 50 characters");
    }
    if !PASSWORD_LEN.contains(&password.chars().count()) {
        return Err("the Cleanuparr password must have 8 to 128 characters");
    }
    Ok(())
}

impl CleanuparrBootstrap {
    /// Create a client for the Cleanuparr root URL, such as `http://cleanuparr:11011`.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::Request`] when the HTTP client cannot be built.
    pub fn new(base_url: &str) -> Result<Self, ApiError> {
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            client: reqwest::Client::builder()
                // A redirect would replay the credentials on another host.
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(ApiError::Request)?,
        })
    }

    /// Read whether the first-run setup is complete.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or the answer has an unexpected shape.
    pub async fn status(&self) -> Result<AuthStatus, ApiError> {
        let url = format!("{}/api/auth/status", self.base_url);
        downloads::send(self.client.get(url))
            .await?
            .bounded_json()
            .await
    }

    /// Create the account. Cleanuparr generates the API key and leaves the setup open.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] on a timeout or on any status other than 201 and 409. After
    /// such an error the account may exist.
    pub async fn create_account(
        &self,
        username: &str,
        password: &str,
    ) -> Result<CreateOutcome, ApiError> {
        let url = format!("{}/api/auth/setup/account", self.base_url);
        let body = Credentials { username, password };
        let response = self
            .client
            .post(url)
            .json(&body)
            .send()
            .await
            .map_err(ApiError::Request)?;
        match response.status().as_u16() {
            201 => Ok(CreateOutcome::Created),
            409 => Ok(CreateOutcome::Conflict),
            status => Err(ApiError::ApiResponse {
                status,
                body: String::new(),
            }),
        }
    }

    /// Close the first-run setup.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when Cleanuparr does not answer with success.
    pub async fn complete_setup(&self) -> Result<(), ApiError> {
        let url = format!("{}/api/auth/setup/complete", self.base_url);
        downloads::send(self.client.post(url)).await.map(drop)
    }

    /// Log in with the account credentials.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] for a status that is not a known login answer, and for a 200
    /// answer that holds no token.
    pub async fn login(&self, username: &str, password: &str) -> Result<LoginOutcome, ApiError> {
        let url = format!("{}/api/auth/login", self.base_url);
        let body = Credentials { username, password };
        let response = self
            .client
            .post(url)
            .json(&body)
            .send()
            .await
            .map_err(ApiError::Request)?;
        match response.status().as_u16() {
            200 => {
                let parsed: LoginBody = response.bounded_json().await?;
                login_from_body(parsed)
            }
            401 => Ok(LoginOutcome::InvalidCredentials),
            403 => Ok(LoginOutcome::PasswordLoginDisabled),
            429 => Ok(LoginOutcome::RateLimited {
                retry_after: retry_after(&response),
            }),
            status => Err(ApiError::ApiResponse {
                status,
                body: String::new(),
            }),
        }
    }

    /// Read the API key of the logged-in account.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or the key is empty.
    pub async fn api_key(&self, session: &SessionToken) -> Result<String, ApiError> {
        let url = format!("{}/api/account/api-key", self.base_url);
        let body: ApiKeyBody = downloads::send(self.client.get(url).bearer_auth(&session.0))
            .await?
            .bounded_json()
            .await?;
        if body.api_key.trim().is_empty() {
            return Err(ApiError::OperationFailed {
                message: "Cleanuparr returned an empty API key".into(),
            });
        }
        Ok(body.api_key)
    }
}

fn login_from_body(body: LoginBody) -> Result<LoginOutcome, ApiError> {
    if body.requires_two_factor {
        return Ok(LoginOutcome::TwoFactorRequired);
    }
    match body.tokens {
        Some(tokens) if !tokens.access_token.is_empty() => {
            Ok(LoginOutcome::Session(SessionToken(tokens.access_token)))
        }
        _ => Err(ApiError::OperationFailed {
            message: "the Cleanuparr login answer holds no access token".into(),
        }),
    }
}

fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    let value = response.headers().get(reqwest::header::RETRY_AFTER)?;
    let parsed = value.to_str().ok().and_then(parse_retry_after);
    if parsed.is_none() {
        tracing::debug!("the Retry-After header of Cleanuparr is not a usable number of seconds");
    }
    parsed
}

/// Read the seconds form of `Retry-After`. The date form is not supported.
fn parse_retry_after(text: &str) -> Option<Duration> {
    let secs: u64 = text.trim().parse().ok()?;
    (secs <= MAX_RETRY_AFTER_SECS).then(|| Duration::from_secs(secs))
}

#[cfg(test)]
#[path = "bootstrap_tests.rs"]
mod tests;
