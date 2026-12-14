//! Remove the backups that are older than the retention count.

use servarr_api::ServarrClient;
use tracing::warn;

use crate::metrics::increment_backup_operations;

/// How many backups to keep after a run.
///
/// A backup that still runs can be the newest file and a partial one. One more file is kept
/// then, so that `retention` finished backups stay. The run still prunes, because an app
/// whose backups always take long would otherwise fill its volume.
pub(super) fn keep_count(retention: u32, finished: bool) -> u32 {
    retention.saturating_add(u32::from(!finished))
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_that_still_runs_keeps_one_more_file() {
        assert_eq!(keep_count(5, true), 5);
        assert_eq!(keep_count(5, false), 6);
        assert_eq!(keep_count(0, false), 1);
        assert_eq!(keep_count(u32::MAX, false), u32::MAX);
    }
}
