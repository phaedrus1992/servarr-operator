//! Houndarr API client: session/CSRF form automation (#606).
//!
//! Houndarr has no JSON API for instance registration — only a read-only
//! dashboard widget, logs, status, and a run-now trigger. Confirmed against
//! Houndarr v1.13.2 source (github.com/av1155/houndarr):
//!
//! - `POST /login` (form: `username`, `password`) sets a `houndarr_session`
//!   cookie (`HttpOnly`, signed) and a `houndarr_csrf` cookie (plain,
//!   readable) on success — a 303 redirect. Bad credentials answer 401;
//!   rate-limited answers 429 (both re-render the login page).
//! - Every mutating request (POST/PUT/PATCH/DELETE) must echo the
//!   `houndarr_csrf` cookie's value back via the `X-CSRF-Token` header
//!   (double-submit CSRF; `houndarr.auth.csrf.validate_csrf`). The same
//!   value is also accepted as a `csrf_token` form field for plain HTML
//!   form submissions, but that path makes `validate_csrf` call
//!   `request.form()` itself before the route's own `Form()` params get
//!   parsed, consuming the body stream first -- every other field comes
//!   back "missing" (422) as a result. Always use the header.
//! - `GET /api/status` returns `{"instances": [{"name", "type", ...}, ...]}`
//!   JSON — listing registered instances needs no HTML scraping.
//! - `POST /settings/instances` (form: `name`, `type`, `url`, `api_key`,
//!   plus policy fields that default server-side) is the only way to
//!   register an instance; a 200 (HTMX partial) or 303 both mean success.
//!   Also requires `connection_verified=true` -- without it the server
//!   rejects the create outright with "Test connection successfully before
//!   adding." (`services/instance_submit.py`). The server re-probes the
//!   *arr instance itself either way, so this is just satisfying a UI-state
//!   flag, not skipping real validation.
//!
//! This client tracks the session/CSRF cookies itself rather than via
//! reqwest's cookie jar, so behavior stays deterministic and testable
//! against wiremock. This is explicitly a stopgap (per the design spec)
//! pending #775's investigation into a proper upstream JSON API.

use crate::bounded_body::BoundedBody;
use serde::Deserialize;

use crate::client::ApiError;
use crate::cross_app_sync::{CrossAppSync, RegisteredArrInstance};

mod bootstrap;
mod edit_form;
mod search_modes;

pub use bootstrap::{
    HoundarrBootstrap, HoundarrCreateOutcome, HoundarrLoginOutcome, HoundarrSetupStatus,
    validate_account,
};
pub use edit_form::{InstanceForm, SearchModeFlags};
pub use search_modes::HoundarrSearchModes;

const SESSION_COOKIE_NAME: &str = "houndarr_session";
const CSRF_COOKIE_NAME: &str = "houndarr_csrf";
const SUPPORTED_KINDS: &[&str] = &["sonarr", "radarr", "lidarr", "readarr"];

/// Check whether a `Location` header points to the given path.
///
/// The Location can be a relative path (`/login`) or an absolute URL
/// (`http://host/login`). Only the path component is compared, without the
/// query or fragment. A path that merely contains the target does not match.
fn location_is_path(location: &str, path: &str) -> bool {
    // Try to parse as an absolute URL first.
    if let Ok(url) = url::Url::parse(location) {
        return url.path() == path;
    }
    // A relative value: cut the query and fragment off.
    location.split(['?', '#']).next() == Some(path)
}

/// Client for Houndarr's session/CSRF-authenticated instance-registration UI.
#[derive(Clone)]
pub struct HoundarrClient {
    base_url: String,
    client: reqwest::Client,
    cookie_header: String,
    csrf_token: String,
    search_modes: HoundarrSearchModes,
}

impl std::fmt::Debug for HoundarrClient {
    /// Redacts `cookie_header` and `csrf_token` — both carry an authenticated
    /// Houndarr admin session and must never appear in logs (e.g. via
    /// `tracing::debug!(?client, ...)`).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HoundarrClient")
            .field("base_url", &self.base_url)
            .field("client", &self.client)
            .field("cookie_header", &"<redacted>")
            .field("csrf_token", &"<redacted>")
            .finish()
    }
}

#[derive(Deserialize)]
struct StatusEnvelope {
    instances: Vec<StatusInstance>,
}

#[derive(Deserialize)]
struct StatusInstance {
    /// The upstream instance ID. Houndarr always reports it; the default only
    /// keeps an older or trimmed status payload from failing the whole read.
    #[serde(default)]
    id: i64,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    missing_enabled: bool,
    #[serde(default)]
    cutoff_enabled: bool,
    #[serde(default)]
    upgrade_enabled: bool,
}

