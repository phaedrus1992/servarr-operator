//! Remove the backups that are older than the retention count.

use servarr_api::ServarrClient;
use tracing::warn;

use crate::metrics::increment_backup_operations;

/// Delete the oldest backups above `retention`. A failed list is counted, because old
/// backups then collect on the config volume.
pub(super) async fn prune_backups(
    api: &ServarrClient,
    retention: u32,
    app_name: &str,
    app_type: &str,
) {
    match api.list_backups().await {
        Ok(mut backups) => {
            let keep = usize::try_from(retention).unwrap_or(usize::MAX);
            backups.sort_by(|a, b| a.time.cmp(&b.time));
            let to_delete = backups.len().saturating_sub(keep);
            for old in backups.iter().take(to_delete) {
                if let Err(e) = api.delete_backup(old.id).await {
                    warn!(backup_id = old.id, error = %e.log_summary(), "failed to prune old backup");
                }
            }
        }
        Err(e) => {
            warn!(
                app = %app_name, error = %e.log_summary(),
                "failed to list backups for retention pruning; old backups may accumulate"
            );
            increment_backup_operations(app_type, "prune", "error");
        }
    }
}
