//! Create a backup through the command queue of the app (#934).
//!
//! The apps answer `POST system/backup` with 405. A backup is the command `Backup`.

use std::collections::HashSet;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use tokio::time::{Instant, sleep, timeout_at};
use tracing::warn;

use super::{AppKind, Backup, ServarrClient};
use crate::client::ApiError;

/// The wait between two reads of the command state.
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// A backup of a large library takes tens of seconds. This bounds one reconcile.
const WAIT_LIMIT: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
struct Command {
    id: i64,
    /// The app names every command. A response with no name is read as a backup.
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
}

/// The state of a backup request after the wait of one reconcile.
#[derive(Debug, Clone)]
pub enum BackupRun {
    /// The command completed, and this is the new backup.
    Created(Backup),
    /// The command did not end in time. The app still runs it under this command id.
    Running(i64),
}

/// The command base path. The client base is `api/v3/`, and Lidarr and Prowlarr serve `api/v1/`.
fn command_base(kind: AppKind) -> &'static str {
    match kind {
        AppKind::Sonarr | AppKind::Radarr => "",
        AppKind::Lidarr | AppKind::Prowlarr => "../v1/",
    }
}

/// Map the state text of a command. `true` means completed, `false` means still running.
fn command_done(status: &str) -> Result<bool, ApiError> {
    match status {
        "completed" => Ok(true),
        "failed" | "aborted" | "cancelled" | "orphaned" => {
            Err(ApiError::IncompleteSnapshot("the backup command failed"))
        }
        "queued" | "started" | "" => Ok(false),
        other => {
            warn!(
                status = other,
                "unknown state of the backup command, read as running"
            );
            Ok(false)
        }
    }
}

impl ServarrClient {
    /// Run the `Backup` command, wait for it, and return the new backup.
    ///
    /// [`BackupRun::Running`] means that the command did not end in time. The app still runs
    /// it, and [`ServarrClient::backup_command_done`] reads its result later.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the command cannot start, when it fails, or when no new
    /// backup appears after it.
    pub async fn create_backup(&self) -> Result<BackupRun, ApiError> {
        self.create_backup_within(WAIT_LIMIT).await
    }

    async fn create_backup_within(&self, limit: Duration) -> Result<BackupRun, ApiError> {
        let base = command_base(self.kind);
        let known: HashSet<String> = self
            .list_backups()
            .await?
            .into_iter()
            .map(|b| b.name)
            .collect();
        let command: Command = self
            .http
            .post(&format!("{base}command"), &json!({ "name": "Backup" }))
            .await?;
        if !self.wait_for_command(base, command.id, limit).await? {
            return Ok(BackupRun::Running(command.id));
        }
        self.list_backups()
            .await?
            .into_iter()
            .find(|b| !known.contains(&b.name))
            .map(BackupRun::Created)
            .ok_or(ApiError::IncompleteSnapshot(
                "the backup command left no new backup",
            ))
    }

    /// Wait until the command ends. `true` means completed, and `false` means that the app
    /// still reported it as running when the limit passed.
    ///
    /// A failed read is tried again, because a busy app can miss one. A wait that ends on
    /// failed reads is `false` too: the app accepted the command, so the caller keeps its id
    /// and reads the result later.
    async fn wait_for_command(
        &self,
        base: &str,
        id: i64,
        limit: Duration,
    ) -> Result<bool, ApiError> {
        let deadline = Instant::now() + limit;
        let route = format!("{base}command/{id}");
        while let Ok(read) = timeout_at(deadline, self.http.get::<Command>(&route)).await {
            match read {
                Ok(command) => {
                    if command_done(&command.status)? {
                        return Ok(true);
                    }
                }
                // A lost command or a refused key does not heal within the wait.
                Err(
                    e @ ApiError::ApiResponse {
                        status: 401 | 403 | 404,
                        ..
                    },
                ) => return Err(e),
                Err(e) => {
                    warn!(error = %e.log_summary(), "cannot read the backup command");
                }
            }
            if timeout_at(deadline, sleep(POLL_INTERVAL)).await.is_err() {
                break;
            }
        }
        Ok(false)
    }

