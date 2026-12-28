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

const RULE_ID: &str = "5a1c0000-0000-0000-0000-000000000001";

/// A recorded seeding rule that the spec names, with the given saved clients.
fn owned_rule_with_clients(clients: Value) -> Fake {
    let mut fake = Fake::new();
    fake.clients = clients;
    *fake.seeding.lock().expect("lock") =
        json!([{"id": RULE_ID, "name": "tv", "categories": ["tv"], "deleteSourceFiles": true}]);
    fake.own(json!({format!("seeding/{CLIENT_ID}"): {"ids": [RULE_ID]}}));
    fake
}

#[tokio::test]
async fn two_clients_with_one_name_turn_off_no_rule() {
    let client = |id: &str| json!({"id": id, "name": "transmission", "typeName": "Transmission", "enabled": true});
    let fake = owned_rule_with_clients(
        json!({"clients": [client(CLIENT_ID), client("9f000000-0000-0000-0000-000000000002")]}),
    );
    let server = start(&fake).await;

    let result = run_case(&server, &seeding_cfg(&["tv"])).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert_eq!(first(&fake.seeding)["categories"], json!(["tv"]));
    assert!(!wrote(&server, "seeding-rules").await);
}

#[tokio::test]
async fn a_ref_with_no_saved_client_turns_off_no_rule() {
    let fake = owned_rule_with_clients(json!({"clients": [
        {"id": CLIENT_ID, "name": "renamed", "typeName": "Transmission", "enabled": true}]}));
    let server = start(&fake).await;

    let result = run_case(&server, &seeding_cfg(&["tv"])).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert_eq!(first(&fake.seeding)["categories"], json!(["tv"]));
    assert!(!wrote(&server, "seeding-rules").await);
}

#[tokio::test]
async fn a_user_rule_ahead_of_the_owned_rule_with_its_name_is_not_overwritten() {
    let fake = Fake::new();
    let rules = json!([
        {"id": USER_ID, "name": "tv", "categories": ["mine"], "deleteSourceFiles": false},
        {"id": RULE_ID, "name": "tv", "categories": ["old"], "deleteSourceFiles": true}
    ]);
    *fake.seeding.lock().expect("lock") = rules.clone();
    fake.own(json!({format!("seeding/{CLIENT_ID}"): {"ids": [RULE_ID]}}));
    let server = start(&fake).await;

    let result = run_case(&server, &seeding_cfg(&["tv"])).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert_eq!(*fake.seeding.lock().expect("lock"), rules);
}

#[tokio::test]
async fn an_unreadable_rule_record_does_not_stop_an_explicit_disable() {
    let fake = Fake::new();
    fake.download.lock().expect("lock")["enabled"] = json!(true);
    fake.own(json!({}));
    fake.rule_map.lock().expect("lock")["data"]["ownership"] = json!("not json");
    let server = start(&fake).await;
    let cfg = CleanuparrConfig {
        download_cleaner_enabled: false,
        ..CleanuparrConfig::default()
    };

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ReadFailed");
    let message = result.expect_err("failure").message;
    assert!(message.contains("delete the ConfigMap"), "{message}");
    assert_eq!(fake.download.lock().expect("lock")["enabled"], false);
    assert!(
        !wrote(&server, "queue-rules").await,
        "no rule without a record"
    );
}

#[tokio::test]
async fn a_dead_torrent_entry_that_already_holds_is_recorded_and_turned_off_later() {
    let fake = Fake::new();
    fake.download.lock().expect("lock")["clients"][0]["deadTorrentConfig"] = json!({
        "enabled": true, "targetCategory": "cleanuparr-dead", "useTag": false,
        "maxStrikes": 24, "categories": ["tv"]
    });
    let server = start(&fake).await;
    let cfg = only_rules(json!({"downloadCleaner": {
        "deadTorrents": [{"transmissionRef": "transmission", "categories": ["tv"]}]}}));
    run_case(&server, &cfg).await.expect("first");

    run_case(&server, &only_rules(json!({})))
        .await
        .expect("second");

    let client = fake.download.lock().expect("lock")["clients"][0].clone();
    assert_eq!(client["deadTorrentConfig"]["enabled"], false);
}

