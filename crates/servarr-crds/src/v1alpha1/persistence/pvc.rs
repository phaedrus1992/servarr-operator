use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PvcVolume {
    pub name: String,
    pub mount_path: String,
    #[serde(default = "default_access_mode")]
    pub access_mode: String,
    #[serde(default = "default_pvc_size")]
    pub size: String,
    #[serde(default)]
    pub storage_class: String,
    /// Name of a pre-existing PVC to use instead of creating one.
    ///
    /// When set, the operator mounts this PVC directly and skips creating
    /// the normally-generated `{app}-{name}` PVC. Useful when migrating
    /// from a prior install that used different PVC naming conventions.
    #[serde(default)]
    pub existing_claim_name: Option<String>,
    /// Opt a protected config volume into the cluster's default StorageClass.
    ///
    /// Protected config volumes (the `config` volume of an app with an embedded database:
    /// Cleanuparr, Houndarr, Unpackerr) refuse to create a claim when no storage class can be
    /// resolved, because an NFS-backed or unknown default breaks SQLite locking (#820). Set
    /// this to true to accept the cluster default on purpose. It has no effect on any other
    /// volume, which keeps the historical cluster-default meaning.
    #[serde(default)]
    pub allow_cluster_default: bool,
}

fn default_access_mode() -> String {
    "ReadWriteOnce".to_string()
}

fn default_pvc_size() -> String {
    "1Gi".to_string()
}