/// A registered instance as `/api/status` reports it (#924).
///
/// The status endpoint gives the upstream ID, the name, the kind, and the
/// three search modes, but not the URL. The URL comes from the edit form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredInstance {
    /// The upstream instance ID.
    pub id: i64,
    /// The instance name.
    pub name: String,
    /// The *arr kind (`sonarr`, `radarr`, ...).
    pub kind: String,
    /// The three search modes the instance currently runs.
    pub modes: SearchModeFlags,
}

/// Extract a cookie's plain value from a list of raw `Set-Cookie` header
/// values, e.g. `"houndarr_csrf=abc123; Path=/; SameSite=Lax"` -> `"abc123"`.
fn extract_cookie_value(set_cookie_headers: &[&str], name: &str) -> Option<String> {
    set_cookie_headers.iter().find_map(|h| {
        let (n, rest) = h.split_once('=')?;
        if n.trim() == name {
            // A clearing `Set-Cookie` has an empty value, which is no session.
            let value = rest.split(';').next().unwrap_or("");
            // Python servers send an empty value as two quote characters.
            (!value.trim_matches('"').is_empty()).then(|| value.to_string())
        } else {
            None
        }
    })
}

impl HoundarrClient {
    /// Log in and establish a session with Houndarr.
    ///
    /// `base_url` should be the root URL (e.g. `http://houndarr:8877`).
    ///
    /// # Errors
    ///
    /// Returns `ApiError::OperationFailed` on invalid credentials (401),
    /// rate limiting (429), or if the login response is missing either
    /// expected cookie. Returns `ApiError::ApiResponse` for any other
    /// non-redirect status. See [`ApiError`] for other failure modes.
    pub async fn new(base_url: &str, username: &str, password: &str) -> Result<Self, ApiError> {
        let base_url = base_url.trim_end_matches('/').to_string();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(ApiError::from)?;

        let resp = client
            .post(format!("{base_url}/login"))
            .form(&[("username", username), ("password", password)])
            .send()
            .await
            .map_err(ApiError::from)?;

        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ApiError::OperationFailed {
                message: "Houndarr login rejected: invalid credentials".to_string(),
            });
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(ApiError::OperationFailed {
                message: "Houndarr login rate-limited; retry later".to_string(),
            });
        }
        if !status.is_redirection() {
            let status = status.as_u16();
            let body = resp.bounded_text().await.unwrap_or_else(|e| {
                tracing::debug!(error = %e, "failed to read Houndarr error response body");
                String::new()
            });
            return Err(ApiError::ApiResponse { status, body });
        }

        let set_cookie: Vec<&str> = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| {
                v.to_str().ok().or_else(|| {
                    tracing::debug!(
                        "Houndarr Set-Cookie header was not valid UTF-8/ASCII, skipping"
                    );
                    None
                })
            })
            .collect();
        let session = extract_cookie_value(&set_cookie, SESSION_COOKIE_NAME).ok_or_else(|| {
            ApiError::OperationFailed {
                message: "Houndarr login succeeded but set no session cookie".to_string(),
            }
        })?;
        let csrf = extract_cookie_value(&set_cookie, CSRF_COOKIE_NAME).ok_or_else(|| {
            ApiError::OperationFailed {
                message: "Houndarr login succeeded but set no CSRF cookie".to_string(),
            }
        })?;

        Ok(Self {
            base_url,
            client,
            cookie_header: format!("{SESSION_COOKIE_NAME}={session}; {CSRF_COOKIE_NAME}={csrf}"),
            csrf_token: csrf,
            search_modes: HoundarrSearchModes::default(),
        })
    }

    /// Set the search modes of the instances that this client registers.
    #[must_use]
    pub fn with_search_modes(mut self, search_modes: HoundarrSearchModes) -> Self {
        self.search_modes = search_modes;
        self
    }

    /// Read the new instance back, so a success status is not the only proof.
    async fn confirm_registered(&self, kind: &str, name: &str) -> Result<(), ApiError> {
        // The create form is already sent, so a failed read proves nothing about it (#1017).
        let names = self
            .list_registered(kind)
            .await
            .map_err(|e| {
                let detail = e.log_summary();
                tracing::warn!(kind, name, error = %detail, "cannot read the new Houndarr instance back");
                ApiError::Transport {
                    kind: "the registration read-back failed",
                    detail,
                }
            })?;
        if names.iter().any(|n| n == name) {
            Ok(())
        } else {
            tracing::warn!(
                kind,
                name,
                "Houndarr accepted the form but created no instance"
            );
            Err(ApiError::Rejected(
                "Houndarr accepted the form but did not create the instance",
            ))
        }
    }

    fn create_form(
        &self,
        kind: &str,
        instance: &RegisteredArrInstance,
    ) -> Vec<(&'static str, String)> {
        let mut form = vec![
            ("name", instance.name.clone()),
            ("type", kind.to_string()),
            ("url", instance.base_url.clone()),
            ("api_key", instance.api_key.clone()),
            ("connection_verified", "true".to_string()),
        ];
        form.extend(self.search_modes.form_fields());
        form
    }

    fn validate_kind(kind: &str) -> Result<(), ApiError> {
        if SUPPORTED_KINDS.contains(&kind) {
            Ok(())
        } else {
            Err(ApiError::OperationFailed {
                message: format!("Houndarr does not support *arr kind: {kind}"),
            })
        }
    }

    /// Fetch `/api/status` and return the instances it reports.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::Request`] when the request fails,
    /// [`ApiError::Rejected`] when Houndarr redirects to `/login`, and
    /// [`ApiError::ApiResponse`] for any other non-success status.
    async fn status_instances(&self) -> Result<Vec<StatusInstance>, ApiError> {
        let resp = self
            .client
            .get(format!("{}/api/status", self.base_url))
            .header(reqwest::header::COOKIE, &self.cookie_header)
            .send()
            .await
            .map_err(ApiError::from)?;
        refuse_login_redirect(&resp)?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.bounded_text().await.unwrap_or_else(|e| {
                tracing::debug!(error = %e, "failed to read Houndarr error response body");
                String::new()
            });
            return Err(ApiError::ApiResponse { status, body });
        }

        let envelope: StatusEnvelope = resp.bounded_json().await?;
        Ok(envelope.instances)
    }

    /// List the registered instances of one kind, with their IDs and search
    /// modes (#924).
    ///
    /// `/api/status` does not report the URL. The caller that needs the URL
    /// reads the edit form with [`HoundarrClient::get_instance_form`].
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::OperationFailed`] if `kind` is not one Houndarr
    /// supports, and [`ApiError::Rejected`] when Houndarr redirects to `/login`.
    /// See [`ApiError`] for other failure modes.
    pub async fn list_instances(&self, kind: &str) -> Result<Vec<RegisteredInstance>, ApiError> {
        Self::validate_kind(kind)?;
        Ok(self
            .status_instances()
            .await?
            .into_iter()
            .filter(|i| i.kind == kind)
            .map(|i| RegisteredInstance {
                id: i.id,
                name: i.name,
                kind: i.kind,
                modes: SearchModeFlags {
                    missing: i.missing_enabled,
                    cutoff: i.cutoff_enabled,
                    upgrade: i.upgrade_enabled,
                },
            })
            .collect())
    }

    /// Read and validate the edit form of one instance (#924).
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::Rejected`] when Houndarr redirects to `/login`,
    /// [`ApiError::ApiResponse`] for any other non-success status (404 when
    /// the instance is gone), and [`ApiError::UnexpectedPage`] when the page
    /// is not the expected edit form. See [`crate::edit_form`] for the
    /// validation rules.
    pub async fn get_instance_form(&self, instance_id: i64) -> Result<InstanceForm, ApiError> {
        let resp = self
            .client
            .get(format!(
                "{}/settings/instances/{instance_id}/edit",
                self.base_url
            ))
            .header(reqwest::header::COOKIE, &self.cookie_header)
            .send()
            .await
            .map_err(ApiError::from)?;
        refuse_login_redirect(&resp)?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.bounded_text().await.unwrap_or_else(|e| {
                tracing::debug!(error = %e, "failed to read Houndarr error response body");
                String::new()
            });
            return Err(ApiError::ApiResponse { status, body });
        }

        let html = resp.bounded_text().await?;
        edit_form::parse_edit_form(&html, instance_id)
    }

    /// Set the three search modes of one instance, changing nothing else
    /// (#924).
    ///
    /// Reads the edit form, compares its modes with `desired`, and writes the
    /// form back only when they differ. The write preserves every unmodeled
    /// control, keeps the stored API key, and sets `connection_verified`.
    /// After the write it reads `/api/status` back and checks the three
    /// booleans, so a success status alone is not proof.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::Rejected`] when Houndarr redirects to `/login`,
    /// [`ApiError::OperationFailed`] when the readback disagrees, and
    /// [`ApiError::UnexpectedPage`] when the page is not the expected edit form.
    /// See [`ApiError`] for other failure modes.
    pub async fn update_instance_search_modes(
        &self,
        instance_id: i64,
        desired: SearchModeFlags,
    ) -> Result<(), ApiError> {
        let form = self.get_instance_form(instance_id).await?;
        if form.modes() == desired {
            tracing::debug!(
                instance_id,
                "Houndarr instance already has the desired search modes"
            );
            return Ok(());
        }

        let resp = self
            .client
            .post(format!(
                "{}/settings/instances/{instance_id}",
                self.base_url
            ))
            .header(reqwest::header::COOKIE, &self.cookie_header)
            .header("X-CSRF-Token", self.csrf_token.as_str())
            .form(&form.update_body(desired))
            .send()
            .await
            .map_err(ApiError::from)?;

        refuse_login_redirect(&resp)?;
        let status = resp.status();
        if !status.is_redirection() && !status.is_success() {
            let status = status.as_u16();
            let body = resp.bounded_text().await.unwrap_or_else(|e| {
                tracing::debug!(error = %e, "failed to read Houndarr error response body");
                String::new()
            });
            return Err(ApiError::ApiResponse { status, body });
        }

        self.confirm_instance_modes(instance_id, desired).await
    }

    /// Read the instance back and check that the three modes took effect.
    async fn confirm_instance_modes(
        &self,
        instance_id: i64,
        desired: SearchModeFlags,
    ) -> Result<(), ApiError> {
        let instance = self
            .status_instances()
            .await?
            .into_iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| ApiError::OperationFailed {
                message: format!(
                    "Houndarr accepted the update but instance {instance_id} is gone from /api/status"
                ),
            })?;
        let actual = SearchModeFlags {
            missing: instance.missing_enabled,
            cutoff: instance.cutoff_enabled,
            upgrade: instance.upgrade_enabled,
        };
        if actual == desired {
            Ok(())
        } else {
            tracing::warn!(
                instance_id,
                "Houndarr accepted the update but the search modes did not change"
            );
            Err(ApiError::OperationFailed {
                message: format!(
                    "Houndarr accepted the update but instance {instance_id} still reports different search modes"
                ),
            })
        }
    }
}

