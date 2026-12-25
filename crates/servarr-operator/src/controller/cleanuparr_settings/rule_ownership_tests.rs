use std::collections::BTreeSet;

use serde_json::json;

use super::RuleOwnership;

fn ids(record: &RuleOwnership, list: &str) -> Vec<String> {
    record.ids(list).map(str::to_owned).collect()
}

#[test]
fn a_pending_name_gets_the_id_of_the_rule_without_regard_to_case() {
    let mut record = RuleOwnership::default();
    record.claim_name("stall", "Mine");

    record.settle(
        "stall",
        &json!([{"id": "a", "name": "MINE"}, {"id": "b", "name": "x"}]),
    );

    assert_eq!(ids(&record, "stall"), ["a"]);
}

#[test]
fn an_id_and_a_pending_name_with_no_rule_are_dropped() {
    let mut record = RuleOwnership::default();
    record.claim_id("stall", "gone");
    record.claim_name("stall", "never-made");

    record.settle("stall", &json!([]));

    assert_eq!(record, RuleOwnership::default());
}

#[test]
fn a_client_that_cleanuparr_lost_loses_its_record() {
    let mut record = RuleOwnership::default();
    record.claim_id("seeding/gone", "r");
    record.claim_id("deadTorrent", "gone");
    record.claim_id("unlinked", "kept");

    record.retain_clients(&BTreeSet::from(["kept"]));

    assert_eq!(record.seeding_clients().count(), 0);
    assert!(ids(&record, "deadTorrent").is_empty());
    assert_eq!(ids(&record, "unlinked"), ["kept"]);
}
