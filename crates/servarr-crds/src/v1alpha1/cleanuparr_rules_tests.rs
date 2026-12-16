use super::*;
use proptest::prelude::*;
use serde_json::json;

fn queue(value: serde_json::Value) -> CleanuparrQueueCleaner {
    serde_json::from_value(value).expect("queue cleaner")
}

fn download(value: serde_json::Value) -> CleanuparrDownloadCleaner {
    serde_json::from_value(value).expect("download cleaner")
}

fn problems(q: &CleanuparrQueueCleaner) -> Vec<String> {
    q.validate("q")
}

#[test]
fn an_empty_queue_cleaner_has_the_documented_defaults() {
    let q = queue(json!({}));
    assert_eq!(q.failed_import.max_strikes, 12);
    assert_eq!(q.failed_import.pattern_mode, CleanuparrPatternMode::Exclude);
    assert!(q.failed_import.patterns.is_empty());
    assert!(q.failed_import.ignore_private);
    assert!(!q.failed_import.delete_private);
    assert!(q.failed_import.skip_if_not_found_in_client);
    assert_eq!(q.downloading_metadata_max_strikes, 12);
    assert!(problems(&q).is_empty());
}

#[test]
fn default_matches_an_empty_object() {
    let from_json = serde_json::to_value(queue(json!({}))).expect("json");
    let from_default = serde_json::to_value(CleanuparrQueueCleaner::default()).expect("json");
    assert_eq!(from_json, from_default);
}

#[test]
fn unset_rule_lists_give_one_default_rule_each_and_an_empty_list_gives_none() {
    let q = queue(json!({}));
    let stall = q.stall_rules_or_default();
    assert_eq!(stall.len(), 1);
    assert_eq!(stall[0].name, DEFAULT_STALL_RULE);
    assert_eq!(stall[0].max_strikes, 24);
    assert_eq!(stall[0].privacy_type, CleanuparrPrivacy::Public);
    assert_eq!(
        (
            stall[0].min_completion_percentage,
            stall[0].max_completion_percentage
        ),
        (0, 100)
    );
    let slow = q.slow_rules_or_default();
    assert_eq!(slow.len(), 1);
    assert_eq!(slow[0].name, DEFAULT_SLOW_RULE);
    assert!((slow[0].max_time_hours - 72.0).abs() < f64::EPSILON);

    let none = queue(json!({"stallRules": [], "slowRules": []}));
    assert!(none.stall_rules_or_default().is_empty());
    assert!(none.slow_rules_or_default().is_empty());
}

#[test]
fn a_rule_with_only_a_name_takes_the_rule_defaults() {
    let q = queue(json!({"stallRules": [{"name": "mine"}]}));
    let rule = &q.stall_rules_or_default()[0];
    assert_eq!(rule.max_strikes, 24);
    assert!(rule.reset_strikes_on_progress);
    assert_eq!(rule.max_completion_percentage, 100);
    assert!(problems(&q).is_empty());
}

#[test]
fn the_failed_import_strikes_are_zero_or_at_least_three() {
    for (strikes, ok) in [(0, true), (1, false), (2, false), (3, true), (12, true)] {
        let q = queue(json!({"failedImport": {"maxStrikes": strikes}}));
        assert_eq!(problems(&q).is_empty(), ok, "{strikes}");
    }
    for (strikes, ok) in [(0, true), (2, false), (3, true)] {
        let q = queue(json!({"downloadingMetadataMaxStrikes": strikes}));
        assert_eq!(problems(&q).is_empty(), ok, "{strikes}");
    }
}

#[test]
fn include_mode_needs_a_pattern_unless_the_feature_is_off() {
    let bad = queue(json!({"failedImport": {"patternMode": "Include"}}));
    assert_eq!(problems(&bad).len(), 1);
    let good = queue(json!({"failedImport": {"patternMode": "Include", "patterns": ["blocked"]}}));
    assert!(problems(&good).is_empty());
    let off = queue(json!({"failedImport": {"maxStrikes": 0, "patternMode": "Include"}}));
    assert!(problems(&off).is_empty());
}

#[test]
fn rule_names_strikes_and_percentages_are_checked() {
    let cases = [
        json!({"stallRules": [{"name": " "}]}),
        json!({"stallRules": [{"name": "a", "maxStrikes": 2}]}),
        json!({"stallRules": [{"name": "a"}, {"name": "A"}]}),
        json!({"stallRules": [{"name": "a", "minCompletionPercentage": 101}]}),
        json!({"stallRules": [{"name": "a", "maxCompletionPercentage": 0}]}),
        json!({"stallRules": [{"name": "a", "minCompletionPercentage": 60, "maxCompletionPercentage": 50}]}),
        json!({"slowRules": [{"name": "a"}]}),
        json!({"slowRules": [{"name": "a", "maxTimeHours": -1.0}]}),
        json!({"slowRules": [{"name": "a", "minSpeed": "1\u{7}MB"}]}),
    ];
    for case in cases {
        assert_eq!(problems(&queue(case.clone())).len(), 1, "{case}");
    }
    let ok = queue(
        json!({"slowRules": [{"name": "a", "minSpeed": "100 KB"}, {"name": "b", "maxTimeHours": 5.5}]}),
    );
    assert!(problems(&ok).is_empty());
}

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
        json!({"unlinked": [{"transmissionRef": "", "categories": ["tv"]}]}),
    ];
    for case in bad {
        assert_eq!(download(case.clone()).validate("d").len(), 1, "{case}");
    }
}

