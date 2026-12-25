//! The path list of the rsync wrapper that releases before 2.0.0 had.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Ignored since 2.0.0. The schema keeps it because a 1.x operator that reads an
/// object without it lets the user read every path.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RestrictedRsyncConfig {
    /// Ignored since 2.0.0.
    #[serde(default)]
    pub allowed_paths: Vec<String>,
}
