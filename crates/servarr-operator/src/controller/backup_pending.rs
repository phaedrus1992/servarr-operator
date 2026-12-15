//! Read the result of a backup that the app still ran when the wait of its reconcile ended (#945).

use kube::runtime::events::{EventType, Recorder};
use servarr_api::{ApiError, ServarrClient, TenantSafeMessage};
use servarr_crds::{BackupStatus, ServarrApp};
use tracing::{info, warn};

use super::{TenantEvent, app_type_to_kind, backup_prune, publish_event};
use crate::metrics::increment_backup_operations;

/// What a read of a pending backup command gave.
#[derive(Debug, PartialEq, Eq)]
enum Settled {
    /// The app still runs the command, or the read failed in a way that can heal.
    Running,
    Done,
    /// The command failed, or the app no longer knows it. The text is the log summary.
    Failed(String),
}

/// A failed command, a lost command, and a refused key do not heal on a later read.
/// Any other failed read leaves the command pending for the next reconcile.
fn classify(read: Result<bool, ApiError>) -> Settled {
    match read {
        Ok(true) => Settled::Done,
        Ok(false) => Settled::Running,
        Err(
            e @ (ApiError::IncompleteSnapshot(_)
            | ApiError::ApiResponse {
                status: 401 | 403 | 404,
                ..
            }),
        ) => Settled::Failed(e.log_summary()),
        Err(e) => {
            warn!(error = %e.log_summary(), "cannot read the pending backup command");
            Settled::Running
        }
    }
}

