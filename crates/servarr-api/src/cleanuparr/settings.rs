//! Cleanuparr feature settings (#792).
//!
//! Contract verified against Cleanuparr v2.11.3: `QueueCleanerConfigController`,
//! `DownloadCleanerConfigController`, `MalwareBlockerConfigController`, and
//! `OrphanedFilesConfigController`. Each section is read and written as one JSON document, so
//! a field that the operator does not own passes through unchanged.

use serde_json::Value;

use super::{CleanuparrClient, downloads};
use crate::bounded_body::BoundedBody;
use crate::client::ApiError;

/// A global settings section that has `GET` and `PUT` on `/api/configuration/<route>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigSection {
    QueueCleaner,
    DownloadCleaner,
    MalwareBlocker,
}

impl ConfigSection {
    fn route(self) -> &'static str {
        match self {
            Self::QueueCleaner => "queue_cleaner",
            Self::DownloadCleaner => "download_cleaner",
            Self::MalwareBlocker => "malware_blocker",
        }
    }
}

impl CleanuparrClient {
    /// Read a settings section as the JSON that Cleanuparr returns.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or the answer is not JSON.
    pub async fn read_section(&self, section: ConfigSection) -> Result<Value, ApiError> {
        let url = format!("{}/api/configuration/{}", self.base_url, section.route());
        downloads::send(self.client.get(url))
            .await?
            .bounded_json()
            .await
    }

    /// Replace a settings section. The body must hold every field of the section.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when Cleanuparr rejects the document.
    pub async fn write_section(
        &self,
        section: ConfigSection,
        body: &Value,
    ) -> Result<(), ApiError> {
        let url = format!("{}/api/configuration/{}", self.base_url, section.route());
        downloads::send(self.client.put(url).json(body))
            .await
            .map(drop)
    }

    /// Replace the orphaned-files scan of one download client.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::OperationFailed`] when `client_id` is not a plain id, and another
    /// [`ApiError`] when Cleanuparr rejects the document.
    pub async fn write_orphaned_files(
        &self,
        client_id: &str,
        body: &Value,
    ) -> Result<(), ApiError> {
        check_id(client_id)?;
        let url = format!("{}/api/orphaned-files-config/{client_id}", self.base_url);
        downloads::send(self.client.put(url).json(body))
            .await
            .map(drop)
    }
}

/// A queue rule list: `stall` or `slow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    Stall,
    Slow,
}

impl RuleKind {
    /// The path segment of the list: `stall` or `slow`.
    #[must_use]
    pub fn route(self) -> &'static str {
        match self {
            Self::Stall => "stall",
            Self::Slow => "slow",
        }
    }
}

/// An id goes into a URL path, so it must not hold a separator or a dot segment.
fn check_id(id: &str) -> Result<(), ApiError> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err(ApiError::OperationFailed {
            message: "the id is not a plain id".into(),
        });
    }
    Ok(())
}

async fn json_get(request: reqwest::RequestBuilder) -> Result<Value, ApiError> {
    downloads::send(request).await?.bounded_json().await
}

async fn json_send(request: reqwest::RequestBuilder, body: &Value) -> Result<(), ApiError> {
    downloads::send(request.json(body)).await.map(drop)
}

impl CleanuparrClient {
    /// Read the stall or slow rules as the list that Cleanuparr returns.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the request fails or the answer is not JSON.
    pub async fn read_queue_rules(&self, kind: RuleKind) -> Result<Value, ApiError> {
        json_get(self.client.get(format!(
            "{}/api/queue-rules/{}",
            self.base_url,
            kind.route()
        )))
        .await
    }

    /// Make a stall or slow rule.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when Cleanuparr rejects the rule.
    pub async fn create_queue_rule(&self, kind: RuleKind, body: &Value) -> Result<(), ApiError> {
        json_send(
            self.client.post(format!(
                "{}/api/queue-rules/{}",
                self.base_url,
                kind.route()
            )),
            body,
        )
        .await
    }

    /// Replace a stall or slow rule.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::OperationFailed`] for an id that is not plain, and another
    /// [`ApiError`] when Cleanuparr rejects the rule.
    pub async fn update_queue_rule(
        &self,
        kind: RuleKind,
        id: &str,
        body: &Value,
    ) -> Result<(), ApiError> {
        check_id(id)?;
        json_send(
            self.client.put(format!(
                "{}/api/queue-rules/{}/{id}",
                self.base_url,
                kind.route()
            )),
            body,
        )
        .await
    }

    /// Read the seeding rules of a download client.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] for an id that is not plain, or when the request fails.
    pub async fn read_seeding_rules(&self, client_id: &str) -> Result<Value, ApiError> {
        check_id(client_id)?;
        json_get(
            self.client
                .get(format!("{}/api/seeding-rules/{client_id}", self.base_url)),
        )
        .await
    }

    /// Make a seeding rule for a download client.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] for an id that is not plain, or when Cleanuparr rejects the rule.
    pub async fn create_seeding_rule(&self, client_id: &str, body: &Value) -> Result<(), ApiError> {
        check_id(client_id)?;
        json_send(
            self.client
                .post(format!("{}/api/seeding-rules/{client_id}", self.base_url)),
            body,
        )
        .await
    }

    /// Replace a seeding rule.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] for an id that is not plain, or when Cleanuparr rejects the rule.
    pub async fn update_seeding_rule(&self, id: &str, body: &Value) -> Result<(), ApiError> {
        check_id(id)?;
        json_send(
            self.client
                .put(format!("{}/api/seeding-rules/{id}", self.base_url)),
            body,
        )
        .await
    }

    /// Replace the dead-torrent settings of a download client.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] for an id that is not plain, or when Cleanuparr rejects the body.
    pub async fn write_dead_torrent(&self, client_id: &str, body: &Value) -> Result<(), ApiError> {
        check_id(client_id)?;
        json_send(
            self.client.put(format!(
                "{}/api/dead-torrent-config/{client_id}",
                self.base_url
            )),
            body,
        )
        .await
    }

    /// Replace the unlinked-download settings of a download client.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] for an id that is not plain, or when Cleanuparr rejects the body.
    pub async fn write_unlinked(&self, client_id: &str, body: &Value) -> Result<(), ApiError> {
        check_id(client_id)?;
        json_send(
            self.client
                .put(format!("{}/api/unlinked-config/{client_id}", self.base_url)),
            body,
        )
        .await
    }

    /// Read the config of an Arr kind, with its failed-import strikes.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::OperationFailed`] for a kind that Cleanuparr does not support.
    pub async fn read_arr_config(&self, kind: &str) -> Result<Value, ApiError> {
        Self::validate_kind(kind)?;
        json_get(
            self.client
                .get(format!("{}/api/configuration/{kind}", self.base_url)),
        )
        .await
    }

    /// Set the failed-import strikes of an Arr kind.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::OperationFailed`] for a kind that Cleanuparr does not support.
    pub async fn write_arr_config(&self, kind: &str, body: &Value) -> Result<(), ApiError> {
        Self::validate_kind(kind)?;
        json_send(
            self.client
                .put(format!("{}/api/configuration/{kind}", self.base_url)),
            body,
        )
        .await
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
