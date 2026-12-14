//! Counts of the download queue of Sonarr, Radarr, and Lidarr (#835).

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;

use super::{AppKind, ServarrClient, map_sdk_err};
use crate::client::ApiError;

/// Records per page. The largest page that the arr apps serve without a long query.
const PAGE_SIZE: i32 = 100;
/// Bounds one poll to 10,000 records.
const MAX_PAGES: i32 = 100;

/// The `trackedDownloadState` values that get their own label. Any other value is `other`.
pub const QUEUE_STATES: &[&str] = &[
    "downloading",
    "importBlocked",
    "importPending",
    "importing",
    "imported",
    "failedPending",
    "failed",
    "ignored",
    // Lidarr names its failure states differently.
    "downloadFailed",
    "downloadFailedPending",
    "importFailed",
    "other",
];

/// The queue `status` values that get their own label. Any other value is `other`.
pub const QUEUE_STATUSES: &[&str] = &[
    "unknown",
    "queued",
    "paused",
    "downloading",
    "completed",
    "failed",
    "warning",
    "delay",
    "downloadClientUnavailable",
    "fallback",
    "other",
];

/// Number of queue records for each pair of state and status.
pub type QueueCounts = BTreeMap<(&'static str, &'static str), u32>;

struct Record {
    id: Option<i32>,
    state: &'static str,
    status: &'static str,
}

struct Page {
    total: i32,
    records: Vec<Record>,
}

fn label(
    value: &impl Serialize,
    known: &'static [&'static str],
    absent: &'static str,
) -> &'static str {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(text)) => known
            .iter()
            .find(|k| k.eq_ignore_ascii_case(&text))
            .copied()
            .unwrap_or("other"),
        _ => absent,
    }
}

macro_rules! page_from {
    ($response:expr) => {{
        let response = $response.map_err(map_sdk_err)?;
        Page {
            total: response
                .total_records
                .ok_or_else(|| incomplete("no total"))?,
            records: response
                .records
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .map(|r| Record {
                    id: r.id,
                    state: label(&r.tracked_download_state, QUEUE_STATES, "other"),
                    status: label(&r.status, QUEUE_STATUSES, "unknown"),
                })
                .collect(),
        }
    }};
}

fn incomplete(reason: &'static str) -> ApiError {
    ApiError::IncompleteSnapshot(reason)
}

impl ServarrClient {
    /// Count the whole download queue. `None` for an app that has no queue.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when a request fails, or when the pages do not add up to one
    /// consistent snapshot. A partial count is never returned.
    pub async fn queue_counts(&self) -> Result<Option<QueueCounts>, ApiError> {
        if matches!(self.kind, AppKind::Prowlarr) {
            return Ok(None);
        }
        let mut counts = QueueCounts::new();
        let mut seen = HashSet::new();
        let mut expected = None;
        for number in 1..=MAX_PAGES {
            let page = self.queue_page(number).await?;
            if *expected.get_or_insert(page.total) != page.total {
                return Err(incomplete("the total changed between pages"));
            }
            let before = seen.len();
            for record in page.records {
                let id = record.id.ok_or_else(|| incomplete("a record has no id"))?;
                if seen.insert(id) {
                    *counts.entry((record.state, record.status)).or_default() += 1;
                }
            }
            if usize::try_from(page.total).is_ok_and(|total| seen.len() >= total) {
                return Ok(Some(counts));
            }
            if seen.len() == before {
                return Err(incomplete("a page added no records"));
            }
        }
        Err(incomplete("the queue is larger than the page limit"))
    }

