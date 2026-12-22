use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Search modes that the operator sets when it registers an instance in Houndarr.
///
/// The operator also applies these modes to an instance it already manages, and can
/// adopt a name-only instance when `houndarrSync.adoptExistingRegistrations` is set
/// (#924). An instance the operator does not manage keeps its own settings.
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
    /// Items per missing search. Unset keeps the Houndarr default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub batch_size: Option<u32>,
    /// Missing searches per hour. Unset keeps the Houndarr default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hourly_cap: Option<u32>,
    /// How Houndarr searches Sonarr for missing items. Unset keeps the Houndarr default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sonarr_search_mode: Option<HoundarrSonarrSearchMode>,
}

/// The missing-search strategy of a Sonarr instance, as Houndarr names it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, JsonSchema)]
pub enum HoundarrSonarrSearchMode {
    #[serde(rename = "episode")]
    Episode,
    #[serde(rename = "season_context")]
    SeasonContext,
}

fn enabled() -> bool {
    true
}
