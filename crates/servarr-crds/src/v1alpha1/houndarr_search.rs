use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Search modes that the operator sets when it registers an instance in Houndarr.
///
/// The operator does not change an instance that Houndarr already has.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HoundarrSearchDefaults {
    /// Search for missing items.
    #[serde(default = "enabled")]
    pub missing_enabled: bool,
    /// Search for items below the quality cutoff.
    #[serde(default = "enabled")]
    pub cutoff_enabled: bool,
    /// Search for upgrades.
    #[serde(default = "enabled")]
    pub upgrade_enabled: bool,
}

fn enabled() -> bool {
    true
}

impl Default for HoundarrSearchDefaults {
    fn default() -> Self {
        Self {
            missing_enabled: true,
            cutoff_enabled: true,
            upgrade_enabled: true,
        }
    }
}
