//! Download cleaner validation tests.

use super::*;
use serde_json::json;

fn seeding(extra: serde_json::Value) -> serde_json::Value {
    let mut rule = json!({"transmissionRef": "tx", "name": "tv", "categories": ["tv-sonarr"]});
    rule.as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("object").clone());
    json!({"seedingRules": [rule]})
}

#[test]
fn a_seeding_rule_takes_the_documented_defaults() {
    let d = download(seeding(json!({})));
    let rule = &d.seeding_rules[0];
    assert!((rule.max_ratio - 2.0).abs() < f64::EPSILON);
    assert!((rule.max_seed_time_hours - 168.0).abs() < f64::EPSILON);
    assert!(rule.min_seed_time_hours.abs() < f64::EPSILON);
    assert!(rule.delete_source_files);
    assert_eq!(rule.privacy_type, CleanuparrPrivacy::Public);
    assert!(d.validate("d").is_empty());
}

#[test]
fn seeding_rule_limits_are_checked() {
    let bad = [
        json!({"categories": []}),
        json!({"categories": [" "]}),
        json!({"maxRatio": -1.0, "maxSeedTimeHours": -1.0}),
        json!({"maxRatio": -2.0}),
        json!({"minSeedTimeHours": -1.0}),
        json!({"name": ""}),
        json!({"transmissionRef": ""}),
    ];
    for extra in bad {
        assert_eq!(
            download(seeding(extra.clone())).validate("d").len(),
            1,
            "{extra}"
        );
    }
    assert!(
        download(seeding(json!({"maxRatio": -1.0})))
            .validate("d")
            .is_empty()
    );
}

#[test]
fn a_seeding_rule_name_is_unique_for_a_client_only() {
    let two = |second_ref: &str| {
        download(json!({"seedingRules": [
            {"transmissionRef": "tx", "name": "tv", "categories": ["a"]},
            {"transmissionRef": second_ref, "name": "TV", "categories": ["a"]}
        ]}))
    };
    assert_eq!(two("tx").validate("d").len(), 1);
    assert!(two("other").validate("d").is_empty());
}

#[test]
fn dead_torrent_and_unlinked_rules_are_checked() {
    let ok = download(json!({
        "deadTorrents": [{"transmissionRef": "tx", "categories": ["tv"]}],
        "unlinked": [{"transmissionRef": "tx", "categories": ["tv"], "ignoredRootDirs": ["/downloads/keep"]}]
    }));
    assert!(ok.validate("d").is_empty());
    assert_eq!(ok.dead_torrents[0].target_category, "cleanuparr-dead");
    assert_eq!(ok.dead_torrents[0].max_strikes, 24);
    assert_eq!(ok.unlinked[0].target_category, "cleanuparr-unlinked");

    let bad = [
        json!({"deadTorrents": [{"transmissionRef": "tx", "categories": []}]}),
        json!({"deadTorrents": [{"transmissionRef": "tx", "categories": ["tv"], "maxStrikes": 2}]}),
        json!({"deadTorrents": [{"transmissionRef": "tx", "categories": ["tv"], "maxStrikes": 0}]}),
        json!({"deadTorrents": [{"transmissionRef": "tx", "categories": ["TV"], "targetCategory": "tv"}]}),
        json!({"deadTorrents": [{"transmissionRef": "tx", "categories": ["a"]}, {"transmissionRef": "tx", "categories": ["b"]}]}),
        json!({"unlinked": [{"transmissionRef": "tx", "categories": ["tv"], "ignoredRootDirs": ["relative"]}]}),
        json!({"unlinked": [{"transmissionRef": "tx", "categories": ["tv"], "ignoredRootDirs": ["/a/../b"]}]}),
        json!({"unlinked": [{"transmissionRef": "tx", "categories": ["tv"], "ignoredRootDirs": ["/a/./b"]}]}),
        json!({"unlinked": [{"transmissionRef": "tx", "categories": ["tv"], "ignoredRootDirs": ["/"]}]}),
        json!({"unlinked": [{"transmissionRef": "tx", "categories": ["tv"], "ignoredRootDirs": ["/a//b"]}]}),
        json!({"unlinked": [{"transmissionRef": "", "categories": ["tv"]}]}),
    ];
    for case in bad {
        assert_eq!(download(case.clone()).validate("d").len(), 1, "{case}");
    }
}

#[test]
fn an_empty_target_category_of_a_dead_or_unlinked_entry_is_refused() {
    let d = download(json!({
        "deadTorrents": [{"transmissionRef": "t", "categories": ["a"], "targetCategory": ""}],
        "unlinked": [{"transmissionRef": "t", "categories": ["a"], "targetCategory": " "}]
    }));
    let errors = d.validate("d");
    assert!(
        errors
            .iter()
            .any(|e| e.contains("deadTorrents[0].targetCategory")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("unlinked[0].targetCategory")),
        "{errors:?}"
    );
}

#[test]
fn a_seeding_rule_with_a_minimum_above_its_maximum_is_refused() {
    let d = download(json!({"seedingRules": [{
        "transmissionRef": "t", "name": "n", "categories": ["a"],
        "minSeedTimeHours": 10, "maxSeedTimeHours": 5}]}));
    assert!(
        d.validate("d")
            .iter()
            .any(|e| e.contains("minSeedTimeHours"))
    );
}

