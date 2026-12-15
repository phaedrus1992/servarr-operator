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
        assert_eq!(classify(Ok(false)), Settled::Running(None));
    }

    fn response(status: u16) -> ApiError {
        ApiError::ApiResponse {
            status,
            body: String::new(),
        }
    }

    #[test]
    fn a_failed_command_is_a_failure_and_a_missing_one_is_lost() {
        let failed = ApiError::IncompleteSnapshot("the backup command failed");
        assert!(matches!(classify(Err(failed)), Settled::Failed(_)));
        assert_eq!(classify(Err(response(404))), Settled::Lost);
    }

    #[test]
    fn a_failed_read_leaves_the_command_pending_with_its_cause() {
        for status in [401, 403, 500, 503] {
            assert!(
                matches!(classify(Err(response(status))), Settled::Running(Some(_))),
                "status {status}"
            );
        }
    }

    #[test]
    fn a_request_older_than_the_limit_is_expired() {
        let at = |age: chrono::Duration| BackupStatus {
            last_backup_time: Some((chrono::Utc::now() - age).to_rfc3339()),
            ..Default::default()
        };
        assert!(!expired(&at(chrono::Duration::hours(5))));
        assert!(expired(&at(chrono::Duration::hours(7))));
        assert!(expired(&BackupStatus::default()));
    }

    /// Run one reconcile of a Sonarr app whose status holds a pending backup command 9.
    /// The mock app answers `GET command/9` with `command_reply`.
    async fn run_with_pending_command(
        command_reply: wiremock::ResponseTemplate,
    ) -> (servarr_crds::BackupStatus, wiremock::MockServer) {
        let replies = Replies {
            secret: wiremock::ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })),
            command: command_reply,
            list: wiremock::ResponseTemplate::new(200).set_body_json(json!([])),
            age: chrono::Duration::minutes(5),
        };
        run_pending(replies, AppType::Sonarr, 3).await
    }

    /// The answers of the mock cluster and the mock app in one reconcile.
    struct Replies {
        secret: wiremock::ResponseTemplate,
        command: wiremock::ResponseTemplate,
        list: wiremock::ResponseTemplate,
        /// The age of the backup request.
        age: chrono::Duration,
    }

    /// Like `run_with_pending_command`, with the answers of the secret and the list too.
    /// The status before the run holds `count` backups. A test that makes the list fail uses
    /// its own app type, because the prune error counter is global and another test counts it.
    async fn run_pending(
        replies: Replies,
        app_type: AppType,
        count: u32,
    ) -> (servarr_crds::BackupStatus, wiremock::MockServer) {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", app_type);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 5,
        });
        app.spec.api_key_secret = Some("sonarr-key".into());
        app.status = Some(servarr_crds::ServarrAppStatus {
            backup_status: Some(CrdBackupStatus {
                last_backup_time: Some((chrono::Utc::now() - replies.age).to_rfc3339()),
                last_backup_result: Some("pending: the app still runs the backup".into()),
                backup_count: count,
                pending_command_id: Some(9),
            }),
            ..Default::default()
        });
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(replies.secret)
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/command/9"))
            .respond_with(replies.command)
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(replies.list)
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
    async fn a_pending_backup_that_the_app_forgot_is_reported_as_unknown() {
        let (status, _server) =
            run_with_pending_command(wiremock::ResponseTemplate::new(404)).await;

        assert!(
            status
                .last_backup_result
                .as_deref()
                .is_some_and(|r| r.starts_with("unknown:"))
        );
        assert_eq!(status.pending_command_id, None);
    }

    #[tokio::test]
    async fn a_failed_read_keeps_the_command_pending_and_names_the_cause() {
        let (status, _server) =
            run_with_pending_command(wiremock::ResponseTemplate::new(503)).await;

        assert_eq!(status.pending_command_id, Some(9));
        assert!(
            status
                .last_backup_result
                .as_deref()
                .is_some_and(|r| r.starts_with("pending: cannot read"))
        );
    }

    #[tokio::test]
    async fn a_command_that_runs_longer_than_the_limit_is_reported_as_failed() {
        let replies = Replies {
            secret: secret_ok(),
            command: wiremock::ResponseTemplate::new(200)
                .set_body_json(json!({ "id": 9, "status": "started" })),
            list: wiremock::ResponseTemplate::new(200).set_body_json(json!([])),
            age: chrono::Duration::hours(7),
        };

        let (status, _server) = run_pending(replies, AppType::Sonarr, 3).await;

        assert_eq!(status.pending_command_id, None);
        assert!(
            status
                .last_backup_result
                .as_deref()
                .is_some_and(|r| r.starts_with("error:") && r.contains("6 hours"))
        );
    }

    fn secret_ok() -> wiremock::ResponseTemplate {
        wiremock::ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": { "name": "sonarr-key", "namespace": "test" },
            "data": { "api-key": "c29uYXJyLWtleQ==" }
        }))
    }

    #[tokio::test]
    async fn a_failed_secret_read_keeps_the_pending_command() {
        let replies = Replies {
            secret: wiremock::ResponseTemplate::new(500),
            command: wiremock::ResponseTemplate::new(200)
                .set_body_json(json!({ "id": 9, "status": "started" })),
            list: wiremock::ResponseTemplate::new(200).set_body_json(json!([])),
            age: chrono::Duration::minutes(5),
        };

        let (status, server) = run_pending(replies, AppType::Sonarr, 3).await;

        assert_eq!(status.pending_command_id, Some(9));
        assert_eq!(status.backup_count, 3);
        assert!(
            status
                .last_backup_result
                .as_deref()
                .is_some_and(|r| r.starts_with("secret read error"))
        );
        assert_eq!(requests_to(&server, "/api/v3/command").await, 0);
    }

    #[tokio::test]
    async fn a_failed_list_after_a_completed_backup_keeps_the_count() {
        let replies = Replies {
            secret: secret_ok(),
            command: wiremock::ResponseTemplate::new(200)
                .set_body_json(json!({ "id": 9, "status": "completed" })),
            list: wiremock::ResponseTemplate::new(500),
            age: chrono::Duration::minutes(5),
        };

        let (status, _server) = run_pending(replies, AppType::Radarr, 3).await;

        assert_eq!(status.last_backup_result.as_deref(), Some("success"));
        assert_eq!(status.backup_count, 3);
    }

    #[tokio::test]
    async fn an_old_pending_command_ends_even_when_no_client_can_be_built() {
        // The key holds a newline, so the client refuses it.
        let replies = Replies {
            secret: wiremock::ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "YQpi" }
            })),
            command: wiremock::ResponseTemplate::new(200)
                .set_body_json(json!({ "id": 9, "status": "started" })),
            list: wiremock::ResponseTemplate::new(200).set_body_json(json!([])),
            age: chrono::Duration::hours(7),
        };

        let (status, _server) = run_pending(replies, AppType::Sonarr, 3).await;

        assert_eq!(status.pending_command_id, None);
        assert!(
            status
                .last_backup_result
                .as_deref()
                .is_some_and(|r| r.starts_with("error:") && r.contains("6 hours"))
        );
    }

    /// A new backup is made, and every list after the two that the request needs fails.
    #[tokio::test]
    async fn a_failed_list_after_a_new_backup_keeps_the_previous_count() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let client = build_mock_client(&server.uri()).await;
        let mut app = make_test_app("my-radarr", "test", AppType::Radarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 9,
        });
        app.spec.api_key_secret = Some("radarr-key".into());
        app.status = Some(servarr_crds::ServarrAppStatus {
            backup_status: Some(CrdBackupStatus {
                last_backup_time: Some("2000-01-01T00:00:00Z".into()),
                last_backup_result: Some("success".into()),
                backup_count: 4,
                pending_command_id: None,
            }),
            ..Default::default()
        });
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/radarr-key"))
            .respond_with(secret_ok_for("radarr-key"))
            .mount(&server)
            .await;
        let entry =
            |name: &str| json!({ "id": 1, "name": name, "path": format!("/b/{name}"), "size": 5 });
        for body in [json!([]), json!([entry("new.zip")])] {
            Mock::given(method("GET"))
                .and(path("/api/v3/system/backup"))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(ResponseTemplate::new(500))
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
        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let uri = server.uri();

        let status = maybe_run_backup(&client, &app, &recorder, &obj_ref, Some(&uri))
            .await
            .expect("a backup status");

        assert_eq!(status.last_backup_result.as_deref(), Some("success"));
        assert_eq!(status.backup_count, 4);
    }

    fn secret_ok_for(name: &str) -> wiremock::ResponseTemplate {
        wiremock::ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": { "name": name, "namespace": "test" },
            "data": { "api-key": "c29uYXJyLWtleQ==" }
        }))
    }
}
