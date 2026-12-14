use super::*;
use serde_json::{Value, json};
use servarr_api::AppKind;
use servarr_crds::ServarrAppSpec;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MAPS: &str = "/api/v1/namespaces/media/configmaps";

fn app(name: &str) -> ServarrApp {
    let mut app = ServarrApp::new(
        name,
        ServarrAppSpec {
            app: AppType::Sonarr,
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
    let records: Vec<Value> = (1..=3)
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
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let api = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");
    check_download_loops(&client, app, Some(&api), Timestamp::now()).await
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
    assert_eq!(result.new_titles, ["Show S01E01"]);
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

    assert!(result.new_titles.is_empty());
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
