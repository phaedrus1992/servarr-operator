//! Tests for the `looping` tag (#933).

use super::*;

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
async fn one_failed_item_does_not_stop_the_other_tags() {
    let server = MockServer::start().await;
    // Two movies, three grabs each, newest first.
    let mut records: Vec<Value> = Vec::new();
    for i in (1..=3).rev() {
        let date = Timestamp::now() - SignedDuration::from_hours(4 - i64::from(i));
        for (movie, id) in [(5, i), (6, i + 10)] {
            records.push(json!({
                "id": id, "movieId": movie, "eventType": "grabbed",
                "date": date.to_string(), "downloadId": format!("d{id}"),
                "sourceTitle": "Film",
            }));
        }
    }
    let history = json!({ "records": records });
    mount(&server, "GET", "/api/v3/history", 200, history).await;
    mount_report_store(&server, "radarr", json!([])).await;
    let tags = json!([{ "id": 42, "label": "looping" }]);
    mount(&server, "GET", "/api/v3/tag", 200, tags).await;
    mount(&server, "GET", "/api/v3/movie/5", 500, json!({})).await;
    mount(&server, "GET", "/api/v3/movie/6", 200, json!({ "id": 6 })).await;
    mount(&server, "PUT", "/api/v3/movie/6", 200, json!({ "id": 6 })).await;

    let result = run(&server, &tagging_app("radarr", AppType::Radarr)).await;

    let error = result.tagging_error.expect("movie 5 failed");
    assert!(error.contains("tag parent 5"), "{error}");
    assert_eq!(put_body(&server).await["tags"], json!([42]));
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

#[tokio::test]
async fn tagging_an_app_with_no_parent_item_is_an_error() {
    let server = MockServer::start().await;
    let api = servarr_api::ServarrClient::new(&server.uri(), "key", servarr_api::AppKind::Sonarr)
        .expect("client");

    let with_items = [AppType::Sonarr, AppType::Radarr, AppType::Lidarr];
    for app_type in AppType::ALL.iter().filter(|a| !with_items.contains(a)) {
        let error = crate::controller::download_loops::tagging::tag_looping_items(
            &api,
            app_type.clone(),
            &[],
        )
        .await
        .expect_err("no parent item");
        assert!(error.contains("has no item to tag"), "{app_type}: {error}");
    }

    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}
