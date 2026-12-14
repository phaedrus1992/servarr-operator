//! The download history of Sonarr, Radarr, and Lidarr (#841).

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::Value;

use super::{AppKind, ServarrClient};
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

/// The operator reads the page itself. The SDK types refuse a `null` in `data` and an
/// event type that they do not know, and each of these fails a whole page.
#[derive(Deserialize)]
struct Page {
    records: Option<Vec<RawRecord>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRecord {
    id: Option<i32>,
    episode_id: Option<i32>,
    movie_id: Option<i32>,
    album_id: Option<i32>,
    event_type: Option<String>,
    date: Option<String>,
    download_id: Option<String>,
    source_title: Option<String>,
    data: Option<HashMap<String, Value>>,
}

fn complete(raw: RawRecord, kind: AppKind) -> Result<HistoryRecord, ApiError> {
    let missing = ApiError::IncompleteSnapshot("a history record has no identity or time");
    let content_id = match kind {
        AppKind::Sonarr => raw.episode_id,
        AppKind::Radarr => raw.movie_id,
        AppKind::Lidarr => raw.album_id,
        AppKind::Prowlarr => None,
    };
    let (Some(id), Some(content_id), Some(event), Some(date)) =
        (raw.id, content_id, raw.event_type, raw.date)
    else {
        return Err(missing);
    };
    let reason = raw
        .data
        .and_then(|mut d| d.remove("reason"))
        .and_then(|v| v.as_str().map(str::to_string));
    Ok(HistoryRecord {
        id,
        content_id,
        event,
        date,
        download_id: raw.download_id.filter(|d| !d.is_empty()),
        title: raw.source_title.unwrap_or_default(),
        reason,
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
        let mut newest_allowed: Option<String> = None;
        for number in 1..=MAX_PAGES {
            let page = self.history_page(number).await?;
            let last_page = page.len() < usize::try_from(PAGE_SIZE).unwrap_or(usize::MAX);
            let before = seen.len();
            for raw in page {
                let record = complete(raw, self.kind)?;
                // A new record moves older ones to the next page, so a page can repeat them.
                if seen.contains(&record.id) {
                    continue;
                }
                // The stop at the window start is correct only when the newest comes first.
                // The first 19 characters are the time to the second.
                let second: String = record.date.chars().take(19).collect();
                if newest_allowed.is_some_and(|previous| second > previous) {
                    return Err(ApiError::IncompleteSnapshot(
                        "the history is not sorted newest first",
                    ));
                }
                newest_allowed = Some(second);
                if is_old(&record.date) {
                    return Ok(records);
                }
                seen.insert(record.id);
                records.push(record);
            }
            if last_page {
                return Ok(records);
            }
            if seen.len() == before {
                return Err(ApiError::IncompleteSnapshot("a page added no records"));
            }
        }
        Err(ApiError::IncompleteSnapshot(
            "the window holds more records than the page limit, so lower windowDays",
        ))
    }

    async fn history_page(&self, number: i32) -> Result<Vec<RawRecord>, ApiError> {
        // The client base is `api/v3/`, and Lidarr serves `api/v1/`.
        let route = match self.kind {
            AppKind::Sonarr | AppKind::Radarr => "history",
            AppKind::Lidarr => "../v1/history",
            AppKind::Prowlarr => return Err(ApiError::IncompleteSnapshot("no history")),
        };
        let query = format!(
            "{route}?page={number}&pageSize={PAGE_SIZE}&sortKey=date&sortDirection=descending"
        );
        let page: Page = self.http.get(&query).await?;
        page.records.ok_or(ApiError::IncompleteSnapshot(
            "a history page has no records list",
        ))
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

    proptest::proptest! {
        /// A record is read only when it has an identity and a time.
        #[test]
        fn complete_needs_every_identity_field(
            id in proptest::option::of(0..9i32),
            content_id in proptest::option::of(0..9i32),
            event in proptest::option::of("[a-z]{0,8}"),
            date in proptest::option::of("[0-9TZ:-]{0,20}"),
            download_id in proptest::option::of("[a-z]{0,4}"),
        ) {
            let whole = id.is_some() && content_id.is_some() && event.is_some() && date.is_some();
            let empty = download_id.as_deref() == Some("");
            let raw = RawRecord {
                id,
                episode_id: content_id,
                movie_id: None,
                album_id: None,
                event_type: event,
                date,
                download_id,
                source_title: None,
                data: None,
            };
            let result = complete(raw, AppKind::Sonarr);
            proptest::prop_assert_eq!(result.is_ok(), whole);
            if let Ok(record) = result {
                proptest::prop_assert!(!empty || record.download_id.is_none());
            }
        }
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
    async fn null_data_values_and_new_event_types_are_read() {
        let server = MockServer::start().await;
        let mut record = grab(1, "2026-01-09T00:00:00Z");
        record["eventType"] = json!("someNewEvent");
        record["data"] = json!({ "releaseGroup": null, "reason": "Upgrade" });
        mount(&server, "/api/v3/history", 1, json!([record])).await;

        let history = client(&server)
            .history_since(|_| false)
            .await
            .expect("history");

        assert_eq!(history[0].event, "someNewEvent");
        assert_eq!(history[0].reason.as_deref(), Some("Upgrade"));
    }

    #[tokio::test]
    async fn a_history_in_the_wrong_order_fails_the_read() {
        let server = MockServer::start().await;
        let records = json!([
            grab(1, "2026-01-01T00:00:00Z"),
            grab(2, "2026-01-09T00:00:00Z")
        ]);
        mount(&server, "/api/v3/history", 1, records).await;

        assert!(client(&server).history_since(|_| false).await.is_err());
    }

    #[tokio::test]
    async fn a_page_without_a_records_list_fails_the_read() {
        let server = MockServer::start().await;
        mount(&server, "/api/v3/history", 1, Value::Null).await;

        assert!(client(&server).history_since(|_| false).await.is_err());
    }

    #[tokio::test]
    async fn lidarr_history_is_read_from_api_v1() {
        let server = MockServer::start().await;
        let records = json!([{
            "id": 1, "albumId": 4, "eventType": "grabbed", "date": "2026-01-09T00:00:00Z",
        }]);
        mount(&server, "/api/v1/history", 1, records).await;
        let lidarr = ServarrClient::new(&server.uri(), "key", AppKind::Lidarr).expect("client");

        let history = lidarr.history_since(|_| false).await.expect("history");

        assert_eq!(history[0].content_id, 4);
    }

    #[tokio::test]
    async fn a_page_that_repeats_earlier_records_is_read() {
        let server = MockServer::start().await;
        let at = |i: i32| format!("2026-01-09T00:{:02}:{:02}Z", i / 60, i % 60);
        let first: Vec<Value> = (100..200).rev().map(|i| grab(i, &at(i))).collect();
        let second: Vec<Value> = [101, 100, 99].iter().map(|&i| grab(i, &at(i))).collect();
        mount(&server, "/api/v3/history", 1, json!(first)).await;
        mount(&server, "/api/v3/history", 2, json!(second)).await;

        let history = client(&server)
            .history_since(|_| false)
            .await
            .expect("history");

        assert_eq!(history.len(), 101);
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
