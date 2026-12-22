use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Report the items that Sonarr, Radarr, or Lidarr downloads again and again.
///
/// Detection only reads from the app.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DownloadLoopDetectionSpec {
    /// Read the history of the app and report loops.
    #[serde(default)]
    pub enabled: bool,
    /// Seconds between two reads, 300 to 86400.
    #[serde(default = "poll_interval")]
    #[schemars(range(min = 300, max = 86400))]
    pub poll_interval_seconds: u32,
    /// Days of history that each read covers, 1 to 30.
    #[serde(default = "window_days")]
    #[schemars(range(min = 1, max = 30))]
    pub window_days: u32,
    /// Grabs of one item inside the window that make it a loop, 2 to 100.
    #[serde(default = "minimum_grabs")]
    #[schemars(range(min = 2, max = 100))]
    pub minimum_grabs: u32,
    /// The most items that the report lists, 1 to 100.
    #[serde(default = "report_limit")]
    #[schemars(range(min = 1, max = 100))]
    pub report_limit: u32,
    /// Add a `looping` tag to the series, movie, or artist of a detected item.
    ///
    /// This is the only write that detection makes to the app. It keeps every existing tag
    /// and never removes one. A tag write failure is visible and does not remove the
    /// detection result (#933).
    #[serde(default)]
    pub tag_detected_items: bool,
}

fn poll_interval() -> u32 {
    900
}

fn window_days() -> u32 {
    7
}

fn minimum_grabs() -> u32 {
    3
}

fn report_limit() -> u32 {
    20
}
