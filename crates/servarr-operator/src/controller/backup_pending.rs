//! Read the result of a backup that the app still ran when the wait of its reconcile ended (#945).

use kube::runtime::events::{EventType, Recorder};
use servarr_api::{ApiError, ServarrClient, TenantSafeMessage};
use servarr_crds::{BackupStatus, ServarrApp};
use tracing::{info, warn};

use super::{TenantEvent, app_type_to_kind, backup_prune, publish_event};
use crate::metrics::increment_backup_operations;

/// A backup command stays pending at most this long. A backup of a large library takes
/// hours at most, so an older command is reported as failed, and scheduled backups go on.
const PENDING_LIMIT: chrono::Duration = chrono::Duration::hours(6);

const EXPIRED_TEXT: &str = "the app did not report a result within 6 hours";

/// What a read of a pending backup command gave.
#[derive(Debug, PartialEq, Eq)]
enum Settled {
    /// The app still runs the command. The text is the cause of a failed read, when there is one.
    Running(Option<String>),
    Done,
    /// The command failed. The text is the log summary.
    Failed(String),
    /// The app no longer knows the command, so the result cannot be read.
    Lost,
}

/// A failed command and a lost command do not heal on a later read.
/// Any other failed read leaves the command pending for the next reconcile.
fn classify(read: Result<bool, ApiError>) -> Settled {
    match read {
        Ok(true) => Settled::Done,
        Ok(false) => Settled::Running(None),
        Err(e @ ApiError::IncompleteSnapshot(_)) => Settled::Failed(e.log_summary()),
        Err(ApiError::ApiResponse { status: 404, .. }) => Settled::Lost,
        Err(e) => {
            warn!(error = %e.log_summary(), "cannot read the pending backup command");
            Settled::Running(Some(e.log_summary()))
        }
    }
}

/// `true` when the request of the pending command is older than [`PENDING_LIMIT`], or its
/// time cannot be read.
fn expired(previous: &BackupStatus) -> bool {
    previous
        .last_backup_time
        .as_deref()
        .and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok())
        .is_none_or(|requested| chrono::Utc::now() - requested > PENDING_LIMIT)
}

/// A pending backup command and what the settle step needs to know about it.
pub(super) struct Pending<'a> {
    previous: &'a BackupStatus,
    id: i64,
    retention: u32,
}

/// The status and the command id of a backup that the app still runs.
pub(super) fn pending_command(app: &ServarrApp) -> Option<(&BackupStatus, i64)> {
    let status = app.status.as_ref()?.backup_status.as_ref()?;
    Some((status, status.pending_command_id?))
}

/// The status that keeps a pending command while `result` reports a problem of this reconcile.
/// A status with no pending command holds only the result.
pub(super) fn status_with_result(app: &ServarrApp, result: String) -> BackupStatus {
    match pending_command(app) {
        Some((previous, _)) => BackupStatus {
            last_backup_result: Some(result),
            ..previous.clone()
        },
        None => BackupStatus {
            last_backup_result: Some(result),
            ..Default::default()
        },
    }
}

/// The number of backups in the last status.
pub(super) fn previous_count(app: &ServarrApp) -> u32 {
    app.status
        .as_ref()
        .and_then(|s| s.backup_status.as_ref())
        .map_or(0, |b| b.backup_count)
}

/// The number of stored backups, capped at `retention`. A failed list keeps `fallback`.
pub(super) async fn stored_count(api: &ServarrClient, retention: u32, fallback: u32) -> u32 {
    match api.list_backups().await {
        Ok(backups) => retention.min(u32::try_from(backups.len()).unwrap_or(u32::MAX)),
        Err(e) => {
            warn!(error = %e.log_summary(), "cannot list the backups for the status count");
            fallback
        }
    }
}

/// The base URL of the app service, or `None` when the app type has no defaults.
pub(super) fn base_url(app: &ServarrApp, base_url_override: Option<&str>) -> Option<String> {
    let app_name = servarr_resources::common::service_name(app);
    let defaults = match servarr_crds::AppDefaults::try_for_app(&app.spec.app) {
        Ok(d) => d,
        Err(e) => {
            warn!(app = %app_name, error = %e, "failed to load app defaults; skipping backup");
            return None;
        }
    };
    if let Some(url) = base_url_override {
        return Some(url.to_owned());
    }
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map_or(80, |p| p.port);
    let ns = kube::ResourceExt::namespace(app).unwrap_or_else(|| "default".into());
    Some(format!("http://{app_name}.{ns}.svc:{port}"))
}