#[tokio::test]
async fn a_removed_rule_is_turned_off_while_another_ref_is_unresolved() {
    let fake = Fake::new();
    *fake.seeding.lock().expect("lock") =
        json!([{"id": RULE_ID, "name": "old", "categories": ["tv"], "deleteSourceFiles": true}]);
    fake.own(json!({format!("seeding/{CLIENT_ID}"): {"ids": [RULE_ID]}}));
    let server = start(&fake).await;
    let cfg = only_rules(json!({"downloadCleaner": {"seedingRules": [
        {"transmissionRef": "gone", "name": "tv", "categories": ["tv"]}]}}));

    let result = run_case(&server, &cfg).await;

    assert_eq!(reason(&result), "ConfigurationRequired");
    assert_eq!(first(&fake.seeding)["deleteSourceFiles"], false);
}

#[tokio::test]
async fn a_blocked_rule_leaves_its_cleaner_off() {
    let fake = Fake::new();
    *fake.seeding.lock().expect("lock") = json!([{"id": USER_ID, "name": "tv"}]);
    let server = start(&fake).await;

    run_case(&server, &seeding_cfg(&["tv"]))
        .await
        .expect_err("conflict");

    assert_eq!(fake.download.lock().expect("lock")["enabled"], false);
    assert_eq!(fake.queue.lock().expect("lock")["enabled"], true);
}

#[tokio::test]
async fn settings_that_the_user_turns_on_after_a_turn_off_stay_on() {
    let fake = Fake::new();
    let server = start(&fake).await;
    let cfg = only_rules(json!({"downloadCleaner": {
        "deadTorrents": [{"transmissionRef": "transmission", "categories": ["tv"]}]}}));
    let none = only_rules(json!({}));
    run_case(&server, &cfg).await.expect("first");
    run_case(&server, &none).await.expect("turn off");
    run_case(&server, &none).await.expect("release");
    fake.download.lock().expect("lock")["clients"][0]["deadTorrentConfig"]["enabled"] = json!(true);

    run_case(&server, &none).await.expect("after the user");

    let client = fake.download.lock().expect("lock")["clients"][0].clone();
    assert_eq!(client["deadTorrentConfig"]["enabled"], true);
}

#[tokio::test]
async fn a_rule_record_with_no_key_stops_the_rule_writes() {
    let fake = Fake::new();
    fake.own(json!({}));
    fake.rule_map.lock().expect("lock")["data"] = json!({});
    let server = start(&fake).await;

    let result = run_case(&server, &CleanuparrConfig::default()).await;

    assert_eq!(reason(&result), "ReadFailed");
    assert!(
        result
            .expect_err("failure")
            .message
            .contains("has no record")
    );
    assert!(!wrote(&server, "queue-rules").await);
}

async fn run_with_copy(server: &MockServer, copy: &str) -> Result<String, Failure> {
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let api = CleanuparrClient::new(&server.uri(), "key").expect("api");
    let cfg = seeding_cfg(&["tv"]);
    let mut app = app(cfg.clone());
    app.status = Some(servarr_crds::ServarrAppStatus {
        cleanuparr_rule_record: Some(copy.to_owned()),
        ..Default::default()
    });
    reconcile(&client, &app, &cfg, &api).await
}

#[tokio::test]
async fn a_deleted_record_map_is_made_again_from_the_status_copy() {
    let fake = Fake::new();
    let server = start(&fake).await;
    run_case(&server, &seeding_cfg(&["tv"]))
        .await
        .expect("first");
    let copy = fake.status_copy.lock().expect("lock").clone();
    let copy = copy.as_str().expect("the first run copies the record");
    *fake.rule_map.lock().expect("lock") = Value::Null;
    let before = puts(&server).await.len();

    run_with_copy(&server, copy).await.expect("second");

    let map = fake.rule_map.lock().expect("lock").clone();
    assert_eq!(map["data"]["ownership"], copy);
    assert_eq!(puts(&server).await.len(), before, "the rule is still owned");
}

#[tokio::test]
async fn a_status_copy_that_does_not_parse_fails_the_read() {
    let fake = Fake::new();
    let server = start(&fake).await;

    let failure = run_with_copy(&server, "not json")
        .await
        .expect_err("a broken copy");

    assert!(format!("{failure:?}").contains("ReadFailed"), "{failure:?}");
}