#[test]
fn control_characters_in_names_and_categories_are_refused() {
    let d = download(json!({
        "seedingRules": [{"transmissionRef": "t", "name": "a\nb", "categories": ["c\u{1b}"]}],
        "unlinked": [{"transmissionRef": "t\n", "categories": ["a"], "ignoredRootDirs": ["/a\nb"]}]
    }));
    let errors = d.validate("d");
    assert!(
        errors.iter().any(|e| e.contains("seedingRules[0].name")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("seedingRules[0].categories")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("unlinked[0].transmissionRef")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("ignoredRootDirs") && e.contains("control character")),
        "{errors:?}"
    );
}

#[test]
fn too_many_ignored_root_dirs_are_refused() {
    let dirs: Vec<String> = (0..200).map(|i| format!("/d{i}")).collect();
    let d = download(json!({"unlinked": [{
        "transmissionRef": "t", "categories": ["a"], "ignoredRootDirs": dirs}]}));
    assert!(
        d.validate("d")
            .iter()
            .any(|e| e.contains("ignoredRootDirs holds at most"))
    );
}

#[test]
fn the_limits_of_categories_and_targets_are_exact() {
    let dead = |categories: Vec<String>, target: String| {
        download(
            json!({"deadTorrents": [{"transmissionRef": "t", "categories": categories,
            "targetCategory": target}]}),
        )
    };
    let cats = |n: usize| (0..n).map(|i| format!("c{i}")).collect::<Vec<_>>();
    assert!(dead(cats(50), "x".into()).validate("d").is_empty());
    assert!(has(
        &dead(cats(51), "x".into()).validate("d"),
        "categories needs"
    ));
    assert!(
        dead(vec!["c".repeat(100)], "x".into())
            .validate("d")
            .is_empty()
    );
    assert!(has(
        &dead(vec!["c".repeat(101)], "x".into()).validate("d"),
        "category"
    ));
    assert!(dead(cats(1), "t".repeat(100)).validate("d").is_empty());
    assert!(has(
        &dead(cats(1), "t".repeat(101)).validate("d"),
        "targetCategory must hold"
    ));
}

#[test]
fn the_limits_of_a_root_dir_and_a_seeding_rule_are_exact() {
    let unlinked = |dir: String| {
        download(
            json!({"unlinked": [{"transmissionRef": "t", "categories": ["a"],
            "ignoredRootDirs": [dir]}]}),
        )
    };
    let dir = |len: usize| format!("/{}", "d".repeat(len - 1));
    assert!(unlinked(dir(4096)).validate("d").is_empty());
    assert!(has(&unlinked(dir(4097)).validate("d"), "ignoredRootDirs"));
    let dirs: Vec<String> = (0..50).map(|i| format!("/d{i}")).collect();
    let fifty = download(
        json!({"unlinked": [{"transmissionRef": "t", "categories": ["a"],
        "ignoredRootDirs": dirs}]}),
    );
    assert!(fifty.validate("d").is_empty());

    let rule = |extra: serde_json::Value| {
        let mut r = json!({"transmissionRef": "t", "name": "n", "categories": ["a"]});
        r.as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        download(json!({"seedingRules": [r]})).validate("d")
    };
    assert!(rule(json!({"name": "n".repeat(100)})).is_empty());
    assert!(has(&rule(json!({"name": "n".repeat(101)})), "name"));
    assert!(has(
        &rule(json!({"minSeedTimeHours": -1})),
        "minSeedTimeHours is 0 or more"
    ));
    assert!(rule(json!({"maxRatio": 0, "maxSeedTimeHours": -1})).is_empty());
    assert!(rule(json!({"maxRatio": -1, "maxSeedTimeHours": 0})).is_empty());
    assert!(has(
        &rule(json!({"maxRatio": -1, "maxSeedTimeHours": -1})),
        "needs maxRatio"
    ));
    assert!(rule(json!({"minSeedTimeHours": 5, "maxSeedTimeHours": 5})).is_empty());
    assert!(has(
        &rule(json!({"minSeedTimeHours": 6, "maxSeedTimeHours": 5})),
        "must not exceed"
    ));
}

#[test]
fn each_seeding_number_below_its_limit_is_refused_on_its_own() {
    for extra in [
        json!({"maxRatio": -2}),
        json!({"maxSeedTimeHours": -2}),
        json!({"minSeedTimeHours": -0.5}),
    ] {
        let mut rule = json!({"transmissionRef": "t", "name": "n", "categories": ["a"]});
        rule.as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        let errors = download(json!({"seedingRules": [rule]})).validate("d");
        assert!(has(&errors, "-1 or more"), "{extra}: {errors:?}");
    }
}

proptest::proptest! {
    #[test]
    fn a_root_dir_is_refused_only_for_a_dot_segment(
        segments in proptest::collection::vec("([a-z]{1,4}|\\.|\\.\\.|\\.[a-z]{1,3})", 1..5),
    ) {
        let dir = format!("/{}", segments.join("/"));
        let spec = download(json!({"unlinked": [{"transmissionRef": "t", "categories": ["a"],
            "ignoredRootDirs": [dir]}]}));

        let dotted = segments.iter().any(|s| s == "." || s == "..");

        proptest::prop_assert_eq!(!spec.validate("d").is_empty(), dotted);
    }
}
