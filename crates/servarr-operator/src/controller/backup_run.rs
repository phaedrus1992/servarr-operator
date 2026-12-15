//! Request a scheduled backup and report its first result.

use kube::runtime::events::{EventType, Recorder};
use servarr_api::{BackupRun, ServarrClient, TenantSafeMessage};
use servarr_crds::{BackupStatus, ServarrApp};
use tracing::{info, warn};

use super::{TenantEvent, backup_pending, backup_prune, chrono_now, publish_event};
use crate::metrics::increment_backup_operations;

/// Why a backup runs now, and how many backups to keep.
pub(super) struct Trigger {
    /// The last backup time of the status could not be parsed.
    pub(super) time_corrupted: bool,
    /// The status holds a last backup time.
    pub(super) had_previous: bool,
    pub(super) retention: u32,
}

async fn event(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    type_: EventType,
    reason: &'static str,
    note: String,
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

/// The result, the Event reason, the note, and the pending command id of a request.
type Outcome = (&'static str, &'static str, String, Option<i64>);

fn outcome(made: BackupRun, app_name: &str, app_type: &str) -> Outcome {
    match made {
        BackupRun::Created(backup) => {
            info!(app = %app_name, backup_id = backup.id, "backup created");
            increment_backup_operations(app_type, "backup", "success");
            let note = format!("Backup {} created successfully", backup.id);
            ("success", "BackupCompleted", note, None)
        }
        // The status keeps the command id. The next reconcile reads the result and starts no
        // second backup before then.
        BackupRun::Running(id) => {
            warn!(app = %app_name, command_id = id, "backup still runs in the app");
            increment_backup_operations(app_type, "backup", "pending");
            let note = "The app still runs the backup. The operator reads its result later";
            (
                "pending: the app still runs the backup",
                "BackupPending",
                note.into(),
                Some(id),
            )
        }
    }
}

/// Start a backup in the app, publish the Events, prune, and return the new status.
pub(super) async fn run(
    api: &ServarrClient,
    app: &ServarrApp,
    trigger: &Trigger,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
) -> BackupStatus {
    let app_name = servarr_resources::common::service_name(app);
    let app_type = app.spec.app.as_str();
    if trigger.time_corrupted {
        let note =
            "Failed to parse last_backup_time; backup triggered due to unparseable timestamp";
        event(
            recorder,
            obj_ref,
            EventType::Warning,
            "CorruptedBackupTime",
            note.into(),
        )
        .await;
    }
    let started = "Scheduled backup started".to_string();
    event(
        recorder,
        obj_ref,
        EventType::Normal,
        "BackupStarted",
        started,
    )
    .await;

    info!(app = %app_name, "creating backup");
    let made = match api.create_backup().await {
        Ok(made) => made,
        Err(e) => {
            let summary = e.log_summary();
            warn!(app = %app_name, error = %summary, "backup failed");
            increment_backup_operations(app_type, "backup", "error");
            let note = format!("Backup failed: {summary}");
            event(recorder, obj_ref, EventType::Warning, "BackupFailed", note).await;
            return BackupStatus {
                last_backup_time: trigger.had_previous.then(chrono_now),
                last_backup_result: Some(format!("error: {summary}")),
                backup_count: 0,
                pending_command_id: None,
            };
        }
    };
    let (result, reason, note, pending_command_id) = outcome(made, &app_name, app_type);
    event(recorder, obj_ref, EventType::Normal, reason, note).await;

    let keep = backup_prune::keep_count(trigger.retention, result == "success");
    backup_prune::prune_backups(api, keep, &app_name, app_type).await;
    let fallback = backup_pending::previous_count(app);
    BackupStatus {
        last_backup_time: Some(chrono_now()),
        last_backup_result: Some(result.into()),
        backup_count: backup_pending::stored_count(api, trigger.retention, fallback).await,
        pending_command_id,
    }
}