#[test]
fn the_per_arr_strikes_are_minus_one_zero_or_at_least_three() {
    for (value, ok) in [
        (-1, true),
        (0, true),
        (1, false),
        (2, false),
        (3, true),
        (-2, false),
        (100, true),
    ] {
        let strikes = CleanuparrArrStrikes {
            sonarr: Some(value),
            ..Default::default()
        };
        assert_eq!(strikes.validate("a").is_empty(), ok, "{value}");
    }
    assert!(CleanuparrArrStrikes::default().validate("a").is_empty());
}

#[test]
fn the_whole_config_reports_rule_problems_with_their_path() {
    let cfg: crate::CleanuparrConfig = serde_json::from_value(json!({
        "queueCleaner": {"failedImport": {"maxStrikes": 2}},
        "downloadCleaner": {"seedingRules": [{"transmissionRef": "tx", "name": "x", "categories": []}]},
        "arrFailedImportMaxStrikes": {"radarr": 1}
    }))
    .expect("config");
    let errors = cfg.validate();
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(
        errors
            .iter()
            .any(|e| e.contains("queueCleaner.failedImport.maxStrikes"))
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("downloadCleaner.seedingRules[0]"))
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("arrFailedImportMaxStrikes.radarr"))
    );
}

proptest! {
    #[test]
    fn strikes_are_valid_exactly_when_the_rule_says(strikes in 0u16..40) {
        let q = queue(json!({"failedImport": {"maxStrikes": strikes}, "stallRules": [{"name": "a", "maxStrikes": strikes}]}));
        let failed_import_ok = strikes == 0 || strikes >= 3;
        let stall_ok = strikes >= 3;
        let count = problems(&q).len();
        prop_assert_eq!(count, usize::from(!failed_import_ok) + usize::from(!stall_ok));
    }

    #[test]
    fn completion_ranges_are_valid_exactly_when_ordered_and_in_bounds(min in 0u16..130, max in 0u16..130) {
        let q = queue(json!({"stallRules": [{"name": "a", "minCompletionPercentage": min, "maxCompletionPercentage": max}]}));
        let ok = min <= 100 && max > 0 && max <= 100 && max >= min;
        prop_assert_eq!(problems(&q).is_empty(), ok);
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
        errors.iter().any(|e| e.contains("ignoredRootDirs")),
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

fn has(errors: &[String], needle: &str) -> bool {
    errors.iter().any(|e| e.contains(needle))
}

fn named_rules(count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|i| json!({"name": format!("r{i}")}))
        .collect()
}

#[test]
fn the_rule_count_limit_is_50_for_each_kind() {
    let ok = queue(json!({"stallRules": named_rules(50), "slowRules": named_rules(50)}));
    assert!(!has(&problems(&ok), "at most"), "{:?}", problems(&ok));
    for (stall, slow) in [(51, 1), (1, 51)] {
        let q = queue(json!({"stallRules": named_rules(stall), "slowRules": named_rules(slow)}));
        assert!(has(&problems(&q), "at most"), "{stall} {slow}");
    }
}

#[test]
fn a_pattern_count_and_length_have_limits() {
    let q = |patterns: Vec<String>| {
        queue(json!({"failedImport": {"patternMode": "Include", "patterns": patterns}}))
    };
    let many = |n: usize| (0..n).map(|i| format!("p{i}")).collect::<Vec<_>>();
    assert!(problems(&q(many(50))).is_empty());
    assert!(has(&problems(&q(many(51))), "patterns holds at most"));
    assert!(problems(&q(vec!["a".repeat(100)])).is_empty());
    assert!(has(&problems(&q(vec!["a".repeat(101)])), "too long"));
    assert!(has(&problems(&q(vec![" ".into()])), "empty"));
}

#[test]
fn the_limits_of_a_rule_name_and_the_completion_percentages_are_exact() {
    let rule = |name: String, min: u16, max: u16| {
        queue(
            json!({"stallRules": [{"name": name, "minCompletionPercentage": min,
            "maxCompletionPercentage": max}]}),
        )
    };
    assert!(problems(&rule("n".repeat(100), 100, 100)).is_empty());
    assert!(has(&problems(&rule("n".repeat(101), 0, 100)), "name"));
    assert!(has(&problems(&rule("n".into(), 101, 100)), "percentages"));
    assert!(has(&problems(&rule("n".into(), 0, 101)), "percentages"));
    assert!(has(&problems(&rule("n".into(), 0, 0)), "percentages"));
    assert!(has(&problems(&rule("n".into(), 60, 50)), "percentages"));
}

#[test]
fn the_text_of_a_size_or_speed_may_hold_32_characters() {
    let slow = |speed: String| queue(json!({"slowRules": [{"name": "s", "minSpeed": speed}]}));
    assert!(problems(&slow("1".repeat(32))).is_empty());
    assert!(has(&problems(&slow("1".repeat(33))), "minSpeed"));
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
