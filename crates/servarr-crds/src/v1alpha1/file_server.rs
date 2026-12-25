//! The read-only file server. Design: docs/superpowers/specs/2026-12-24-ssh-file-server-design.md

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{FileUser, GatewayParentRef};

/// The volume of the server keys, which is not part of the library.
pub const HOST_KEYS_VOLUME: &str = "host-keys";

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileServerConfig {
    /// Sync users. Each one reads only the folders listed for it.
    #[serde(default)]
    pub users: Vec<FileUser>,

    /// Gateway parents of the SFTP route. `gateway.parentRefs` serves the rsync port.
    #[serde(default)]
    pub sftp_parent_refs: Vec<GatewayParentRef>,
}