/// A client for the app of `app`, or `None` when the app has no backup API or no URL.
fn client(
    app: &ServarrApp,
    api_key: &str,
    base_url_override: Option<&str>,
) -> Option<ServarrClient> {
    let kind = app_type_to_kind(&app.spec.app)?;
    let url = base_url(app, base_url_override)?;
    ServarrClient::new(&url, api_key, kind).ok()
}

/// Settle the pending command of `app`. `None` when no command is pending.
///
/// With no client, the status stays as it is and says so. A scheduled backup then cannot
/// start a second backup beside the pending one.
pub(super) async fn resume(
    app: &ServarrApp,
    api_key: &str,
    base_url_override: Option<&str>,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
) -> Option<BackupStatus> {
    let (previous, id) = pending_command(app)?;
    let retention = app.spec.backup.as_ref()?.retention_count;
    let Some(api) = client(app, api_key, base_url_override) else {
        warn!(app = %servarr_resources::common::service_name(app), command_id = id,
            "cannot build a client to read the pending backup command");
        if expired(previous) {
            return Some(BackupStatus {
                last_backup_result: Some(format!("error: {EXPIRED_TEXT}")),
                pending_command_id: None,
                ..previous.clone()
            });
        }
        return Some(status_with_result(
            app,
            "pending: cannot build a client to read the backup command".into(),
        ));
    };
    let pending = Pending {
        previous,
        id,
        retention,
    };
    Some(settle(&api, app, &pending, recorder, obj_ref).await)
}

/// Read the pending command once and return the status for this reconcile.
///
/// A command that still runs keeps the status as it is, so no second backup starts.
/// A finished command is counted, reported with an Event, and followed by pruning.
async fn settle(
    api: &ServarrClient,
    app: &ServarrApp,
    pending: &Pending<'_>,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
) -> BackupStatus {
    let previous = pending.previous;
    let outcome = match classify(api.backup_command_done(pending.id).await) {
        Settled::Running(_) if expired(previous) => Settled::Failed(EXPIRED_TEXT.into()),
        other => other,
    };
    let app_type = app.spec.app.as_str();
    let app_name = servarr_resources::common::service_name(app);
    let finish = |result: String| BackupStatus {
        last_backup_result: Some(result),
        pending_command_id: None,
        ..previous.clone()
    };
    match outcome {
        Settled::Running(None) => previous.clone(),
        Settled::Running(Some(cause)) => BackupStatus {
            last_backup_result: Some(format!("pending: cannot read the backup command: {cause}")),
            ..previous.clone()
        },
        Settled::Done => {
            info!(app = %app_name, command_id = pending.id, "pending backup completed");
            increment_backup_operations(app_type, "backup", "success");
            let note = "The pending backup completed";
            report(
                recorder,
                obj_ref,
                EventType::Normal,
                "BackupCompleted",
                note,
            )
            .await;
            let keep = backup_prune::keep_count(pending.retention, true);
            backup_prune::prune_backups(api, keep, &app_name, app_type).await;
            BackupStatus {
                backup_count: stored_count(api, pending.retention, previous.backup_count).await,
                ..finish("success".into())
            }
        }
        Settled::Failed(summary) => {
            warn!(app = %app_name, command_id = pending.id, error = %summary,
                "pending backup failed");
            increment_backup_operations(app_type, "backup", "error");
            let note = format!("Backup failed: {summary}");
            report(recorder, obj_ref, EventType::Warning, "BackupFailed", &note).await;
            finish(format!("error: {summary}"))
        }
        Settled::Lost => {
            warn!(app = %app_name, command_id = pending.id, "the app lost the backup command");
            increment_backup_operations(app_type, "backup", "unknown");
            let note = "The app no longer knows the backup command. Check the backups of the app";
            report(
                recorder,
                obj_ref,
                EventType::Warning,
                "BackupResultUnknown",
                note,
            )
            .await;
            finish("unknown: the app no longer knows the backup command".into())
        }
    }
}

async fn report(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    type_: EventType,
    reason: &'static str,
    note: &str,
) {
    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_,
            reason,
            note: TenantSafeMessage::new(note),
            action: "Backup",
        },
    )
    .await;
}

#[cfg(test)]
mod tests;
