//! Houndarr first-run admin account setup (#786).
//!
//! Contract verified against Houndarr v1.13.3 (`src/houndarr/routes/pages.py`):
//! - `GET /login`: a 302 redirect to `/setup` identifies an uninitialized instance;
//!   a normal login page (200) identifies an existing setup.
//! - `POST /setup` takes form fields `username`, `password`, `password_confirm`;
//!   successful setup redirects 303 to `/login`, existing setup redirects 302,
//!   invalid input returns 422.
//! - Username normalization is trim/lowercase with 3–32 ASCII lowercase letters,
//!   digits, underscore, dot or dash; password minimum is eight characters.
//!
//! This client handles only the pre-authentication setup routes. After setup,
//! the caller uses [`HoundarrClient::new`](super::HoundarrClient::new) for login,
//! which establishes the session/CSRF cookies needed for authenticated mutations.

use std::time::Duration;

use crate::client::ApiError;

/// Houndarr rejects a shorter or longer user name.
const USERNAME_LEN: std::ops::RangeInclusive<usize> = 3..=32;
/// Houndarr rejects a shorter password.
const PASSWORD_MIN_LEN: usize = 8;
/// A `Retry-After` value larger than this is not a plausible lockout time.
const MAX_RETRY_AFTER_SECS: u64 = 86_400;

/// What `GET /login` tells about the account state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoundarrSetupStatus {
    /// GET /login redirected 302 to /setup — no account exists yet.
    Uninitialized,
    /// GET /login returned a normal login page — an account exists.
    Initialized,
}

/// The answer to `POST /setup`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoundarrCreateOutcome {
    /// Houndarr answered 303, so this call made the account.
    Created,
    /// Houndarr answered 302, so an account already exists.
    Conflict,
}

/// The answer to `POST /login` after setup, when checking whether the
/// supplied credentials work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoundarrLoginOutcome {
    /// Login succeeded and both cookies are present.
    Success,
    /// Houndarr answered 401: invalid credentials.
    InvalidCredentials,
    /// Houndarr answered 429 or locked the account.
    RateLimited { retry_after: Option<Duration> },
}

/// Client for the unauthenticated setup routes of Houndarr.
#[derive(Clone, Debug)]
pub struct HoundarrBootstrap {
    base_url: String,
    client: reqwest::Client,
}

/// Check the limits that Houndarr puts on a new admin account, before any
/// request is sent.
///
/// # Errors
///
/// Returns a fixed sentence that names the limit. It holds no part of the input.
pub fn validate_account(username: &str, password: &str) -> Result<(), &'static str> {
    if !USERNAME_LEN.contains(&username.chars().count()) {
        return Err("the Houndarr user name must have 3 to 32 characters");
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.' || c == '-')
    {
        return Err(
            "the Houndarr user name must contain only lowercase letters, digits, underscore, dot, or dash",
        );
    }
    if password.chars().count() < PASSWORD_MIN_LEN {
        return Err("the Houndarr password must have at least 8 characters");
    }
    Ok(())
}

impl HoundarrBootstrap {
    /// Create a client for the Houndarr root URL, such as `http://houndarr:8877`.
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

    /// Read whether the first-run setup is needed.
    ///
    /// GET /login: a 302 redirect to /setup means uninitialized; a 200 response
    /// (the login page) means an account already exists.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or the answer has an
    /// unexpected shape.
    pub async fn status(&self) -> Result<HoundarrSetupStatus, ApiError> {
        let url = format!("{}/login", self.base_url);
        let response = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(ApiError::Request)?;

        let status = response.status();
        if status == reqwest::StatusCode::FOUND {
            // 302 redirect — check that it goes to /setup
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if location.contains("/setup") {
                return Ok(HoundarrSetupStatus::Uninitialized);
            }
            // A 302 to somewhere else is unexpected; treat as initialized
            // to be safe (do not attempt setup against an unknown target).
            tracing::debug!(
                location,
                "Houndarr GET /login redirected to an unexpected location"
            );
            return Ok(HoundarrSetupStatus::Initialized);
        }
        if status.is_success() {
            // 200 login page — account exists
            return Ok(HoundarrSetupStatus::Initialized);
        }
        // Any other status is unexpected
        let status_code = status.as_u16();
        Err(ApiError::ApiResponse {
            status: status_code,
            body: String::new(),
        })
    }

    /// Create the admin account. Houndarr redirects 303 to /login on success.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] on a timeout or on any status other than 303
    /// and 302. After such an error the account may exist. A 422 is a
    /// configuration failure (invalid input); the caller should not retry.
    pub async fn create_account(
        &self,
        username: &str,
        password: &str,
    ) -> Result<HoundarrCreateOutcome, ApiError> {
        let url = format!("{}/setup", self.base_url);
        let response = self
            .client
            .post(&url)
            .form(&[
                ("username", username),
                ("password", password),
                ("password_confirm", password),
            ])
            .send()
            .await
            .map_err(ApiError::Request)?;

        match response.status().as_u16() {
            303 => Ok(HoundarrCreateOutcome::Created),
            302 => Ok(HoundarrCreateOutcome::Conflict),
            422 => Err(ApiError::OperationFailed {
                message: "Houndarr rejected the setup form (422): check the user name and password limits".to_string(),
            }),
            status => Err(ApiError::ApiResponse {
                status,
                body: String::new(),
            }),
        }
    }

    /// Log in with the account credentials to verify the setup succeeded.
    ///
    /// This is a lightweight check that does not establish a full session —
    /// it only confirms the credentials work. The caller should use
    /// [`HoundarrClient::new`](super::HoundarrClient::new) for the real session.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] for a status that is not a known login answer.
    pub async fn login(
        &self,
        username: &str,
        password: &str,
    ) -> Result<HoundarrLoginOutcome, ApiError> {
        let url = format!("{}/login", self.base_url);
        let response = self
            .client
            .post(&url)
            .form(&[("username", username), ("password", password)])
            .send()
            .await
            .map_err(ApiError::Request)?;

        let status = response.status();
        if status.is_redirection() {
            // Check that both cookies are present
            let set_cookie: Vec<&str> = response
                .headers()
                .get_all(reqwest::header::SET_COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .collect();
            let has_session = set_cookie
                .iter()
                .any(|h| h.starts_with("houndarr_session="));
            let has_csrf = set_cookie.iter().any(|h| h.starts_with("houndarr_csrf="));
            if has_session && has_csrf {
                return Ok(HoundarrLoginOutcome::Success);
            }
            return Err(ApiError::OperationFailed {
                message: "Houndarr login redirected but set no session or CSRF cookie".to_string(),
            });
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Ok(HoundarrLoginOutcome::InvalidCredentials);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Ok(HoundarrLoginOutcome::RateLimited {
                retry_after: retry_after(&response),
            });
        }
        let status_code = status.as_u16();
        Err(ApiError::ApiResponse {
            status: status_code,
            body: String::new(),
        })
    }
}

fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    let value = response.headers().get(reqwest::header::RETRY_AFTER)?;
    let parsed = value.to_str().ok().and_then(parse_retry_after);
    if parsed.is_none() {
        tracing::debug!("the Retry-After header of Houndarr is not a usable number of seconds");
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
