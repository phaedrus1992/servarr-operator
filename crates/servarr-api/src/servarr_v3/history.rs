//! The download history of Sonarr, Radarr, and Lidarr (#841).

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::{AppKind, ServarrClient, map_sdk_err};
use crate::client::ApiError;

const PAGE_SIZE: i32 = 100;
/// Bounds one read to 10,000 records.
const MAX_PAGES: i32 = 100;

/// One history record, reduced to what loop detection reads.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryRecord {
    pub id: i32,
    /// The episode, movie, or album.
    pub content_id: i32,
    /// The `eventType` of the app, such as `grabbed` or `downloadFailed`.
    pub event: String,
    /// RFC 3339 time.
    pub date: String,
    pub download_id: Option<String>,
    pub title: String,
    /// The `reason` entry of the record data, which a file deletion carries.
    pub reason: Option<String>,
}

struct RawRecord {
    id: Option<i32>,
    content_id: Option<i32>,
    event: Option<String>,
    date: Option<String>,
    download_id: Option<String>,
    title: Option<String>,
    data: Option<HashMap<String, String>>,
}

fn event_name(event: &impl Serialize) -> Option<String> {
    match serde_json::to_value(event) {
        Ok(serde_json::Value::String(name)) => Some(name),
        _ => None,
    }
}

macro_rules! records_from {
    ($response:expr, $content:ident) => {{
        $response
            .map_err(map_sdk_err)?
            .records
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .map(|r| RawRecord {
                id: r.id,
                content_id: r.$content,
                event: r.event_type.as_ref().and_then(event_name),
                date: r.date,
                download_id: r.download_id.flatten(),
                title: r.source_title.flatten(),
                data: r.data.flatten(),
            })
            .collect::<Vec<_>>()
    }};
}

fn complete(raw: RawRecord) -> Result<HistoryRecord, ApiError> {
    let missing = ApiError::IncompleteSnapshot("a history record has no identity or time");
    let (Some(id), Some(content_id), Some(event), Some(date)) =
        (raw.id, raw.content_id, raw.event, raw.date)
    else {
        return Err(missing);
    };
    Ok(HistoryRecord {
        id,
        content_id,
        event,
        date,
        download_id: raw.download_id.filter(|d| !d.is_empty()),
        title: raw.title.unwrap_or_default(),
        reason: raw.data.and_then(|mut d| d.remove("reason")),
    })
}

impl ServarrClient {
    /// Read the history, newest first, back to the first record that `is_old` accepts.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] when a request fails, a record is incomplete, or the window
    /// holds more records than one read allows. A partial window is never returned.
    pub async fn history_since(
        &self,
        is_old: impl Fn(&str) -> bool,
    ) -> Result<Vec<HistoryRecord>, ApiError> {
        let mut records = Vec::new();
        let mut seen = HashSet::new();
        for number in 1..=MAX_PAGES {
            let page = self.history_page(number).await?;
            let last_page = page.len() < usize::try_from(PAGE_SIZE).unwrap_or(usize::MAX);
            let before = seen.len();
            for raw in page {
                let record = complete(raw)?;
                if is_old(&record.date) {
                    return Ok(records);
                }
                if seen.insert(record.id) {
                    records.push(record);
                }
            }
            if last_page {
                return Ok(records);
            }
            if seen.len() == before {
                return Err(ApiError::IncompleteSnapshot("a page added no records"));
            }
        }
        Err(ApiError::IncompleteSnapshot(
            "the window holds more records than the page limit",
        ))
    }

    async fn history_page(&self, number: i32) -> Result<Vec<RawRecord>, ApiError> {
        let (page, size) = (Some(number), Some(PAGE_SIZE));
        let sort = Some("date");
        Ok(match self.kind {
            AppKind::Sonarr => records_from!(
                sonarr::apis::history_api::get_history(
                    &self.sonarr_config,
                    page,
                    size,
                    sort,
                    Some(sonarr::models::SortDirection::Descending),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await,
                episode_id
            ),
            AppKind::Radarr => records_from!(
                radarr::apis::history_api::get_history(
                    &self.radarr_config,
                    page,
                    size,
                    sort,
                    Some(radarr::models::SortDirection::Descending),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await,
                movie_id
            ),
            AppKind::Lidarr => records_from!(
                lidarr::apis::history_api::get_history(
                    &self.lidarr_config,
                    page,
                    size,
                    sort,
                    Some(lidarr::models::SortDirection::Descending),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await,
                album_id
            ),
            AppKind::Prowlarr => return Err(ApiError::IncompleteSnapshot("no history")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn grab(id: i32, date: &str) -> Value {
        json!({
            "id": id, "episodeId": 7, "eventType": "grabbed", "date": date,
            "downloadId": "abc", "sourceTitle": "Show S01E01",
        })
    }

    async fn mount(server: &MockServer, route: &str, number: i32, records: Value) {
        Mock::given(method("GET"))
            .and(path(route))
            .and(query_param("page", number.to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "records": records })))
            .mount(server)
            .await;
    }

    fn client(server: &MockServer) -> ServarrClient {
        ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client")
    }

    #[tokio::test]
    async fn stops_at_the_first_record_outside_the_window() {
        let server = MockServer::start().await;
        let records = json!([
            grab(2, "2026-01-09T00:00:00Z"),
            grab(1, "2025-01-01T00:00:00Z")
        ]);
        mount(&server, "/api/v3/history", 1, records).await;

        let history = client(&server)
            .history_since(|date| date < "2026-01-01")
            .await
            .expect("history");

        assert_eq!(history.len(), 1);
        assert_eq!(history[0].content_id, 7);
        assert_eq!(history[0].event, "grabbed");
    }

    #[tokio::test]
    async fn a_record_without_a_content_id_fails_the_read() {
        let server = MockServer::start().await;
        let records = json!([{ "id": 1, "eventType": "grabbed", "date": "2026-01-09T00:00:00Z" }]);
        mount(&server, "/api/v3/history", 1, records).await;

        assert!(client(&server).history_since(|_| false).await.is_err());
    }

    #[tokio::test]
    async fn a_repeated_full_page_fails_the_read() {
        let server = MockServer::start().await;
        let page: Vec<Value> = (0..100).map(|i| grab(i, "2026-01-09T00:00:00Z")).collect();
        mount(&server, "/api/v3/history", 1, json!(page)).await;
        mount(&server, "/api/v3/history", 2, json!(page)).await;

        let error = client(&server).history_since(|_| false).await;

        assert!(error.is_err_and(|e| e.log_summary().contains("no records")));
    }
}
