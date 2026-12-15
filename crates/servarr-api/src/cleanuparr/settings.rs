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
        // The id goes into the URL path, so it must not hold a separator or a dot segment.
        if client_id.is_empty()
            || client_id.len() > 64
            || !client_id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-')
        {
            return Err(ApiError::OperationFailed {
                message: "the download client id is not a plain id".into(),
            });
        }
        let url = format!("{}/api/orphaned-files-config/{client_id}", self.base_url);
        downloads::send(self.client.put(url).json(body))
            .await
            .map(drop)
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
