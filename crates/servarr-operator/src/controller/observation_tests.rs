use super::*;
use serde_json::{Value, json};
use servarr_api::AppKind;
use servarr_crds::{ApiHealthCheckSpec, ServarrAppSpec};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn entry(kind: &str, source: &str) -> HealthCheckResult {
    serde_json::from_value(json!({
        "source": source,
        "type": kind,
        "message": "/secret/path apikey=abc",
    }))
    .expect("entry")
}

/// An app with a unique name, so that tests do not share metric series.
fn app(name: &str, app_type: AppType) -> ServarrApp {
    let mut app = ServarrApp::new(
        name,
        ServarrAppSpec {
            app: app_type,
            api_health_check: Some(ApiHealthCheckSpec {
                enabled: true,
                interval_seconds: None,
                auto_remove_orphaned_torrents: false,
            }),
            api_key_secret: Some("key".into()),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app
}

#[test]
fn an_error_entry_makes_the_app_unhealthy_and_hides_its_message() {
    let report = vec![
        entry("error", "IndexerStatusCheck"),
        entry("warning", "UpdateCheck"),
        entry("notice", "Other"),
        entry("error", "bad source /etc/passwd"),
    ];

    let (condition, warnings) = judge_health(Ok(report), false, "now");

    let condition = condition.expect("condition");
    assert_eq!(condition.status, "False");
    assert_eq!(
        condition.message,
        "2 health error(s) from: IndexerStatusCheck, other. See the app UI for details."
    );
    assert_eq!(warnings, Some(1));
}

#[test]
fn warnings_alone_leave_the_probe_result_in_place() {
    let report = vec![entry("warning", "UpdateCheck")];
    let (condition, warnings) = judge_health(Ok(report), false, "now");
    assert!(condition.is_none());
    assert_eq!(warnings, Some(1));
}

#[test]
fn an_unreadable_report_is_unknown_unless_the_probe_already_failed() {
    let (condition, warnings) = judge_health(Err("timeout".into()), false, "now");
    assert_eq!(condition.expect("condition").status, "Unknown");
    assert_eq!(warnings, None);
    let (condition, _) = judge_health(Err("timeout".into()), true, "now");
    assert!(condition.is_none());
}

async fn mount(server: &MockServer, route: &str, status: u16, body: Value) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

fn queue_gauge(name: &str, state: &str, status: &str) -> i64 {
    QUEUE_ITEMS
        .with_label_values(&["media", name, "sonarr", state, status])
        .get()
}

#[tokio::test]
async fn observes_health_and_queue_and_publishes_the_counts() {
    let server = MockServer::start().await;
    mount(&server, "/api/v3/health", 200, json!([])).await;
    mount(
        &server,
        "/api/v3/queue",
        200,
        json!({ "totalRecords": 1, "records": [
            { "id": 1, "status": "completed", "trackedDownloadState": "importBlocked" },
        ]}),
    )
    .await;
    let api = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");
    let sonarr = app("observed", AppType::Sonarr);

    let observation = observe_arr(&sonarr, &api, None, "now").await;

    assert!(observation.health.is_none());
    assert_eq!(observation.warnings, Some(0));
    assert_eq!(observation.queue.expect("queue").status, "True");
    assert_eq!(queue_gauge("observed", "importBlocked", "completed"), 1);
    assert_eq!(queue_gauge("observed", "downloading", "queued"), 0);
}

#[tokio::test]
async fn a_failed_queue_read_keeps_the_last_counts() {
    let server = MockServer::start().await;
    mount(&server, "/api/v3/health", 200, json!([])).await;
    mount(&server, "/api/v3/queue", 500, json!({})).await;
    let api = ServarrClient::new(&server.uri(), "key", AppKind::Sonarr).expect("client");
    let sonarr = app("stale", AppType::Sonarr);
    Series::of(&sonarr).publish_queue(&QueueCounts::from([(("imported", "completed"), 4)]));

    let observation = observe_arr(&sonarr, &api, None, "now").await;

    assert_eq!(observation.queue.expect("queue").status, "Unknown");
    assert_eq!(queue_gauge("stale", "imported", "completed"), 4);
    let success = API_OBSERVATION_SUCCESS.with_label_values(&["media", "stale", QUEUE]);
    assert_eq!(success.get(), 0);
    remove_series(&sonarr);
    assert_eq!(queue_gauge("stale", "imported", "completed"), 0);
}

#[tokio::test]
async fn an_arr_app_without_an_api_key_is_unknown() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let mut sonarr = app("nokey", AppType::Sonarr);
    sonarr.spec.api_key_secret = None;

    let observation = observe_app(&client, &sonarr, None, None, None, "now").await;

    assert_eq!(observation.health.expect("health").reason, "MissingApiKey");
}

#[tokio::test]
async fn an_app_with_the_health_check_off_is_not_observed() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let mut sonarr = app("off", AppType::Sonarr);
    sonarr.spec.api_health_check = None;

    let observation = observe_app(&client, &sonarr, None, None, None, "now").await;

    assert!(observation.health.is_none() && observation.queue.is_none());
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn a_failed_transmission_client_marks_the_torrent_counts_old() {
    let transmission = app("noclient", AppType::Transmission);
    let access: Result<TransmissionAccess, String> = Err("no client".into());

    observe_transmission(&transmission, Some(&access)).await;

    let success = API_OBSERVATION_SUCCESS.with_label_values(&["media", "noclient", TORRENTS]);
    assert_eq!(success.get(), 0);
}

#[tokio::test]
async fn an_unreadable_key_leaves_the_queue_unknown() {
    let server = MockServer::start().await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let sonarr = app("nosecret", AppType::Sonarr);

    let observation = observe_app(&client, &sonarr, Some(&server.uri()), None, None, "now").await;

    assert_eq!(
        observation.queue.expect("queue").reason,
        "ClientUnavailable"
    );
}

#[test]
fn the_source_list_is_capped_and_refuses_key_shaped_names() {
    let mut report: Vec<HealthCheckResult> = (b'A'..=b'P')
        .map(|letter| {
            entry(
                "error",
                &format!("{}Check", char::from(letter).to_string().repeat(50)),
            )
        })
        .collect();
    report.push(entry("error", "0123456789abcdef0123456789abCheck"));

    let (condition, _) = judge_health(Ok(report), false, "now");

    let message = condition.expect("condition").message;
    assert!(message.contains("more"), "{message}");
    assert!(message.len() <= 1024, "{}", message.len());
    assert_eq!(source_name("0123456789abcdefCheck"), "other");
}

#[test]
fn a_type_change_drops_the_series_of_the_old_type() {
    let changed = app("retyped", AppType::Radarr);
    let old = app("retyped", AppType::Sonarr);
    Series::of(&old).publish_queue(&QueueCounts::from([(("imported", "completed"), 3)]));

    remove_foreign_series(&changed);

    assert_eq!(queue_gauge("retyped", "imported", "completed"), 0);
}
