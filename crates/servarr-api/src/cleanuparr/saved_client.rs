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
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub external_url: Option<String>,
    #[serde(default)]
    pub download_directory_source: Option<String>,
    #[serde(default)]
    pub download_directory_target: Option<String>,
}
