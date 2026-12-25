//! Read and change the instances that Houndarr holds (#924).

use serde::Deserialize;

use super::{HoundarrClient, InstanceForm, SearchModeFlags, edit_form, refuse_login_redirect};
use crate::bounded_body::BoundedBody;
use crate::client::ApiError;

#[derive(Deserialize)]
struct StatusEnvelope {
    instances: Vec<StatusInstance>,
}

#[derive(Deserialize)]
pub(super) struct StatusInstance {
    /// The upstream instance ID. Houndarr always reports it; the default only
    /// keeps an older or trimmed status payload from failing the whole read.
    #[serde(default)]
    pub(super) id: i64,
    pub(super) name: String,
    #[serde(rename = "type")]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) missing_enabled: bool,
    #[serde(default)]
    pub(super) cutoff_enabled: bool,
    #[serde(default)]
    pub(super) upgrade_enabled: bool,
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

impl HoundarrClient {
    /// Fetch `/api/status` and return the instances it reports.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::Request`] when the request fails,
    /// [`ApiError::Rejected`] when Houndarr redirects to `/login`, and
    /// [`ApiError::ApiResponse`] for any other non-success status.
    pub(super) async fn status_instances(&self) -> Result<Vec<StatusInstance>, ApiError> {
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
}
