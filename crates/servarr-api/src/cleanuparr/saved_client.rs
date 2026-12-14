//! The saved form of a Cleanuparr download client (#793).

use serde::Deserialize;

/// A download client that Cleanuparr has saved. Cleanuparr masks the secrets, so they are
/// not read.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedDownloadClient {
    pub id: String,
    pub name: String,
    pub type_name: String,
    pub enabled: bool,
    #[serde(default)]
    pub http_auth_type: Option<String>,
    #[serde(default)]
    pub http_auth_username: Option<String>,
    /// The mask that Cleanuparr returns in place of the stored password.
    #[serde(default)]
    pub http_auth_password: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub external_url: Option<String>,
    #[serde(default)]
    pub download_directory_source: Option<String>,
    #[serde(default)]
    pub download_directory_target: Option<String>,
}
