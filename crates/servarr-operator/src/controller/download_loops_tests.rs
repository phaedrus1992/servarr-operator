use super::*;
use serde_json::{Value, json};
use servarr_crds::ServarrAppSpec;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MAPS: &str = "/api/v1/namespaces/media/configmaps";

fn app(name: &str) -> ServarrApp {
    let mut app = ServarrApp::new(
        name,
        ServarrAppSpec {
            app: AppType::Sonarr,
            api_key_secret: Some("key".into()),
            download_loop_detection: serde_json::from_value(json!({ "enabled": true })).ok(),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some(format!("uid-{name}"));
    app
}

async fn mount(server: &MockServer, verb: &str, route: &str, status: u16, body: Value) {
    Mock::given(method(verb))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

/// Three grabs of episode 7 in the last three hours.
fn history() -> Value {
    // Newest first, as the app returns it.
    let records: Vec<Value> = (1..=3)
        .rev()
        .map(|i| {
            let date = Timestamp::now() - SignedDuration::from_hours(4 - i64::from(i));
            json!({
                "id": i, "episodeId": 7, "eventType": "grabbed", "date": date.to_string(),
                "downloadId": format!("d{i}"), "sourceTitle": "Show S01E01",
            })
        })
        .collect();
    json!({ "records": records })
}

async fn mount_report_store(server: &MockServer, name: &str, maps: Value) {
    mount(
        server,
        "GET",
        MAPS,
        200,
        json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": maps }),
    )
    .await;
    mount(
        server,
        "PATCH",
        &format!("{MAPS}/{name}-download-loops"),
        200,
        json!({ "apiVersion": "v1", "kind": "ConfigMap", "metadata": {} }),
    )
    .await;
}

async fn run(server: &MockServer, app: &ServarrApp) -> LoopStatus {
    run_at(server, app, Timestamp::now()).await
}

async fn run_at(server: &MockServer, app: &ServarrApp, now: Timestamp) -> LoopStatus {
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    // "a2V5" is "key" in base64.
    mount(
        server,
        "GET",
        "/api/v1/namespaces/media/secrets/key",
        200,
        json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": { "name": "key" }, "data": { "api-key": "a2V5" },
        }),
    )
    .await;
    check_download_loops(&client, app, Ok(server.uri()), now).await
}

fn statuses(result: &LoopStatus) -> Vec<(&str, &str)> {
    result
        .conditions
        .iter()
        .map(|c| (c.condition_type.as_str(), c.status.as_str()))
        .collect()
}

#[tokio::test]
async fn reports_a_new_loop_in_the_status_and_the_config_map() {
    let server = MockServer::start().await;
    mount(&server, "GET", "/api/v3/history", 200, history()).await;
    mount_report_store(&server, "new", json!([])).await;

    let result = run(&server, &app("new")).await;

    assert_eq!(
        statuses(&result),
        [
            (condition_types::DOWNLOAD_LOOPS_OBSERVED, "True"),
            (condition_types::DOWNLOAD_LOOPS_HEALTHY, "False"),
        ]
    );
    assert!(
        result
            .announcement
            .is_some_and(|n| n.contains("Show S01E01"))
    );
    let gauge = LOOPING_ITEMS.with_label_values(&["media", "new", "sonarr", "unknown"]);
    assert_eq!(gauge.get(), 1);
    let requests = server.received_requests().await.expect("requests");
    let patch = requests
        .iter()
        .find(|r| r.method.as_str() == "PATCH")
        .expect("patch");
    let map: Value = serde_json::from_slice(&patch.body).expect("map");
    let report: Report =
        serde_json::from_str(map["data"]["report.json"].as_str().expect("json")).expect("report");
    assert_eq!((report.total, report.active_ids), (1, vec![7]));
}

#[tokio::test]
async fn does_not_announce_a_known_loop_again() {
    let server = MockServer::start().await;
    mount(&server, "GET", "/api/v3/history", 200, history()).await;
    let report = serde_json::to_string(&Report {
        active_ids: vec![7],
        ..Default::default()
    })
    .expect("report");
    let maps = json!([{
        "metadata": {
            "name": "known-download-loops",
            "ownerReferences": [{
                "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
                "name": "known", "uid": "uid-known",
            }],
        },
        "data": { "report.json": report },
    }]);
    mount_report_store(&server, "known", maps).await;

    let result = run(&server, &app("known")).await;

    assert_eq!(result.announcement, None);
}

#[tokio::test]
async fn a_failed_read_keeps_the_last_verdict() {
    let server = MockServer::start().await;
    mount(&server, "GET", "/api/v3/history", 500, json!({})).await;
    let mut stale = app("stale");
    stale.status = Some(servarr_crds::ServarrAppStatus {
        conditions: vec![Condition::fail(
            condition_types::DOWNLOAD_LOOPS_HEALTHY,
            "LoopsDetected",
            TenantSafeMessage::new("1 item"),
            "2026-01-01T00:00:00Z",
        )],
        ..Default::default()
    });

    let result = run(&server, &stale).await;

    assert_eq!(
        statuses(&result),
        [
            (condition_types::DOWNLOAD_LOOPS_OBSERVED, "Unknown"),
            (condition_types::DOWNLOAD_LOOPS_HEALTHY, "False"),
        ]
    );
}

#[tokio::test]
async fn refuses_a_report_map_that_another_owner_made() {
    let server = MockServer::start().await;
    mount(&server, "GET", "/api/v3/history", 200, history()).await;
    let maps = json!([{ "metadata": { "name": "foreign-download-loops" } }]);
    mount_report_store(&server, "foreign", maps).await;

    let result = run(&server, &app("foreign")).await;

    assert!(result.conditions[0].message.contains("does not own it"));
}

#[tokio::test]
async fn an_app_that_never_asked_costs_no_api_call() {
    let server = MockServer::start().await;
    let mut plain = app("plain");
    plain.spec.download_loop_detection = None;

    let result = run(&server, &plain).await;

    assert!(result.conditions.is_empty());
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

proptest::proptest! {
    /// A report lists an ordered prefix of the entries, up to the limit.
    #[test]
    fn a_report_lists_a_prefix_within_the_limit(count in 0..150i32, limit in 1..100u32) {
        let entries: Vec<LoopEntry> = (0..count)
            .map(|id| LoopEntry {
                content_id: id,
                title: "t".into(),
                kind: LoopKind::Unknown,
                grabs: 3,
                first_grab: String::new(),
                last_grab: String::new(),
                evidence: Vec::new(),
            })
            .collect();
        let mut tested = app("prefix");
        let spec = tested.spec.download_loop_detection.as_mut().expect("spec");
        spec.report_limit = limit;
        let spec = spec.clone();
        let now = Timestamp::now();
        let report = build_report(&tested, &spec, &entries, now, now);
        let listed = report.entries.len();
        proptest::prop_assert_eq!(listed, entries.len().min(limit as usize));
        proptest::prop_assert_eq!(&report.entries[..], &entries[..listed]);
        proptest::prop_assert_eq!(report.total, entries.len());
    }
}

#[test]
fn many_new_loops_get_one_event_note() {
    let entries: Vec<LoopEntry> = (0..25)
        .map(|id| LoopEntry {
            content_id: id,
            title: format!("item {id}"),
            kind: LoopKind::Unknown,
            grabs: 3,
            first_grab: String::new(),
            last_grab: String::new(),
            evidence: Vec::new(),
        })
        .collect();
    let note = announcement(&entries, &BTreeSet::new(), "map").expect("note");
    assert_eq!(
        note,
        "Downloaded again and again: item 0; item 1; item 2 and 22 more. See ConfigMap map."
    );
    let known: BTreeSet<i32> = (0..25).collect();
    assert_eq!(announcement(&entries, &known, "map"), None);
}

/// An app that turned detection off after it reported.
fn disabled(name: &str, reason: &str) -> ServarrApp {
    let mut app = app(name);
    app.spec.download_loop_detection = None;
    app.status = Some(servarr_crds::ServarrAppStatus {
        conditions: vec![Condition::unknown(
            condition_types::DOWNLOAD_LOOPS_OBSERVED,
            reason,
            TenantSafeMessage::new("text"),
            &Timestamp::now().to_string(),
        )],
        ..Default::default()
    });
    app
}

#[tokio::test]
async fn a_failed_cleanup_waits_before_the_next_try() {
    let server = MockServer::start().await;

    let result = run(&server, &disabled("waits", "CleanupFailed")).await;

    assert_eq!(result.conditions.len(), 1);
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn a_failed_cleanup_keeps_a_condition() {
    let server = MockServer::start().await;
    mount(&server, "GET", MAPS, 500, json!({})).await;

    let result = run(&server, &disabled("fails", "Observed")).await;

    assert_eq!(result.conditions[0].reason, "CleanupFailed");
}

#[tokio::test]
async fn cleanup_leaves_the_map_of_another_owner() {
    let server = MockServer::start().await;
    let foreign = json!([{ "metadata": { "name": "other-download-loops" } }]);
    mount_report_store(&server, "other", foreign).await;

    let result = run(&server, &disabled("other", "Observed")).await;

    assert!(result.conditions.is_empty());
    let requests = server.received_requests().await.expect("requests");
    assert!(requests.iter().all(|r| r.method.as_str() != "PATCH"));
}

/// An app with tagging turned on (#933).
fn tagging_app(name: &str, app_type: AppType) -> ServarrApp {
    let mut app = ServarrApp::new(
        name,
        ServarrAppSpec {
            app: app_type,
            api_key_secret: Some("key".into()),
            download_loop_detection: serde_json::from_value(json!({
                "enabled": true,
                "tagDetectedItems": true,
            }))
            .ok(),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some(format!("uid-{name}"));
    app
}

/// Three grabs of one item, keyed by the content field of the app.
fn history_of(field: &str, content_id: i32) -> Value {
    let records: Vec<Value> = (1..=3)
        .rev()
        .map(|i| {
            let date = Timestamp::now() - SignedDuration::from_hours(4 - i64::from(i));
            let mut record = json!({
                "id": i, "eventType": "grabbed", "date": date.to_string(),
                "downloadId": format!("d{i}"), "sourceTitle": "Show S01E01",
            });
            record[field] = json!(content_id);
            record
        })
        .collect();
    json!({ "records": records })
}

/// The body of the first PUT request the server received.
async fn put_body(server: &MockServer) -> Value {
    let requests = server.received_requests().await.expect("requests");
    let put = requests
        .iter()
        .find(|r| r.method.as_str() == "PUT")
        .expect("put");
    serde_json::from_slice(&put.body).expect("body")
}

#[tokio::test]
async fn radarr_tags_the_movie_of_a_loop() {
    let server = MockServer::start().await;
    mount(
        &server,
        "GET",
        "/api/v3/history",
        200,
        history_of("movieId", 5),
    )
    .await;
    mount_report_store(&server, "radarr", json!([])).await;
    mount(&server, "GET", "/api/v3/tag", 200, json!([])).await;
    mount(
        &server,
        "POST",
        "/api/v3/tag",
        201,
        json!({ "id": 42, "label": "looping" }),
    )
    .await;
    mount(
        &server,
        "GET",
        "/api/v3/movie/5",
        200,
        json!({ "id": 5, "tags": [1] }),
    )
    .await;
    mount(&server, "PUT", "/api/v3/movie/5", 200, json!({ "id": 5 })).await;

    let result = run(&server, &tagging_app("radarr", AppType::Radarr)).await;

    assert_eq!(result.tagging_error, None);
    assert_eq!(put_body(&server).await["tags"], json!([1, 42]));
}

#[tokio::test]
async fn sonarr_tags_each_series_once() {
    let server = MockServer::start().await;
    // Two episodes of one series, three grabs each, newest first.
    let mut records: Vec<Value> = Vec::new();
    for i in (1..=3).rev() {
        let date = Timestamp::now() - SignedDuration::from_hours(4 - i64::from(i));
        for (episode, id) in [(7, i), (8, i + 10)] {
            records.push(json!({
                "id": id, "episodeId": episode, "eventType": "grabbed",
                "date": date.to_string(), "downloadId": format!("d{id}"),
                "sourceTitle": format!("Show S01E0{episode}"),
            }));
        }
    }
    mount(
        &server,
        "GET",
        "/api/v3/history",
        200,
        json!({ "records": records }),
    )
    .await;
    mount_report_store(&server, "sonarr", json!([])).await;
    mount(
        &server,
        "GET",
        "/api/v3/tag",
        200,
        json!([{ "id": 5, "label": "looping" }]),
    )
    .await;
    mount(
        &server,
        "GET",
        "/api/v3/episode/7",
        200,
        json!({ "id": 7, "seriesId": 3 }),
    )
    .await;
    mount(
        &server,
        "GET",
        "/api/v3/episode/8",
        200,
        json!({ "id": 8, "seriesId": 3 }),
    )
    .await;
    mount(&server, "GET", "/api/v3/series/3", 200, json!({ "id": 3 })).await;
    mount(&server, "PUT", "/api/v3/series/3", 200, json!({ "id": 3 })).await;

    let result = run(&server, &tagging_app("sonarr", AppType::Sonarr)).await;

    assert_eq!(result.tagging_error, None);
    let requests = server.received_requests().await.expect("requests");
    let puts = requests
        .iter()
        .filter(|r| r.method.as_str() == "PUT")
        .count();
    assert_eq!(puts, 1);
    assert_eq!(put_body(&server).await["tags"], json!([5]));
}

#[tokio::test]
async fn lidarr_tags_the_artist_of_a_loop() {
    let server = MockServer::start().await;
    mount(
        &server,
        "GET",
        "/api/v1/history",
        200,
        history_of("albumId", 9),
    )
    .await;
    mount_report_store(&server, "lidarr", json!([])).await;
    mount(
        &server,
        "GET",
        "/api/v1/tag",
        200,
        json!([{ "id": 7, "label": "looping" }]),
    )
    .await;
    mount(
        &server,
        "GET",
        "/api/v1/album/9",
        200,
        json!({ "id": 9, "artistId": 3 }),
    )
    .await;
    mount(
        &server,
        "GET",
        "/api/v1/artist/3",
        200,
        json!({ "id": 3, "tags": [2] }),
    )
    .await;
    mount(&server, "PUT", "/api/v1/artist/3", 200, json!({ "id": 3 })).await;

    let result = run(&server, &tagging_app("lidarr", AppType::Lidarr)).await;

    assert_eq!(result.tagging_error, None);
    assert_eq!(put_body(&server).await["tags"], json!([2, 7]));
}

#[tokio::test]
async fn a_tag_failure_does_not_erase_the_detection() {
    let server = MockServer::start().await;
    mount(&server, "GET", "/api/v3/history", 200, history()).await;
    mount_report_store(&server, "tagfail", json!([])).await;
    mount(&server, "GET", "/api/v3/tag", 500, json!({})).await;

    let result = run(&server, &tagging_app("tagfail", AppType::Sonarr)).await;

    assert!(result.tagging_error.is_some());
    assert!(
        result
            .announcement
            .as_deref()
            .is_some_and(|n| n.contains("Show S01E01"))
    );
    assert_eq!(
        statuses(&result),
        [
            (condition_types::DOWNLOAD_LOOPS_OBSERVED, "True"),
            (condition_types::DOWNLOAD_LOOPS_HEALTHY, "False"),
        ]
    );
}

#[tokio::test]
async fn a_throttled_poll_keeps_the_last_verdict() {
    let server = MockServer::start().await;
    mount(&server, "GET", "/api/v3/history", 200, history()).await;
    mount_report_store(&server, "throttled", json!([])).await;
    let now = Timestamp::now();
    let mut throttled = app("throttled");
    throttled.status = Some(servarr_crds::ServarrAppStatus {
        conditions: vec![
            Condition::ok(
                condition_types::DOWNLOAD_LOOPS_OBSERVED,
                "Observed",
                TenantSafeMessage::new("The history window was read"),
                &now.to_string(),
            ),
            Condition::fail(
                condition_types::DOWNLOAD_LOOPS_HEALTHY,
                "LoopsDetected",
                TenantSafeMessage::new("1 item"),
                &now.to_string(),
            ),
        ],
        ..Default::default()
    });

    // The first poll reads the history and marks the app as read.
    let first = run_at(&server, &throttled, now).await;
    assert_eq!(
        statuses(&first),
        [
            (condition_types::DOWNLOAD_LOOPS_OBSERVED, "True"),
            (condition_types::DOWNLOAD_LOOPS_HEALTHY, "False"),
        ]
    );

    // The second poll is inside the window, so it keeps the verdict and reads nothing.
    let second = run_at(&server, &throttled, now).await;
    assert_eq!(statuses(&second), statuses(&first));
    assert_eq!(second.announcement, None);
    let requests = server.received_requests().await.expect("requests");
    let reads = requests
        .iter()
        .filter(|r| r.url.path() == "/api/v3/history")
        .count();
    assert_eq!(reads, 1);
}

#[tokio::test]
async fn tagging_without_loops_makes_no_tag_call() {
    let server = MockServer::start().await;
    // One grab is below the default minimum of three, so no item loops.
    let date = Timestamp::now().to_string();
    let records = json!([{
        "id": 1, "episodeId": 7, "eventType": "grabbed", "date": date,
        "downloadId": "d1", "sourceTitle": "Show S01E01",
    }]);
    mount(
        &server,
        "GET",
        "/api/v3/history",
        200,
        json!({ "records": records }),
    )
    .await;
    mount_report_store(&server, "quiet", json!([])).await;

    let result = run(&server, &tagging_app("quiet", AppType::Sonarr)).await;

    assert_eq!(result.tagging_error, None);
    let requests = server.received_requests().await.expect("requests");
    assert!(requests.iter().all(|r| r.url.path() != "/api/v3/tag"));
}
