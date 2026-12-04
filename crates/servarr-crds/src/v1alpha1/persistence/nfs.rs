use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NfsMount {
    pub name: String,
    pub server: String,
    pub path: String,
    pub mount_path: String,
    #[serde(default)]
    pub read_only: bool,
}
