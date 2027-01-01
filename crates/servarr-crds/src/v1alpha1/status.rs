use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use servarr_api::TenantSafeMessage;

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServarrAppStatus {
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub ready_replicas: i32,
    #[serde(default)]
    pub observed_generation: i64,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub backup_status: Option<BackupStatus>,
    /// Warning entries in the health report of the app. Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_warning_count: Option<u32>,
    /// A second copy of the record of the Cleanuparr rules that the operator made. The
    /// operator makes the `<app>-rule-ids` ConfigMap again from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanuparr_rule_record: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatus {
    pub last_backup_time: Option<String>,
    pub last_backup_result: Option<String>,
    #[serde(default)]
    pub backup_count: u32,
    /// The id of a backup command that the app still runs. A later reconcile reads its result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_command_id: Option<i64>,
}

impl ServarrAppStatus {
    /// The status without the rule record, which has its own field manager.
    #[must_use]
    pub fn without_rule_record(self) -> Self {
        Self {
            cleanuparr_rule_record: None,
            ..self
        }
    }

    /// Set or update a condition by type. If a condition with the same type
    /// already exists, update it in place; otherwise append it.
    pub fn set_condition(&mut self, cond: Condition) {
        if let Some(existing) = self
            .conditions
            .iter_mut()
            .find(|c| c.condition_type == cond.condition_type)
        {
            *existing = cond;
        } else {
            self.conditions.push(cond);
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    pub condition_type: String,
    pub status: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub last_transition_time: String,
}

/// Well-known condition types for ServarrApp status.
pub mod condition_types {
    pub const READY: &str = "Ready";
    pub const DEPLOYMENT_READY: &str = "DeploymentReady";
    pub const SERVICE_READY: &str = "ServiceReady";
    pub const NETWORK_POLICY_READY: &str = "NetworkPolicyReady";
    pub const ROUTE_READY: &str = "RouteReady";
    pub const PVC_READY: &str = "PvcReady";
    /// Config-claim storage resolution for apps with an embedded database (#820).
    /// True = every protected config claim has a resolved StorageClass.
    pub const CONFIG_STORAGE_READY: &str = "ConfigStorageReady";
    /// False = the reconcile stopped at a Secret that the app does not own.
    pub const SECRETS_OWNED: &str = "SecretsOwned";
    pub const PROGRESSING: &str = "Progressing";
    pub const DEGRADED: &str = "Degraded";
    /// True = the SSH bastion gave no account to a listed user.
    pub const SSH_USERS_SKIPPED: &str = "SshUsersSkipped";
    /// True = the FileServer left out a listed user or folder.
    pub const FILE_USERS_SKIPPED: &str = "FileUsersSkipped";
    pub const APP_HEALTHY: &str = "AppHealthy";
    /// True when the operator read the whole download queue of the app (#835).
    pub const QUEUE_OBSERVED: &str = "QueueObserved";
    /// True when the operator read the whole history window (#841).
    pub const DOWNLOAD_LOOPS_OBSERVED: &str = "DownloadLoopsObserved";
    /// False when an item is downloaded again and again (#841).
    pub const DOWNLOAD_LOOPS_HEALTHY: &str = "DownloadLoopsHealthy";
    pub const UPDATE_AVAILABLE: &str = "UpdateAvailable";
    pub const ADMIN_CREDENTIALS_CONFIGURED: &str = "AdminCredentialsConfigured";
    /// Cross-app sync health for Bazarr (True = last sync OK, False = last sync failed).
    pub const BAZARR_SYNC_READY: &str = "BazarrSyncReady";
    /// Cross-app sync health for Subgen → Jellyfin (True = OK, False = failed).
    pub const SUBGEN_SYNC_READY: &str = "SubgenSyncReady";
    /// Cross-app sync health for Prowlarr (True = last sync OK, False = last sync failed).
    pub const PROWLARR_SYNC_READY: &str = "ProwlarrSyncReady";
    /// Cross-app sync health for Seerr (True = last sync OK, False = last sync failed).
    pub const SEERR_SYNC_READY: &str = "SeerrSyncReady";
    /// Cross-app sync health for Maintainerr (True = last sync OK, False = last sync failed).
    pub const MAINTAINERR_SYNC_READY: &str = "MaintainerrSyncReady";
    /// Cross-app sync health for Cleanuparr (True = last sync OK, False = last sync failed).
    pub const CLEANUPARR_SYNC_READY: &str = "CleanuparrSyncReady";
    /// Cleanuparr account bootstrap (True = the API key in the Secret works, False = it does
    /// not, with the reason naming the step that stopped, #785).
    pub const BOOTSTRAP_READY: &str = "BootstrapReady";
    /// True once the admin account logged in. It does not turn False again (#973).
    pub const ADMIN_ACCOUNT_VERIFIED: &str = "AdminAccountVerified";
    /// True when the operator made the Cleanuparr account and has not seen its setup closed.
    pub const ADMIN_ACCOUNT_CREATED: &str = "AdminAccountCreated";
    /// Cleanuparr feature settings (True = applied and read back, False = not applied, with the
    /// reason naming the step that stopped, #792).
    pub const CLEANUPARR_CONFIG_READY: &str = "CleanuparrConfigReady";
    /// Cross-app sync health for Houndarr (True = last sync OK, False = last sync failed).
    pub const HOUNDARR_SYNC_READY: &str = "HoundarrSyncReady";
    /// True when a Houndarr instance matches an app by name but the operator did not create
    /// it and could not adopt it, so its settings stay unmanaged (#924). False when every
    /// matched instance is managed.
    pub const EXISTING_REGISTRATION_UNMANAGED: &str = "ExistingRegistrationUnmanaged";
    /// Backup restore result (True = restore succeeded, False = restore failed).
    pub const RESTORE_READY: &str = "RestoreReady";
    /// Transmission refuses an RPC request that has no credentials (#942).
    pub const RPC_AUTH_ENFORCED: &str = "RpcAuthEnforced";
    /// The running Transmission holds the settings of `appConfig.transmission.settings`
    /// (True = every setting that the daemon reports matches, False = one or more differ).
    pub const TRANSMISSION_SETTINGS_APPLIED: &str = "TransmissionSettingsApplied";
    /// Transmission download-client data health (True = no torrents reporting missing
    /// data, False = one or more torrents reference on-disk data that has gone missing).
    pub const DOWNLOAD_DATA_HEALTHY: &str = "DownloadDataHealthy";
}

impl Condition {
    /// Create a True condition.
    ///
    /// `message` must be a [`TenantSafeMessage`] (or convert into one), the same as
    /// [`Condition::fail`] (#709). A success message is tenant-visible too, so it carries the
    /// same compiler-enforced guarantee: a raw `&str` cannot satisfy
    /// `impl Into<TenantSafeMessage>`.
    ///
    /// ```compile_fail
    /// use servarr_crds::Condition;
    /// // A raw &str must not silently satisfy `impl Into<TenantSafeMessage>`:
    /// let _ = Condition::ok("Ready", "Succeeded", "raw untrusted string", "now");
    /// ```
    pub fn ok(
        condition_type: &str,
        reason: &str,
        message: impl Into<TenantSafeMessage>,
        now: &str,
    ) -> Self {
        Self {
            condition_type: condition_type.to_string(),
            status: "True".to_string(),
            reason: reason.to_string(),
            message: message.into().to_string(),
            last_transition_time: now.to_string(),
        }
    }

    /// Create a False condition.
    ///
    /// `message` must be a [`TenantSafeMessage`] (or convert into one) -- this is the
    /// compiler-enforced version of the sanitized-string guarantee: a raw `&str` cannot
    /// satisfy `impl Into<TenantSafeMessage>` (#668), so only sanitizer output or an
    /// explicit `TenantSafeMessage::new` call can ever reach a tenant-visible Condition.
    ///
    /// ```compile_fail
    /// use servarr_crds::Condition;
    /// // A raw &str must not silently satisfy `impl Into<TenantSafeMessage>`:
    /// let _ = Condition::fail("Ready", "Failed", "raw untrusted string", "now");
    /// ```
    pub fn fail(
        condition_type: &str,
        reason: &str,
        message: impl Into<TenantSafeMessage>,
        now: &str,
    ) -> Self {
        Self {
            condition_type: condition_type.to_string(),
            status: "False".to_string(),
            reason: reason.to_string(),
            message: message.into().to_string(),
            last_transition_time: now.to_string(),
        }
    }

    /// Keep the transition time of `prior` while the status stays the same. A new time
    /// changes the object, and the watch then starts the next reconcile (#1151).
    pub fn keep_time(&mut self, prior: &[Condition]) {
        let same = prior
            .iter()
            .find(|c| c.condition_type == self.condition_type && c.status == self.status);
        if let Some(same) = same {
            self.last_transition_time
                .clone_from(&same.last_transition_time);
        }
    }

    /// Create an Unknown condition.
    ///
    /// An `Unknown` message is tenant-visible, so it carries the same
    /// [`TenantSafeMessage`] requirement as [`Condition::ok`] and [`Condition::fail`].
    /// This exists so the three status values share one gate: a caller that needs
    /// `Unknown` no longer has to build the struct directly and skip the check.
    ///
    /// ```compile_fail
    /// use servarr_crds::Condition;
    /// // A raw &str must not silently satisfy `impl Into<TenantSafeMessage>`:
    /// let _ = Condition::unknown("Ready", "Unclear", "raw untrusted string", "now");
    /// ```
    pub fn unknown(
        condition_type: &str,
        reason: &str,
        message: impl Into<TenantSafeMessage>,
        now: &str,
    ) -> Self {
        Self {
            condition_type: condition_type.to_string(),
            status: "Unknown".to_string(),
            reason: reason.to_string(),
            message: message.into().to_string(),
            last_transition_time: now.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_accepts_a_tenant_safe_message_and_preserves_its_text() {
        let condition = Condition::unknown(
            "DownloadDataHealthy",
            "TorrentGetError",
            TenantSafeMessage::new("curated unknown text"),
            "2026-01-01T00:00:00Z",
        );
        assert_eq!(condition.message, "curated unknown text");
        assert_eq!(condition.status, "Unknown");
        assert_eq!(condition.reason, "TorrentGetError");
    }

    #[test]
    fn ok_accepts_a_tenant_safe_message_and_preserves_its_text() {
        let condition = Condition::ok(
            "Ready",
            "SyncSucceeded",
            TenantSafeMessage::new("curated success text"),
            "2026-01-01T00:00:00Z",
        );
        assert_eq!(condition.message, "curated success text");
        assert_eq!(condition.status, "True");
        assert_eq!(condition.reason, "SyncSucceeded");
    }

    #[test]
    fn fail_accepts_a_tenant_safe_message_and_preserves_its_text() {
        let condition = Condition::fail(
            "Ready",
            "SyncFailed",
            TenantSafeMessage::new("curated failure text"),
            "2026-01-01T00:00:00Z",
        );
        assert_eq!(condition.message, "curated failure text");
        assert_eq!(condition.status, "False");
        assert_eq!(condition.reason, "SyncFailed");
    }
}
