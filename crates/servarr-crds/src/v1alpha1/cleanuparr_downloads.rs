use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Which Transmission apps Cleanuparr receives as download clients.
///
/// Enabling this gives Cleanuparr the RPC credentials of each app, and so the power to
/// remove its torrents and data.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrDownloadClientsSpec {
    /// Register the download clients.
    #[serde(default)]
    pub enabled: bool,
    /// Names of Transmission ServarrApps in Cleanuparr's namespace. Empty selects all of them.
    #[serde(default)]
    pub transmission_refs: Vec<String>,
}