    async fn queue_page(&self, number: i32) -> Result<Page, ApiError> {
        let (page, size) = (Some(number), Some(PAGE_SIZE));
        let all = Some(true);
        Ok(match self.kind {
            AppKind::Sonarr => page_from!(
                sonarr::apis::queue_api::get_queue(
                    &self.sonarr_config,
                    page,
                    size,
                    None,
                    None,
                    all,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await
            ),
            AppKind::Radarr => page_from!(
                radarr::apis::queue_api::get_queue(
                    &self.radarr_config,
                    page,
                    size,
                    None,
                    None,
                    all,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await
            ),
            AppKind::Lidarr => page_from!(
                lidarr::apis::queue_api::get_queue(
                    &self.lidarr_config,
                    page,
                    size,
                    None,
                    None,
                    all,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await
            ),
            AppKind::Prowlarr => return Err(incomplete("Prowlarr has no queue")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn record(id: i32, status: &str, state: &str) -> Value {
        json!({ "id": id, "status": status, "trackedDownloadState": state })
    }

    async fn mount_page(server: &MockServer, route: &str, number: i32, total: i32, records: Value) {
        Mock::given(method("GET"))
            .and(path(route))
            .and(query_param("page", number.to_string()))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "totalRecords": total, "records": records })),
            )
            .mount(server)
            .await;
    }

    fn client(server: &MockServer, kind: AppKind) -> ServarrClient {
        ServarrClient::new(&server.uri(), "key", kind).expect("client")
    }

    #[tokio::test]
    async fn counts_every_page_and_drops_a_repeated_record() {
        let server = MockServer::start().await;
        let route = "/api/v3/queue";
        let first = json!([
            record(1, "completed", "importPending"),
            record(2, "completed", "importPending"),
        ]);
        let second = json!([
            record(2, "completed", "importPending"),
            record(3, "downloading", "downloading"),
        ]);
        mount_page(&server, route, 1, 3, first).await;
        mount_page(&server, route, 2, 3, second).await;

        let counts = client(&server, AppKind::Sonarr)
            .queue_counts()
            .await
            .expect("counts")
            .expect("Sonarr has a queue");

        assert_eq!(counts[&("importPending", "completed")], 2);
        assert_eq!(counts[&("downloading", "downloading")], 1);
    }

    #[tokio::test]
    async fn lidarr_uses_its_own_api_version_and_free_form_status() {
        let server = MockServer::start().await;
        let records = json!([record(1, "somethingNew", "importBlocked")]);
        mount_page(&server, "/api/v1/queue", 1, 1, records).await;

        let counts = client(&server, AppKind::Lidarr)
            .queue_counts()
            .await
            .expect("counts")
            .expect("Lidarr has a queue");

        assert_eq!(counts[&("importBlocked", "other")], 1);
    }

    #[tokio::test]
    async fn lidarr_failure_states_keep_their_names() {
        let server = MockServer::start().await;
        let records = json!([
            record(1, "failed", "importFailed"),
            record(2, "failed", "downloadFailed"),
        ]);
        mount_page(&server, "/api/v1/queue", 1, 2, records).await;

        let counts = client(&server, AppKind::Lidarr)
            .queue_counts()
            .await
            .expect("counts")
            .expect("Lidarr has a queue");

        assert_eq!(counts[&("importFailed", "failed")], 1);
        assert_eq!(counts[&("downloadFailed", "failed")], 1);
    }

    #[tokio::test]
    async fn a_changed_total_is_an_error() {
        let server = MockServer::start().await;
        let route = "/api/v3/queue";
        mount_page(
            &server,
            route,
            1,
            2,
            json!([record(1, "queued", "downloading")]),
        )
        .await;
        mount_page(
            &server,
            route,
            2,
            5,
            json!([record(2, "queued", "downloading")]),
        )
        .await;

        let error = client(&server, AppKind::Radarr).queue_counts().await;

        assert!(error.is_err_and(|e| e.log_summary().contains("total changed")));
    }

    #[tokio::test]
    async fn a_page_with_no_new_record_is_an_error() {
        let server = MockServer::start().await;
        let route = "/api/v3/queue";
        mount_page(
            &server,
            route,
            1,
            2,
            json!([record(1, "queued", "downloading")]),
        )
        .await;
        mount_page(&server, route, 2, 2, json!([])).await;

        assert!(
            client(&server, AppKind::Sonarr)
                .queue_counts()
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn an_empty_queue_is_a_complete_snapshot() {
        let server = MockServer::start().await;
        mount_page(&server, "/api/v3/queue", 1, 0, json!([])).await;

        let counts = client(&server, AppKind::Sonarr).queue_counts().await;

        assert_eq!(counts.expect("counts"), Some(QueueCounts::new()));
    }

    #[tokio::test]
    async fn prowlarr_has_no_queue() {
        let server = MockServer::start().await;
        let counts = client(&server, AppKind::Prowlarr).queue_counts().await;
        assert_eq!(counts.expect("no request"), None);
    }
}