    /// Read the state of a backup command once. `true` means completed, and `false` means that
    /// the app still runs it.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the command failed, when the app no longer knows it
    /// (404), or when the read fails.
    pub async fn backup_command_done(&self, id: i64) -> Result<bool, ApiError> {
        let route = format!("{}command/{id}", command_base(self.kind));
        let command: Command = self.http.get(&route).await?;
        if !command.name.is_empty() && command.name != "Backup" {
            return Err(ApiError::IncompleteSnapshot("the command is not a backup"));
        }
        command_done(&command.status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn backup(name: &str) -> Value {
        json!({ "id": 1, "name": name, "path": format!("/backup/manual/{name}"), "size": 5 })
    }

    async fn get_once(server: &MockServer, route: &str, body: Value) {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .up_to_n_times(1)
            .mount(server)
            .await;
    }

    /// An app whose command ends with `status`, and that lists `after` afterwards.
    async fn app(api: &str, status: &str, after: Value) -> MockServer {
        let server = MockServer::start().await;
        get_once(
            &server,
            &format!("/api/{api}/system/backup"),
            json!([backup("old.zip")]),
        )
        .await;
        get_once(&server, &format!("/api/{api}/system/backup"), after).await;
        Mock::given(method("POST"))
            .and(path(format!("/api/{api}/command")))
            .and(body_json(json!({ "name": "Backup" })))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 9 })))
            .mount(&server)
            .await;
        get_once(
            &server,
            &format!("/api/{api}/command/9"),
            json!({ "id": 9, "status": status }),
        )
        .await;
        server
    }

    async fn create(server: &MockServer, kind: AppKind) -> Result<Backup, ApiError> {
        ServarrClient::new(&server.uri(), "key", kind)
            .expect("client")
            .create_backup()
            .await
            .map(|made| match made {
                BackupRun::Created(backup) => backup,
                BackupRun::Running(id) => panic!("command {id} still runs"),
            })
    }

    /// An app whose `command/9` answers `status`, and whose backup list is empty.
    async fn app_with_command_status(status: u16) -> MockServer {
        let server = MockServer::start().await;
        get_once(&server, "/api/v3/system/backup", json!([])).await;
        Mock::given(method("POST"))
            .and(path("/api/v3/command"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 9 })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/command/9"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_command_that_the_app_lost_is_an_error() {
        let server = app_with_command_status(404).await;
        let client = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");

        let made = client
            .create_backup_within(Duration::from_millis(300))
            .await;

        assert!(made.is_err());
    }

    #[tokio::test]
    async fn a_command_that_cannot_be_read_in_time_keeps_its_id() {
        let server = app_with_command_status(500).await;
        let client = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");

        let made = client
            .create_backup_within(Duration::from_millis(300))
            .await;

        assert!(matches!(made, Ok(BackupRun::Running(9))));
    }

    #[tokio::test]
    async fn a_command_that_still_runs_gives_no_backup_and_no_error() {
        let server = app("v3", "started", json!([backup("old.zip")])).await;
        let client = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");

        let made = client
            .create_backup_within(Duration::from_millis(300))
            .await;

        assert!(matches!(made, Ok(BackupRun::Running(9))));
    }

    #[tokio::test]
    async fn returns_the_backup_that_the_command_made() {
        for (kind, api) in [(AppKind::Sonarr, "v3"), (AppKind::Lidarr, "v1")] {
            let after = json!([backup("old.zip"), backup("new.zip")]);
            let server = app(api, "completed", after).await;

            let made = create(&server, kind).await.expect("backup");

            assert_eq!(made.name, "new.zip");
        }
    }

    #[tokio::test]
    async fn a_failed_command_is_an_error() {
        let server = app("v3", "failed", json!([backup("old.zip")])).await;

        let error = create(&server, AppKind::Sonarr).await;

        assert!(error.is_err_and(|e| e.log_summary().contains("command failed")));
    }

    #[tokio::test]
    async fn a_command_with_no_new_backup_is_an_error() {
        let server = app("v3", "completed", json!([backup("old.zip")])).await;

        let error = create(&server, AppKind::Sonarr).await;

        assert!(error.is_err_and(|e| e.log_summary().contains("no new backup")));
    }

    #[tokio::test]
    async fn reads_a_later_command_state_once() {
        for (status, done) in [("started", false), ("queued", false), ("completed", true)] {
            let server = MockServer::start().await;
            get_once(
                &server,
                "/api/v3/command/9",
                json!({ "id": 9, "status": status }),
            )
            .await;
            let client = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");

            assert_eq!(client.backup_command_done(9).await.expect("state"), done);
        }
    }

    #[tokio::test]
    async fn a_later_read_of_another_command_is_an_error() {
        let server = MockServer::start().await;
        get_once(
            &server,
            "/api/v3/command/9",
            json!({ "id": 9, "name": "RefreshSeries", "status": "completed" }),
        )
        .await;
        let client = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");

        let read = client.backup_command_done(9).await;

        assert!(read.is_err_and(|e| e.log_summary().contains("not a backup")));
    }

    #[tokio::test]
    async fn a_later_read_of_a_failed_or_lost_command_is_an_error() {
        let failed = MockServer::start().await;
        get_once(
            &failed,
            "/api/v1/command/9",
            json!({ "id": 9, "status": "failed" }),
        )
        .await;
        let lost = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/command/9"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&lost)
            .await;

        let lidarr = ServarrClient::new(&failed.uri(), "key", AppKind::Lidarr).expect("client");
        let sonarr = ServarrClient::new(&lost.uri(), "key", AppKind::Sonarr).expect("client");

        assert!(lidarr.backup_command_done(9).await.is_err());
        assert!(sonarr.backup_command_done(9).await.is_err());
    }
}
