//! Properties of the size strings that admission accepts.

use super::*;
use crate::CleanuparrConfig;

fn problems_of(size: &str) -> Vec<String> {
    let cfg: CleanuparrConfig = serde_json::from_value(json!({
        "queueCleaner": { "slowRules": [{ "name": "slow", "maxStrikes": 3, "minSpeed": size }] }
    }))
    .expect("config");
    cfg.validate()
        .into_iter()
        .filter(|p| p.contains("minSpeed has an invalid"))
        .collect()
}

proptest! {
    #[test]
    fn a_number_with_a_known_unit_is_accepted(
        size in "[ ]{0,2}[0-9]{1,4}(\\.[0-9]{1,3})?[ ]{0,2}(KB|MB|GB|kb|Mb|gB)[ ]{0,2}",
    ) {
        prop_assert_eq!(problems_of(&size), Vec::<String>::new());
    }

    #[test]
    fn a_number_with_another_unit_is_refused(
        size in "[0-9]{1,4}[ ]{0,2}(TB|KiB|B|M B|MBs|)",
    ) {
        prop_assert_eq!(problems_of(&size).len(), 1);
    }

    #[test]
    fn a_unit_without_a_well_formed_number_is_refused(size in "(\\.5|5\\.|1\\.2\\.3|) ?MB") {
        prop_assert_eq!(problems_of(&size).len(), 1);
    }
}
