//! Properties of the combined section failure.

use super::*;
use proptest::prelude::*;

proptest! {
    #[test]
    fn combine_takes_the_first_listed_reason_in_any_order(
        picks in proptest::collection::vec(0..REASON_ORDER.len(), 1..6),
    ) {
        let make = |i: &usize| failure(REASON_ORDER[*i], format!("m{i}"));
        let first = REASON_ORDER[*picks.iter().min().expect("one pick")];

        let forward = combine(picks.iter().map(make).collect());
        let backward = combine(picks.iter().rev().map(make).collect());

        prop_assert_eq!(forward.reason, first);
        prop_assert_eq!(backward.reason, first);
        for i in &picks {
            prop_assert!(forward.message.contains(&format!("m{i}")), "m{i}");
        }
    }
}

#[test]
fn a_lone_unlisted_reason_is_reported_as_itself() {
    let combined = combine(vec![failure("Unlisted", "x".to_string())]);

    assert_eq!(combined.reason, "Unlisted");
    assert_eq!(combined.message, "Unlisted: x");
}

#[test]
fn a_lone_conflict_check_failure_keeps_its_reason() {
    let combined = combine(vec![failure(
        "ConflictCheckFailed",
        "no cronjob access".to_string(),
    )]);

    assert_eq!(combined.reason, "ConflictCheckFailed");
    assert!(combined.message.contains("no cronjob access"));
}
