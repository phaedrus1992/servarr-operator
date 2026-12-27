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

proptest::proptest! {
    #[test]
    fn settle_is_idempotent_and_keeps_only_listed_ids(
        claimed in proptest::collection::vec("[aAbB ]{1,3}", 0..4),
        owned in proptest::collection::vec("[0-5]", 0..4),
        listed in proptest::collection::vec(("[0-5]", "[aAbB]{1,2}"), 0..6),
    ) {
        let mut record = RuleOwnership::default();
        claimed.iter().for_each(|name| record.claim_name("stall", name));
        owned.iter().for_each(|id| record.claim_id("stall", id));
        let rules: Vec<_> = listed.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();

        record.settle("stall", &json!(rules));
        let once = record.clone();
        record.settle("stall", &json!(rules));

        proptest::prop_assert_eq!(&record, &once);
        for id in ids(&record, "stall") {
            proptest::prop_assert!(listed.iter().any(|(listed, _)| listed == &id));
        }
    }
}

proptest::proptest! {
    #[test]
    fn the_record_reads_back_as_it_was_written(
        claimed in proptest::collection::vec(("(stall|slow|seeding/a)", "\\PC{0,8}"), 0..5),
        owned in proptest::collection::vec(("(stall|deadTorrent|unlinked)", "[0-5]"), 0..5),
    ) {
        let mut record = RuleOwnership::default();
        claimed.iter().for_each(|(list, name)| record.claim_name(list, name));
        owned.iter().for_each(|(list, id)| record.claim_id(list, id));

        let text = serde_json::to_string(&record).expect("write");
        let read: RuleOwnership = serde_json::from_str(&text).expect("read");

        proptest::prop_assert_eq!(read, record);
    }
}

#[test]
fn the_watch_of_owned_config_maps_leaves_out_the_record() {
    let selector = super::owned_config_map_watch().label_selector;

    assert_eq!(selector.as_deref(), Some("!servarr.dev/rule-record"));
}

proptest::proptest! {
    #[test]
    fn a_folded_name_ignores_case_and_outer_spaces(name in "[a-zA-Z0-9 _-]{0,12}", pad in "[ ]{0,3}") {
        let folded = super::fold(&name);

        proptest::prop_assert_eq!(&super::fold(&folded), &folded);
        proptest::prop_assert_eq!(super::fold(&format!("{pad}{}{pad}", name.to_uppercase())), folded);
    }
}

#[test]
fn a_pending_name_does_not_change_the_form_that_the_status_holds() {
    let mut record = RuleOwnership::default();
    record.claim_id("stall", "a");
    let before = record.settled();
    record.claim_name("stall", "new rule");
    record.claim_name("slow", "other");
    assert_eq!(record.settled(), before);
}

proptest::proptest! {
    #[test]
    fn a_settled_record_holds_no_pending_name_and_settles_to_itself(
        claims in proptest::collection::vec(("[a-c]", "[a-z]{1,4}", proptest::bool::ANY), 0..12),
    ) {
        let mut record = RuleOwnership::default();
        for (list, value, pending) in claims {
            if pending {
                record.claim_name(&list, &value);
            } else {
                record.claim_id(&list, &value);
            }
        }
        let settled = record.settled();
        proptest::prop_assert_eq!(settled.settled(), settled.clone());
        let text = serde_json::to_string(&settled).expect("JSON");
        proptest::prop_assert!(!text.contains("\"pending\":[\""), "{}", text);
    }
}
