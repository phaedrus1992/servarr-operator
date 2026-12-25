use proptest::prelude::*;
use serde_json::{Map, Value, json};

use super::changed;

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
