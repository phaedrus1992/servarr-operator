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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutils::build_mock_client;
    use kube::runtime::events::Reporter;
    use serde_json::json;
    use servarr_api::AppKind;
    use servarr_crds::AppType;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn dummy_obj_ref() -> k8s_openapi::api::core::v1::ObjectReference {
        k8s_openapi::api::core::v1::ObjectReference {
            api_version: Some("servarr.raccoonfink.com/v1alpha1".into()),
            kind: Some("ServarrApp".into()),
            name: Some("test-app".into()),
            namespace: Some("test".into()),
            uid: Some("test-uid".into()),
            ..Default::default()
        }
    }

    fn test_app() -> ServarrApp {
        ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        )
    }

    fn backup_json(name: &str) -> serde_json::Value {
        json!({ "id": 1, "name": name, "path": format!("/backup/manual/{name}"), "size": 5 })
    }

    /// A Sonarr app whose backup command 9 completes, and whose backup list grows by `after`.
    /// The list route answers once with the pre-command list, then with `after` for every
    /// later read (the post-command list, the prune list, and the status count).
    async fn app_with_completed_command(after: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([backup_json("old.zip")])))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(ResponseTemplate::new(200).set_body_json(after))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v3/command"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 9 })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/command/9"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "id": 9, "status": "completed" })),
            )
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_completed_backup_is_reported_as_success() {
        let server =
            app_with_completed_command(json!([backup_json("old.zip"), backup_json("new.zip")]))
                .await;
        let api = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");
        let kube_client = build_mock_client(&server.uri()).await;
        let recorder = Recorder::new(
            kube_client,
            Reporter {
                controller: "servarr-operator".into(),
                instance: None,
            },
        );
        let app = test_app();
        let trigger = Trigger {
            time_corrupted: false,
            had_previous: false,
            retention: 5,
        };

        let status = run(&api, &app, &trigger, &recorder, &dummy_obj_ref()).await;

        assert_eq!(status.last_backup_result.as_deref(), Some("success"));
        assert_eq!(status.backup_count, 2);
        assert_eq!(status.pending_command_id, None);
        assert!(status.last_backup_time.is_some());
    }

    #[tokio::test]
    async fn a_corrupted_time_still_runs_the_backup_and_warns() {
        let server =
            app_with_completed_command(json!([backup_json("old.zip"), backup_json("new.zip")]))
                .await;
        let api = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");
        let kube_client = build_mock_client(&server.uri()).await;
        let recorder = Recorder::new(
            kube_client,
            Reporter {
                controller: "servarr-operator".into(),
                instance: None,
            },
        );
        let app = test_app();
        let trigger = Trigger {
            time_corrupted: true,
            had_previous: false,
            retention: 5,
        };

        let status = run(&api, &app, &trigger, &recorder, &dummy_obj_ref()).await;

        assert_eq!(status.last_backup_result.as_deref(), Some("success"));
    }

    #[tokio::test]
    async fn a_failed_backup_command_reports_the_error() {
        let server = MockServer::start().await;
        // The first list fails, so create_backup returns an error before the command runs.
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let api = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");
        let kube_client = build_mock_client(&server.uri()).await;
        let recorder = Recorder::new(
            kube_client,
            Reporter {
                controller: "servarr-operator".into(),
                instance: None,
            },
        );
        let app = test_app();
        let trigger = Trigger {
            time_corrupted: false,
            had_previous: true,
            retention: 5,
        };

        let status = run(&api, &app, &trigger, &recorder, &dummy_obj_ref()).await;

        let result = status.last_backup_result.expect("the error result");
        assert!(result.starts_with("error: "), "unexpected result: {result}");
        assert_eq!(status.backup_count, 0);
        assert_eq!(status.pending_command_id, None);
        // had_previous keeps the last backup time, so the schedule does not restart.
        assert!(status.last_backup_time.is_some());
    }

    #[test]
    fn a_backup_that_still_runs_reports_pending_with_its_command_id() {
        let (result, reason, note, pending) = outcome(BackupRun::Running(9), "test-app", "sonarr");

        assert_eq!(result, "pending: the app still runs the backup");
        assert_eq!(reason, "BackupPending");
        assert!(!note.is_empty());
        assert_eq!(pending, Some(9));
    }

    #[test]
    fn a_created_backup_reports_success_without_a_command_id() {
        let backup = servarr_api::servarr_v3::Backup {
            id: 1,
            name: "new.zip".into(),
            path: "/backup/manual/new.zip".into(),
            size: 5,
            time: String::new(),
        };
        let (result, reason, note, pending) =
            outcome(BackupRun::Created(backup), "test-app", "sonarr");

        assert_eq!(result, "success");
        assert_eq!(reason, "BackupCompleted");
        assert!(note.contains("1"));
        assert_eq!(pending, None);
    }
}