/// A redirect to `/login` means the session expired or the CSRF token rotated.
/// The client follows no redirect, so each request checks for one.
fn refuse_login_redirect(resp: &reqwest::Response) -> Result<(), ApiError> {
    let redirects_to_login = resp.status().is_redirection()
        && resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|location| location_is_path(location, "/login"));
    if redirects_to_login {
        return Err(ApiError::Rejected(
            "Houndarr redirected to /login; session expired or CSRF token rotated mid-sync",
        ));
    }
    Ok(())
}

impl CrossAppSync for HoundarrClient {
    /// # Errors
    ///
    /// Returns `ApiError::OperationFailed` if `kind` is not one Houndarr
    /// supports. See [`ApiError`] for other failure modes.
    async fn list_registered(&self, kind: &str) -> Result<Vec<String>, ApiError> {
        Self::validate_kind(kind)?;
        Ok(self
            .status_instances()
            .await?
            .into_iter()
            .filter(|i| i.kind == kind)
            .map(|i| i.name)
            .collect())
    }

    /// # Errors
    ///
    /// Returns `ApiError::OperationFailed` if `kind` is not one Houndarr supports,
    /// [`ApiError::Rejected`] when Houndarr redirects to `/login` or creates no instance,
    /// [`ApiError::ApiResponse`] for a failure status of the create form, and
    /// [`ApiError::Transport`] when the read-back fails. See [`ApiError`] for other modes.
    async fn register(&self, kind: &str, instance: &RegisteredArrInstance) -> Result<(), ApiError> {
        Self::validate_kind(kind)?;
        // The CSRF token MUST go in the X-CSRF-Token header, not a `csrf_token` form
        // field. Houndarr's CSRF check (auth/csrf.py) only calls `request.form()`
        // itself when the header is absent; that call consumes the body stream
        // before the route's own Form() params get parsed, so every other field
        // (name/type/url/api_key) comes back "missing" if csrf_token rides in the
        // form body instead.
        let resp = self
            .client
            .post(format!("{}/settings/instances", self.base_url))
            .header(reqwest::header::COOKIE, &self.cookie_header)
            .header("X-CSRF-Token", self.csrf_token.as_str())
            // `connection_verified` gates instance_submit.submit_create -- the
            // server independently re-probes the *arr instance regardless of this
            // flag's value (services/instance_submit.py's _verify_remote), so it's
            // not a trust-me bypass, just the UI's "I ran the test" checkbox state.
            .form(&self.create_form(kind, instance))
            .send()
            .await
            .map_err(ApiError::from)?;

        // A login redirect is not the documented "303 = created" answer.
        refuse_login_redirect(&resp)?;
        let status = resp.status();
        if status.is_redirection() || status.is_success() {
            self.confirm_registered(kind, &instance.name).await
        } else {
            let status = status.as_u16();
            let body = resp.bounded_text().await.unwrap_or_else(|e| {
                tracing::debug!(error = %e, "failed to read Houndarr error response body");
                String::new()
            });
            Err(ApiError::ApiResponse { status, body })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use wiremock::matchers::{body_string_contains, header, method, path};

    proptest! {
        // extract_cookie_value must recover the exact value for the named cookie
        // regardless of trailing attributes (Path, SameSite, HttpOnly, ...) or
        // other unrelated Set-Cookie headers present in the same response.
        #[test]
        fn extract_cookie_value_recovers_arbitrary_values(
            name in "[a-z_]{1,20}",
            value in "[a-zA-Z0-9._~-]{0,40}",
            attrs in "[a-zA-Z=/; ]{0,30}",
            other_name in "[a-z_]{1,20}",
            other_value in "[a-zA-Z0-9._~-]{0,20}",
        ) {
            prop_assume!(name != other_name);
            let target = format!("{name}={value}; {attrs}");
            let other = format!("{other_name}={other_value}");
            let headers = [other.as_str(), target.as_str()];

            let extracted = extract_cookie_value(&headers, &name);
            prop_assert_eq!(extracted, (!value.is_empty()).then_some(value));
        }

        // A cookie name that never appears must yield None, not a panic or a
        // false match against an unrelated cookie's value.
        #[test]
        fn extract_cookie_value_returns_none_when_absent(
            headers in prop::collection::vec("[a-z_]{1,20}=[a-zA-Z0-9._~-]{0,20}", 0..5),
            missing_name in "[a-z_]{1,20}",
        ) {
            prop_assume!(headers.iter().all(|h| !h.starts_with(&format!("{missing_name}="))));
            let refs: Vec<&str> = headers.iter().map(String::as_str).collect();
            prop_assert_eq!(extract_cookie_value(&refs, &missing_name), None);
        }
    }
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn mount_successful_login(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/login"))
            .respond_with(
                ResponseTemplate::new(303)
                    .insert_header("Location", "/")
                    .append_header(
                        "Set-Cookie",
                        "houndarr_session=sess-token; Path=/; HttpOnly; SameSite=Lax",
                    )
                    .append_header(
                        "Set-Cookie",
                        "houndarr_csrf=csrf-token; Path=/; SameSite=Lax",
                    ),
            )
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn new_debug_output_does_not_leak_session_or_csrf() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .expect("should log in");
        let debug_output = format!("{client:?}");

        assert!(
            !debug_output.contains("sess-token"),
            "session cookie leaked into Debug output: {debug_output}"
        );
        assert!(
            !debug_output.contains("csrf-token"),
            "CSRF token leaked into Debug output: {debug_output}"
        );
    }

    #[tokio::test]
    async fn new_extracts_session_and_csrf_cookies_on_success() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .expect("should log in");

        assert_eq!(
            client.cookie_header,
            "houndarr_session=sess-token; houndarr_csrf=csrf-token"
        );
        assert_eq!(client.csrf_token, "csrf-token");
    }

    #[tokio::test]
    async fn new_rejects_invalid_credentials() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/login"))
            .respond_with(ResponseTemplate::new(401).set_body_string("Invalid credentials."))
            .mount(&server)
            .await;

        let err = HoundarrClient::new(&server.uri(), "admin", "wrong")
            .await
            .unwrap_err();
        match err {
            ApiError::OperationFailed { message } => {
                assert!(message.contains("invalid credentials"), "got: {message}");
            }
            other => panic!("expected OperationFailed, got: {other}"),
        }
    }

