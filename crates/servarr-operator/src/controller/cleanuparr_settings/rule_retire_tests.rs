use proptest::prelude::*;
use serde_json::{Map, Value, json};

use std::collections::BTreeMap;

use servarr_crds::CleanuparrConfig;

use super::super::rule_ownership::RuleOwnership;
use super::super::rule_sync::QueueRuleState;
use super::{Inputs, RuleOp, changed, conflicts, retire};

fn value() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<i64>().prop_map(Value::from),
        "[a-z]{0,6}".prop_map(Value::from),
    ]
}

proptest! {
    #[test]
    fn the_put_body_keeps_every_field_but_the_id_and_the_nulls(
        fields in proptest::collection::btree_map("(id|enabled|[a-f]{1,3})", value(), 0..8)
    ) {
        let rule: Map<String, Value> = fields.into_iter().collect();

        let body = changed(&Value::Object(rule.clone()), [("enabled", json!(false))]);

        let body = body.as_object().expect("object");
        prop_assert!(!body.contains_key("id"));
        prop_assert!(body.values().all(|v| !v.is_null()));
        prop_assert_eq!(&body["enabled"], &json!(false));
        for (key, value) in &rule {
            if key != "id" && key != "enabled" && !value.is_null() {
                prop_assert_eq!(&body[key], value);
            }
        }
    }
}

fn spec(names: &[String]) -> CleanuparrConfig {
    let rules: Vec<Value> = names.iter().map(|n| json!({"name": n})).collect();
    serde_json::from_value(json!({"queueCleaner": {"stallRules": rules, "slowRules": []}}))
        .expect("config")
}

/// The turn-off ids and the conflicts for a stall list, a record, and a spec.
fn planned(
    listed: &[(String, String)],
    owned: &[String],
    names: &[String],
) -> (Vec<String>, usize) {
    let mut record = RuleOwnership::default();
    owned.iter().for_each(|id| record.claim_id("stall", id));
    let rules: Vec<Value> = listed
        .iter()
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect();
    let queue = QueueRuleState {
        stall: json!(rules),
        slow: json!([]),
        arr: BTreeMap::new(),
    };
    let cfg = spec(names);
    let ids = BTreeMap::new();
    let download = json!({});
    let inputs = Inputs {
        cfg: &cfg,
        ids: &ids,
        queue: Some(&queue),
        seeding: None,
        download: &download,
    };
    let turned_off = retire(&inputs, &record)
        .into_iter()
        .filter_map(|w| match w.op {
            RuleOp::Queue { id, .. } => id,
            _ => None,
        })
        .collect();
    (turned_off, conflicts(&inputs, &record).len())
}

proptest! {
    #[test]
    fn only_an_owned_rule_that_left_the_spec_is_turned_off(
        listed in proptest::collection::vec(("[0-9]", "[aAb ]{1,3}"), 0..6),
        owned in proptest::collection::vec("[0-9]", 0..4),
        names in proptest::collection::vec("[aAb]{1,2}", 0..3),
    ) {
        let (turned_off, _) = planned(&listed, &owned, &names);

        for id in turned_off {
            prop_assert!(owned.contains(&id));
            let held = listed.iter().filter(|(listed, _)| *listed == id).all(|(_, name)| {
                names.iter().any(|n| n.eq_ignore_ascii_case(name.trim()))
            });
            prop_assert!(!held);
        }
    }

    #[test]
    fn a_user_rule_with_a_spec_name_is_a_conflict_until_it_is_owned(
        name in "[a-c]{1,3}",
        pad in "[ ]{0,2}",
    ) {
        let listed = vec![("1".to_owned(), format!("{pad}{}", name.to_uppercase()))];
        let names = vec![name];

        prop_assert_eq!(planned(&listed, &[], &names).1, 1);
        prop_assert_eq!(planned(&listed, &["1".to_owned()], &names).1, 0);
    }
}
