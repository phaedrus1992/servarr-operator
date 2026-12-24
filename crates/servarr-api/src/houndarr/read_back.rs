//! The reads that prove a sent write. A failure here does not undo the write.

use crate::client::{ApiError, MODE_READ_BACK, REGISTRATION_READ_BACK};
use crate::cross_app_sync::CrossAppSync;
use crate::houndarr::{HoundarrClient, SearchModeFlags};

/// Say which read-back failed, with the log-safe cause.
fn read_back_failure(kind: &'static str, error: &ApiError) -> ApiError {
    ApiError::Transport {
        kind,
        detail: error.log_summary(),
    }
}

impl HoundarrClient {
    /// Read the new instance back, so a success status is not the only proof.
    pub(super) async fn confirm_registered(&self, kind: &str, name: &str) -> Result<(), ApiError> {
        // The create form is already sent, so a failed read proves nothing about it (#1017).
        let names = self.list_registered(kind).await.map_err(|e| {
            tracing::warn!(kind, name, error = %e.log_summary(),
                "cannot read the new Houndarr instance back");
            read_back_failure(REGISTRATION_READ_BACK, &e)
        })?;
        if names.iter().any(|n| n == name) {
            Ok(())
        } else {
            tracing::warn!(
                kind,
                name,
                "Houndarr accepted the form but created no instance"
            );
            Err(ApiError::Rejected(
                "Houndarr accepted the form but did not create the instance",
            ))
        }
    }

    /// Read the instance back and check that the three modes took effect.
    pub(super) async fn confirm_instance_modes(
        &self,
        instance_id: i64,
        desired: SearchModeFlags,
    ) -> Result<(), ApiError> {
        let instances = self.status_instances().await.map_err(|e| {
            tracing::warn!(instance_id, error = %e.log_summary(),
                "cannot read the Houndarr instance back after the mode update");
            read_back_failure(MODE_READ_BACK, &e)
        })?;
        let instance = instances
            .into_iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| ApiError::OperationFailed {
                message: format!(
                    "Houndarr accepted the update but instance {instance_id} is gone from /api/status"
                ),
            })?;
        let actual = SearchModeFlags {
            missing: instance.missing_enabled,
            cutoff: instance.cutoff_enabled,
            upgrade: instance.upgrade_enabled,
        };
        if actual == desired {
            Ok(())
        } else {
            tracing::warn!(
                instance_id,
                "Houndarr accepted the update but the search modes did not change"
            );
            Err(ApiError::OperationFailed {
                message: format!(
                    "Houndarr accepted the update but instance {instance_id} still reports different search modes"
                ),
            })
        }
    }
}