/// The status and the command id of a backup that the app still runs.
pub(super) fn pending_command(app: &ServarrApp) -> Option<(&BackupStatus, i64)> {
    let status = app.status.as_ref()?.backup_status.as_ref()?;
    Some((status, status.pending_command_id?))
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
pub(super) fn client(
    app: &ServarrApp,
    api_key: &str,
    base_url_override: Option<&str>,
) -> Option<ServarrClient> {
    let kind = app_type_to_kind(&app.spec.app)?;
    let url = base_url(app, base_url_override)?;
    ServarrClient::new(&url, api_key, kind).ok()
}

/// Read the pending command once and return the status for this reconcile.
///
/// A command that still runs keeps the status as it is, so no second backup starts.
/// A finished command is counted, reported with an Event, and followed by pruning.
pub(super) async fn settle(
    api: &ServarrClient,
    app: &ServarrApp,
    previous: &BackupStatus,
    id: i64,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
) -> BackupStatus {
    let app_type = app.spec.app.as_str();
    let app_name = servarr_resources::common::service_name(app);
    match classify(api.backup_command_done(id).await) {
        Settled::Running => previous.clone(),
        Settled::Done => {
            info!(app = %app_name, command_id = id, "pending backup completed");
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
            let retention = app.spec.backup.as_ref().map_or(0, |b| b.retention_count);
            backup_prune::prune_backups(
                api,
                backup_prune::keep_count(retention, true),
                &app_name,
                app_type,
            )
            .await;
            let count = api.list_backups().await.map_or(0, |b| b.len());
            BackupStatus {
                last_backup_result: Some("success".into()),
                backup_count: retention.min(u32::try_from(count).unwrap_or(u32::MAX)),
                pending_command_id: None,
                ..previous.clone()
            }
        }
        Settled::Failed(summary) => {
            warn!(app = %app_name, command_id = id, error = %summary, "pending backup failed");
            increment_backup_operations(app_type, "backup", "error");
            let note = format!("Backup failed: {summary}");
            report(recorder, obj_ref, EventType::Warning, "BackupFailed", &note).await;
            BackupStatus {
                last_backup_result: Some(format!("error: {summary}")),
                pending_command_id: None,
                ..previous.clone()
            }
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
mod tests {
    use super::*;
    use kube::Resource;
    use serde_json::json;
    use servarr_crds::AppType;
    use servarr_crds::BackupStatus as CrdBackupStatus;

    use crate::controller::maybe_run_backup;
    use crate::controller::tests::{make_recorder, make_test_app};
    use crate::testutils::build_mock_client;

    #[test]
    fn a_completed_command_is_done_and_a_running_one_is_not() {
        assert_eq!(classify(Ok(true)), Settled::Done);
        assert_eq!(classify(Ok(false)), Settled::Running);
    }

    #[test]
    fn a_failed_or_lost_command_is_a_failure() {
        let failed = ApiError::IncompleteSnapshot("the backup command failed");
        let lost = ApiError::ApiResponse {
            status: 404,
            body: String::new(),
        };
        assert!(matches!(classify(Err(failed)), Settled::Failed(_)));
        assert!(matches!(classify(Err(lost)), Settled::Failed(_)));
    }

    #[test]
    fn a_server_error_leaves_the_command_pending() {
        let busy = ApiError::ApiResponse {
            status: 503,
            body: String::new(),
        };
        assert_eq!(classify(Err(busy)), Settled::Running);
    }

    /// Run one reconcile of a Sonarr app whose status holds a pending backup command 9.
    /// The mock app answers `GET command/9` with `command_reply`.
    async fn run_with_pending_command(
        command_reply: wiremock::ResponseTemplate,
    ) -> (servarr_crds::BackupStatus, wiremock::MockServer) {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 5,
        });
        app.spec.api_key_secret = Some("sonarr-key".into());
        app.status = Some(servarr_crds::ServarrAppStatus {
            backup_status: Some(CrdBackupStatus {
                last_backup_time: Some("2000-01-01T00:00:00Z".into()),
                last_backup_result: Some("pending: the app still runs the backup".into()),
                backup_count: 0,
                pending_command_id: Some(9),
            }),
            ..Default::default()
        });
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/command/9"))
            .respond_with(command_reply)
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;
        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let uri = mock_server.uri();
        let status = maybe_run_backup(&client, &app, &recorder, &obj_ref, Some(&uri))
            .await
            .expect("a backup status");
        (status, mock_server)
    }

    async fn requests_to(server: &wiremock::MockServer, route: &str) -> usize {
        let received = server.received_requests().await.unwrap_or_default();
        received.iter().filter(|r| r.url.path() == route).count()
    }

    #[tokio::test]
    async fn a_pending_backup_that_completed_is_reported_as_success() {
        let reply = wiremock::ResponseTemplate::new(200)
            .set_body_json(json!({ "id": 9, "status": "completed" }));

        let (status, server) = run_with_pending_command(reply).await;

        assert_eq!(status.last_backup_result.as_deref(), Some("success"));
        assert_eq!(status.pending_command_id, None);
        assert_eq!(requests_to(&server, "/api/v3/command").await, 0);
    }

    #[tokio::test]
    async fn a_pending_backup_that_still_runs_starts_no_second_backup() {
        let reply = wiremock::ResponseTemplate::new(200)
            .set_body_json(json!({ "id": 9, "status": "started" }));

        let (status, server) = run_with_pending_command(reply).await;

        assert_eq!(
            status.pending_command_id,
            Some(9),
            "{:?}",
            status.last_backup_result
        );
        assert!(
            status
                .last_backup_result
                .as_deref()
                .is_some_and(|r| r.starts_with("pending"))
        );
        assert_eq!(requests_to(&server, "/api/v3/command").await, 0);
    }

    #[tokio::test]
    async fn a_pending_backup_that_failed_is_reported_as_an_error() {
        let reply = wiremock::ResponseTemplate::new(200)
            .set_body_json(json!({ "id": 9, "status": "failed" }));

        let (status, _server) = run_with_pending_command(reply).await;

        assert!(
            status
                .last_backup_result
                .as_deref()
                .is_some_and(|r| r.starts_with("error:"))
        );
        assert_eq!(status.pending_command_id, None);
    }

    #[tokio::test]
    async fn a_pending_backup_that_the_app_forgot_is_reported_as_an_error() {
        let (status, _server) =
            run_with_pending_command(wiremock::ResponseTemplate::new(404)).await;

        assert!(
            status
                .last_backup_result
                .as_deref()
                .is_some_and(|r| r.starts_with("error:"))
        );
        assert_eq!(status.pending_command_id, None);
    }
}
