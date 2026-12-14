//! Create a backup through the command queue of the app (#934).
//!
//! The apps answer `POST system/backup` with 405. A backup is the command `Backup`.

use std::collections::HashSet;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use super::{AppKind, Backup, ServarrClient};
use crate::client::ApiError;

/// The wait between two reads of the command state.
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// A backup of a large library takes tens of seconds. This bounds one reconcile.
const POLL_LIMIT: u32 = 60;

#[derive(Deserialize)]
struct Command {
    id: i64,
    #[serde(default)]
    status: String,
}

impl ServarrClient {
    /// Run the `Backup` command, wait for it, and return the new backup.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when a request fails, the command does not complete, or no
    /// new backup appears.
    pub async fn create_backup(&self) -> Result<Backup, ApiError> {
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
        self.wait_for_command(base, command.id).await?;
        self.list_backups()
            .await?
            .into_iter()
            .find(|b| !known.contains(&b.name))
            .ok_or(ApiError::IncompleteSnapshot(
                "the backup command left no new backup",
            ))
    }

    async fn wait_for_command(&self, base: &str, id: i64) -> Result<(), ApiError> {
        for _ in 0..POLL_LIMIT {
            let command: Command = self.http.get(&format!("{base}command/{id}")).await?;
            match command.status.as_str() {
                "completed" => return Ok(()),
                "failed" | "aborted" | "cancelled" | "orphaned" => {
                    return Err(ApiError::IncompleteSnapshot("the backup command failed"));
                }
                _ => tokio::time::sleep(POLL_INTERVAL).await,
            }
        }
        Err(ApiError::IncompleteSnapshot(
            "the backup command did not complete in time",
        ))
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
