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
    #[serde(default)]
    status: String,
}

impl ServarrClient {
    /// Run the `Backup` command, wait for it, and return the new backup.
    ///
    /// `None` means that the command did not end in time. The app still runs it.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when the command cannot start, when it fails, or when no new
    /// backup appears after it.
    pub async fn create_backup(&self) -> Result<Option<Backup>, ApiError> {
        self.create_backup_within(WAIT_LIMIT).await
    }

    async fn create_backup_within(&self, limit: Duration) -> Result<Option<Backup>, ApiError> {
        // The client base is `api/v3/`, and Lidarr and Prowlarr serve `api/v1/`.
        let base = match self.kind {
            AppKind::Sonarr | AppKind::Radarr => "",
            AppKind::Lidarr | AppKind::Prowlarr => "../v1/",
        };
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
            return Ok(None);
        }
        self.list_backups()
            .await?
            .into_iter()
            .find(|b| !known.contains(&b.name))
            .map(Some)
            .ok_or(ApiError::IncompleteSnapshot(
                "the backup command left no new backup",
            ))
    }

    /// Wait until the command ends. `true` means completed, and `false` means that the app
    /// still reported it as running when the limit passed.
    ///
    /// A failed read is tried again, because a busy app can miss one. A wait that ends on
    /// failed reads is an error, because nothing shows that the backup runs.
    async fn wait_for_command(
        &self,
        base: &str,
        id: i64,
        limit: Duration,
    ) -> Result<bool, ApiError> {
        let deadline = Instant::now() + limit;
        let route = format!("{base}command/{id}");
        let mut last: Result<(), ApiError> = Err(ApiError::IncompleteSnapshot(
            "the backup command gave no state",
        ));
        while let Ok(read) = timeout_at(deadline, self.http.get::<Command>(&route)).await {
            match read {
                Ok(command) => match command.status.as_str() {
                    "completed" => return Ok(true),
                    "failed" | "aborted" | "cancelled" | "orphaned" => {
                        return Err(ApiError::IncompleteSnapshot("the backup command failed"));
                    }
                    _ => last = Ok(()),
                },
                // A lost command or a refused key does not heal within the wait.
                Err(
                    e @ ApiError::ApiResponse {
                        status: 401 | 403 | 404,
                        ..
                    },
                ) => return Err(e),
                Err(e) => {
                    warn!(error = %e.log_summary(), "cannot read the backup command");
                    last = Err(e);
                }
            }
            if timeout_at(deadline, sleep(POLL_INTERVAL)).await.is_err() {
                break;
            }
        }
        last.map(|()| false)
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
            .map(|made| made.expect("a finished backup"))
    }

    #[tokio::test]
    async fn a_command_that_cannot_be_read_is_an_error_and_not_pending() {
        for status in [404, 500] {
            let server = app("v3", "started", json!([backup("old.zip")])).await;
            server.reset().await;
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
            let client = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");

            let made = client
                .create_backup_within(Duration::from_millis(300))
                .await;

            assert!(made.is_err(), "status {status}");
        }
    }

    #[tokio::test]
    async fn a_command_that_still_runs_gives_no_backup_and_no_error() {
        let server = app("v3", "started", json!([backup("old.zip")])).await;
        let client = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");

        let made = client
            .create_backup_within(Duration::from_millis(300))
            .await;

        assert!(made.is_ok_and(|b| b.is_none()));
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
}
