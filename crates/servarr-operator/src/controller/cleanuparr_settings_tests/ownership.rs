//! Rule ownership (#979, #983): turn-off of rules that leave the spec, and same-name conflicts.

use super::*;

const USER_ID: &str = "5a1c0000-0000-0000-0000-000000000009";

async fn start(fake: &Fake) -> MockServer {
    let server = MockServer::start().await;
    fake.mount(&server).await;
    mount_cluster(&server, json!([]), &[]).await;
    server
}

fn seeding_cfg(names: &[&str]) -> CleanuparrConfig {
    let rules: Vec<Value> = names
        .iter()
        .map(|n| json!({"transmissionRef": "transmission", "name": n, "categories": ["tv"]}))
        .collect();
    only_rules(json!({"downloadCleaner": {"seedingRules": rules}}))
}

fn first(list: &super::super::fake::Shared) -> Value {
    list.lock().expect("lock")[0].clone()
}

#[tokio::test]
async fn a_queue_rule_that_leaves_the_spec_is_turned_off_once() {
    let fake = Fake::new();
    let server = start(&fake).await;
    run_case(&server, &CleanuparrConfig::default())
        .await
        .expect("first");
    let cfg = only_rules(json!({"queueCleaner": {"stallRules": [], "slowRules": []}}));

    run_case(&server, &cfg).await.expect("second");

    assert_eq!(first(&fake.stall)["enabled"], false);
    assert_eq!(first(&fake.slow)["enabled"], false);
    assert_eq!(first(&fake.stall)["maxStrikes"], 24, "other fields stay");
    let before = puts(&server).await.len();
    run_case(&server, &cfg).await.expect("third");
    assert_eq!(puts(&server).await.len(), before);
}

#[tokio::test]
async fn a_seeding_rule_that_leaves_the_spec_matches_nothing_and_returns_with_the_spec() {
    let fake = Fake::new();
    let server = start(&fake).await;
    run_case(&server, &seeding_cfg(&["tv"]))
        .await
        .expect("first");

    run_case(&server, &seeding_cfg(&[])).await.expect("second");

    let off = first(&fake.seeding);
    assert_eq!(off["categories"], json!(["servarr-operator-disabled"]));
    assert_eq!(off["deleteSourceFiles"], false);
    let before = puts(&server).await.len();
    run_case(&server, &seeding_cfg(&[])).await.expect("third");
    assert_eq!(puts(&server).await.len(), before);

    run_case(&server, &seeding_cfg(&["tv"]))
        .await
        .expect("fourth");
    let on = first(&fake.seeding);
    assert_eq!(on["categories"], json!(["tv"]));
    assert_eq!(on["deleteSourceFiles"], true);
    assert_eq!(names_of(&fake.seeding), ["tv"], "no second rule");
}

#[tokio::test]
async fn a_user_rule_with_the_same_name_is_reported_and_not_changed() {
    let fake = Fake::new();
    let user =
        json!([{"id": USER_ID, "name": "TV", "categories": ["mine"], "deleteSourceFiles": false}]);
    *fake.seeding.lock().expect("lock") = user.clone();
    let server = start(&fake).await;

    let result = run_case(&server, &seeding_cfg(&["tv"])).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    let message = result.expect_err("failure").message;
    assert!(message.contains("seedingRule/transmission/tv"), "{message}");
    assert!(message.contains("did not make"), "{message}");
    assert_eq!(*fake.seeding.lock().expect("lock"), user);
    assert!(!wrote(&server, "seeding-rules").await);
    assert!(wrote(&server, "queue-rules").await, "other rules are made");
}

#[tokio::test]
async fn a_user_rule_that_leaves_no_trace_in_the_record_is_never_turned_off() {
    let fake = Fake::new();
    let user = json!([{"id": USER_ID, "name": "mine", "enabled": true}]);
    *fake.stall.lock().expect("lock") = user.clone();
    let server = start(&fake).await;
    let cfg = only_rules(json!({"queueCleaner": {"stallRules": [], "slowRules": []}}));

    run_case(&server, &cfg).await.expect("applied");

    assert_eq!(*fake.stall.lock().expect("lock"), user);
}

#[tokio::test]
async fn a_rejected_create_leaves_no_claim_on_the_name() {
    let mut fake = Fake::new();
    fake.rule_status = 400;
    let server = start(&fake).await;
    run_case(&server, &seeding_cfg(&["tv"]))
        .await
        .expect_err("rejected");

    let map = fake.rule_map.lock().expect("lock").clone();
    let record: Value =
        serde_json::from_str(map["data"]["ownership"].as_str().expect("record")).expect("json");
    assert_eq!(record, json!({}));
}

#[tokio::test]
async fn a_claim_from_an_interrupted_run_adopts_the_rule() {
    let fake = Fake::new();
    *fake.seeding.lock().expect("lock") =
        json!([{"id": USER_ID, "name": "tv", "categories": ["old"]}]);
    fake.own(json!({format!("seeding/{CLIENT_ID}"): {"pending": ["tv"]}}));
    let server = start(&fake).await;

    run_case(&server, &seeding_cfg(&["tv"]))
        .await
        .expect("applied");

    assert_eq!(first(&fake.seeding)["categories"], json!(["tv"]));
}

#[tokio::test]
async fn dead_torrent_and_unlinked_entries_that_leave_the_spec_are_turned_off() {
    let fake = Fake::new();
    let server = start(&fake).await;
    let cfg = only_rules(json!({"downloadCleaner": {
        "deadTorrents": [{"transmissionRef": "transmission", "categories": ["tv"]}],
        "unlinked": [{"transmissionRef": "transmission", "categories": ["tv"]}]
    }}));
    run_case(&server, &cfg).await.expect("first");

    run_case(&server, &only_rules(json!({})))
        .await
        .expect("second");

    let client = fake.download.lock().expect("lock")["clients"][0].clone();
    assert_eq!(client["deadTorrentConfig"]["enabled"], false);
    assert_eq!(client["deadTorrentConfig"]["categories"], json!(["tv"]));
    assert_eq!(client["unlinkedConfig"]["enabled"], false);
    let before = puts(&server).await.len();
    run_case(&server, &only_rules(json!({})))
        .await
        .expect("third");
    assert_eq!(puts(&server).await.len(), before);
}

#[tokio::test]
async fn a_rule_record_of_another_owner_stops_the_rule_writes() {
    let fake = Fake::new();
    fake.own(json!({}));
    fake.rule_map.lock().expect("lock")["metadata"]["ownerReferences"] = json!([]);
    let server = start(&fake).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert!(!wrote(&server, "queue-rules").await);
}