    #[tokio::test]
    async fn new_rejects_rate_limited_login() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/login"))
            .respond_with(ResponseTemplate::new(429).set_body_string("Too many attempts."))
            .mount(&server)
            .await;

        let err = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap_err();
        match err {
            ApiError::OperationFailed { message } => {
                assert!(message.contains("rate-limited"), "got: {message}");
            }
            other => panic!("expected OperationFailed, got: {other}"),
        }
    }

    #[tokio::test]
    async fn new_errors_when_session_cookie_missing() {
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

        let err = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap_err();
        match err {
            ApiError::OperationFailed { message } => {
                assert!(message.contains("session cookie"), "got: {message}");
            }
            other => panic!("expected OperationFailed, got: {other}"),
        }
    }

    #[tokio::test]
    async fn list_registered_filters_by_kind_from_status_json() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .and(header(
                "Cookie",
                "houndarr_session=sess-token; houndarr_csrf=csrf-token",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "instances": [
                    {"name": "Sonarr1", "type": "sonarr"},
                    {"name": "Radarr1", "type": "radarr"},
                    {"name": "Sonarr2", "type": "sonarr"},
                ],
                "recent_searches": []
            })))
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let names = client.list_registered("sonarr").await.expect("should list");

        assert_eq!(names, vec!["Sonarr1".to_string(), "Sonarr2".to_string()]);
    }

    #[tokio::test]
    async fn list_registered_rejects_unsupported_kind() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let err = client.list_registered("plex").await.unwrap_err();
        match err {
            ApiError::OperationFailed { message } => assert!(message.contains("plex")),
            other => panic!("expected OperationFailed, got: {other}"),
        }
    }

    async fn mount_status(server: &MockServer, name: &str, kind: &str) {
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "instances": [{ "name": name, "type": kind }]
            })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn register_sends_only_the_values_that_are_set() {
        let unset = submitted_form(HoundarrSearchModes::default()).await;
        assert!(!unset.contains("batch_size"), "{unset}");
        assert!(!unset.contains("hourly_cap"), "{unset}");

        let set = submitted_form(HoundarrSearchModes {
            batch_size: Some(5),
            hourly_cap: Some(0),
            sonarr_search_mode: Some("season_context"),
            ..Default::default()
        })
        .await;
        assert!(set.contains("batch_size=5"), "{set}");
        assert!(set.contains("hourly_cap=0"), "{set}");
        assert!(set.contains("sonarr_search_mode=season_context"), "{set}");
    }

    /// Register one Sonarr instance and return the form that Houndarr received.
    async fn submitted_form(modes: HoundarrSearchModes) -> String {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("POST"))
            .and(path("/settings/instances"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        mount_status(&server, "Sonarr1", "sonarr").await;
        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap()
            .with_search_modes(modes);
        let instance = RegisteredArrInstance {
            name: "Sonarr1".to_string(),
            base_url: "http://sonarr:8989".to_string(),
            api_key: "key".to_string(),
        };
        client.register("sonarr", &instance).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let create = requests
            .iter()
            .find(|r| r.url.path() == "/settings/instances")
            .unwrap();
        String::from_utf8(create.body.clone()).unwrap()
    }

    #[tokio::test]
    async fn register_turns_every_search_mode_on_by_default() {
        let form = submitted_form(HoundarrSearchModes::default()).await;
        for field in ["missing_enabled", "cutoff_enabled", "upgrade_enabled"] {
            assert!(form.contains(&format!("{field}=on")), "{form}");
        }
    }

    #[tokio::test]
    async fn register_omits_a_disabled_search_mode() {
        let form = submitted_form(HoundarrSearchModes {
            missing: true,
            cutoff: false,
            upgrade: false,
            ..Default::default()
        })
        .await;
        assert!(form.contains("missing_enabled=on"), "{form}");
        assert!(!form.contains("cutoff_enabled"), "{form}");
        assert!(!form.contains("upgrade_enabled"), "{form}");
    }

    #[tokio::test]
    async fn register_fails_when_a_success_status_creates_nothing() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("POST"))
            .and(path("/settings/instances"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<p>form error</p>"))
            .mount(&server)
            .await;
        mount_status(&server, "Other", "sonarr").await;
        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instance = RegisteredArrInstance {
            name: "Sonarr1".to_string(),
            base_url: "http://sonarr:8989".to_string(),
            api_key: "key".to_string(),
        };
        let err = client.register("sonarr", &instance).await.unwrap_err();
        assert!(matches!(err, ApiError::Rejected(_)), "{err:?}");
        assert!(err.log_summary().contains("did not create"), "{err}");
    }

    #[tokio::test]
    async fn register_sends_csrf_token_as_header_not_form_field() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("POST"))
            .and(path("/settings/instances"))
            .and(header(
                "Cookie",
                "houndarr_session=sess-token; houndarr_csrf=csrf-token",
            ))
            .and(header("X-CSRF-Token", "csrf-token"))
            .and(body_string_contains("name=Sonarr1"))
            .and(body_string_contains("connection_verified=true"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<table>...</table>"))
            .mount(&server)
            .await;

        mount_status(&server, "Sonarr1", "sonarr").await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instance = RegisteredArrInstance {
            name: "Sonarr1".to_string(),
            base_url: "http://sonarr:8989".to_string(),
            api_key: "sonarr-key".to_string(),
        };
        client
            .register("sonarr", &instance)
            .await
            .expect("should register");
    }

    #[tokio::test]
    async fn register_treats_303_as_success() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("POST"))
            .and(path("/settings/instances"))
            .respond_with(ResponseTemplate::new(303).insert_header("Location", "/settings"))
            .mount(&server)
            .await;

        mount_status(&server, "Radarr1", "radarr").await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instance = RegisteredArrInstance {
            name: "Radarr1".to_string(),
            base_url: "http://radarr:7878".to_string(),
            api_key: "radarr-key".to_string(),
        };
        client
            .register("radarr", &instance)
            .await
            .expect("should register");
    }

    #[tokio::test]
    async fn register_redirect_to_login_is_not_treated_as_success() {
        // A 303 to /login means the session expired mid-sync (or the CSRF token
        // rotated) -- it must not be conflated with the documented "303 = created"
        // success case.
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("POST"))
            .and(path("/settings/instances"))
            .respond_with(ResponseTemplate::new(303).insert_header("Location", "/login"))
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instance = RegisteredArrInstance {
            name: "Radarr1".to_string(),
            base_url: "http://radarr:7878".to_string(),
            api_key: "radarr-key".to_string(),
        };
        let err = client.register("radarr", &instance).await.unwrap_err();
        match err {
            ApiError::Rejected(message) => {
                assert!(message.contains("session"), "got: {message}");
            }
            other => panic!("expected Rejected, got: {other}"),
        }
    }

    #[tokio::test]
    async fn a_failed_read_back_is_not_a_refusal() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("POST"))
            .and(path("/settings/instances"))
            .respond_with(ResponseTemplate::new(303).insert_header("Location", "/settings"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instance = RegisteredArrInstance {
            name: "Sonarr1".to_string(),
            base_url: "http://sonarr:8989".to_string(),
            api_key: "key".to_string(),
        };

        let err = client.register("sonarr", &instance).await.unwrap_err();

        assert!(
            matches!(
                err,
                ApiError::Transport {
                    kind: "the registration read-back failed",
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_login_redirect_on_a_status_read_is_a_rejection() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/login"))
            .mount(&server)
            .await;
        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();

        let status = client.list_instances("sonarr").await.unwrap_err();
        let form = client.get_instance_form(1).await.unwrap_err();

        assert!(matches!(status, ApiError::Rejected(_)), "{status:?}");
        assert!(matches!(form, ApiError::Rejected(_)), "{form:?}");
    }

    #[tokio::test]
    async fn register_returns_error_on_failure() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("POST"))
            .and(path("/settings/instances"))
            .respond_with(ResponseTemplate::new(422).set_body_string("Invalid URL"))
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instance = RegisteredArrInstance {
            name: "Radarr1".to_string(),
            base_url: "invalid".to_string(),
            api_key: "key".to_string(),
        };
        let err = client.register("radarr", &instance).await.unwrap_err();
        match err {
            ApiError::ApiResponse { status, .. } => assert_eq!(status, 422),
            other => panic!("expected ApiResponse, got: {other}"),
        }
    }

    #[tokio::test]
    async fn register_rejects_unsupported_kind() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instance = RegisteredArrInstance {
            name: "Plex1".to_string(),
            base_url: "http://plex:32400".to_string(),
            api_key: "key".to_string(),
        };
        let err = client.register("plex", &instance).await.unwrap_err();
        match err {
            ApiError::OperationFailed { message } => assert!(message.contains("plex")),
            other => panic!("expected OperationFailed, got: {other}"),
        }
    }

    /// The edit-form HTML the mock serves for `GET /settings/instances/{id}/edit`.
    fn edit_form_html(id: i64, missing: bool, cutoff: bool, upgrade: bool) -> String {
        let checkbox = |name: &str, checked: bool| {
            if checked {
                format!(r#"<input type="checkbox" name="{name}" value="on" checked />"#)
            } else {
                format!(r#"<input type="checkbox" name="{name}" value="on" />"#)
            }
        };
        format!(
            r##"<form id="edit-form-{id}" data-form-mode="edit" hx-post="/settings/instances/{id}">
  <input type="hidden" name="connection_verified" value="false" />
  <input name="name" type="text" value="Sonarr1" />
  <select name="type"><option value="sonarr" selected>Sonarr</option></select>
  <input name="url" type="url" value="http://sonarr:8989" />
  <input name="api_key" type="password" value="__UNCHANGED__" />
  {}
  {}
  {}
  <input type="number" name="batch_size" value="10" />
  <input type="hidden" name="instance_id" value="{id}" />
</form>"##,
            checkbox("missing_enabled", missing),
            checkbox("cutoff_enabled", cutoff),
            checkbox("upgrade_enabled", upgrade),
        )
    }

    /// The `/api/status` body for one instance with the three mode booleans.
    fn status_body(id: i64, missing: bool, cutoff: bool, upgrade: bool) -> serde_json::Value {
        serde_json::json!({
            "instances": [{
                "id": id,
                "name": "Sonarr1",
                "type": "sonarr",
                "missing_enabled": missing,
                "cutoff_enabled": cutoff,
                "upgrade_enabled": upgrade,
            }]
        })
    }

    #[tokio::test]
    async fn list_instances_reports_id_and_modes() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(status_body(7, true, false, true)),
            )
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instances = client.list_instances("sonarr").await.expect("should list");

        assert_eq!(instances.len(), 1);
        assert_eq!(instances[0].id, 7);
        assert_eq!(instances[0].name, "Sonarr1");
        assert_eq!(instances[0].kind, "sonarr");
        assert_eq!(
            instances[0].modes,
            SearchModeFlags {
                missing: true,
                cutoff: false,
                upgrade: true
            }
        );
    }

    #[tokio::test]
    async fn list_instances_filters_by_kind() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "instances": [
                    {"id": 1, "name": "Sonarr1", "type": "sonarr"},
                    {"id": 2, "name": "Radarr1", "type": "radarr"},
                ]
            })))
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let instances = client.list_instances("radarr").await.expect("should list");
        assert_eq!(instances.len(), 1);
        assert_eq!(instances[0].id, 2);
    }

    #[tokio::test]
    async fn get_instance_form_reads_the_edit_page() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/settings/instances/7/edit"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(edit_form_html(7, true, false, true)),
            )
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let form = client.get_instance_form(7).await.expect("should read form");
        assert_eq!(form.instance_id(), 7);
        assert_eq!(
            form.modes(),
            SearchModeFlags {
                missing: true,
                cutoff: false,
                upgrade: true
            }
        );
    }

    #[tokio::test]
    async fn get_instance_form_reports_a_missing_instance() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/settings/instances/9/edit"))
            .respond_with(ResponseTemplate::new(404).set_body_string("Not found"))
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let err = client.get_instance_form(9).await.unwrap_err();
        match err {
            ApiError::ApiResponse { status, .. } => assert_eq!(status, 404),
            other => panic!("expected ApiResponse, got: {other}"),
        }
    }

    #[tokio::test]
    async fn update_instance_search_modes_writes_only_when_the_modes_differ() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/settings/instances/7/edit"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(edit_form_html(7, false, false, false)),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/settings/instances/7"))
            .and(header("X-CSRF-Token", "csrf-token"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<tr>...</tr>"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(status_body(7, true, false, true)),
            )
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        client
            .update_instance_search_modes(
                7,
                SearchModeFlags {
                    missing: true,
                    cutoff: false,
                    upgrade: true,
                },
            )
            .await
            .expect("should update");

        let requests = server.received_requests().await.unwrap();
        let posted = requests
            .iter()
            .filter(|r| {
                r.url.path() == "/settings/instances/7" && r.method == reqwest::Method::POST
            })
            .count();
        assert_eq!(posted, 1, "the update must write exactly once");

        // The write keeps the stored key, forces the connection flag, and
        // changes only the two modes the caller wants on.
        let body = String::from_utf8(
            requests
                .iter()
                .find(|r| {
                    r.url.path() == "/settings/instances/7" && r.method == reqwest::Method::POST
                })
                .expect("the update posted")
                .body
                .clone(),
        )
        .expect("form body is UTF-8");
        assert!(body.contains("missing_enabled=on"), "{body}");
        assert!(body.contains("upgrade_enabled=on"), "{body}");
        // The mode the caller wants off is left out entirely; a substring check
        // would match `missing_enabled` or `upgrade_enabled` instead.
        assert!(
            !body
                .split('&')
                .any(|pair| pair.starts_with("cutoff_enabled")),
            "{body}"
        );
        assert!(body.contains("api_key=__UNCHANGED__"), "{body}");
        assert!(body.contains("connection_verified=true"), "{body}");
        assert!(body.contains("batch_size=10"), "{body}");
    }

    #[tokio::test]
    async fn update_instance_search_modes_skips_the_write_when_the_modes_already_match() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/settings/instances/7/edit"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(edit_form_html(7, true, false, true)),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/settings/instances/7"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        client
            .update_instance_search_modes(
                7,
                SearchModeFlags {
                    missing: true,
                    cutoff: false,
                    upgrade: true,
                },
            )
            .await
            .expect("should skip");

        let posted = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| {
                r.url.path() == "/settings/instances/7" && r.method == reqwest::Method::POST
            })
            .count();
        assert_eq!(posted, 0, "a matching form must not write");
    }

    #[tokio::test]
    async fn update_instance_search_modes_fails_when_the_readback_disagrees() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/settings/instances/7/edit"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(edit_form_html(7, false, false, false)),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/settings/instances/7"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<tr>...</tr>"))
            .mount(&server)
            .await;
        // The status still reports the old modes: the write did not take.
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(status_body(7, false, false, false)),
            )
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let err = client
            .update_instance_search_modes(
                7,
                SearchModeFlags {
                    missing: true,
                    cutoff: false,
                    upgrade: true,
                },
            )
            .await
            .unwrap_err();
        match err {
            ApiError::OperationFailed { message } => {
                assert!(message.contains("still reports"), "got: {message}");
            }
            other => panic!("expected OperationFailed, got: {other}"),
        }
    }

    #[tokio::test]
    async fn update_instance_search_modes_treats_a_login_redirect_as_expiry() {
        let server = MockServer::start().await;
        mount_successful_login(&server).await;
        Mock::given(method("GET"))
            .and(path("/settings/instances/7/edit"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(edit_form_html(7, false, false, false)),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/settings/instances/7"))
            .respond_with(ResponseTemplate::new(303).insert_header("Location", "/login"))
            .mount(&server)
            .await;

        let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
            .await
            .unwrap();
        let err = client
            .update_instance_search_modes(
                7,
                SearchModeFlags {
                    missing: true,
                    cutoff: false,
                    upgrade: false,
                },
            )
            .await
            .unwrap_err();
        match err {
            ApiError::Rejected(message) => {
                assert!(message.contains("session"), "got: {message}");
            }
            other => panic!("expected Rejected, got: {other}"),
        }
    }
}

#[cfg(test)]
#[path = "houndarr/location_and_cookie_tests.rs"]
mod location_and_cookie_tests;
