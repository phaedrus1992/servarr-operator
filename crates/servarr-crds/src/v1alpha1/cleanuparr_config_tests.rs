use super::*;
use proptest::prelude::*;
use serde_json::json;

fn config(value: serde_json::Value) -> CleanuparrConfig {
    serde_json::from_value(value).expect("config")
}

fn entry(scan: &[&str], quarantine: &str) -> CleanuparrOrphanedFiles {
    CleanuparrOrphanedFiles {
        transmission_ref: "transmission".into(),
        scan_directories: scan.iter().map(ToString::to_string).collect(),
        orphaned_directory: quarantine.into(),
        exclude_patterns: Vec::new(),
        min_file_age_hours: 24,
        purge_after_hours: None,
    }
}

fn with_entry(entry: CleanuparrOrphanedFiles) -> CleanuparrConfig {
    CleanuparrConfig {
        orphaned_files: vec![entry],
        ..Default::default()
    }
}

#[test]
fn an_empty_object_enables_all_four_features_with_the_strict_list() {
    let cfg = config(json!({}));
    assert!(cfg.queue_cleaner_enabled);
    assert!(cfg.download_cleaner_enabled);
    assert!(cfg.orphaned_files_enabled);
    assert!(cfg.content_blocker_enabled);
    assert_eq!(cfg.blocklist_url, CLEANUPARR_BLOCKLIST_STRICT);
    assert!(cfg.orphaned_files.is_empty());
    assert!(cfg.validate().is_empty());
}

#[test]
fn default_matches_an_empty_object() {
    let from_json = serde_json::to_value(config(json!({}))).expect("json");
    let from_default = serde_json::to_value(CleanuparrConfig::default()).expect("json");
    assert_eq!(from_json, from_default);
}

#[test]
fn each_explicit_false_wins_and_leaves_the_others_on() {
    for field in [
        "queueCleanerEnabled",
        "downloadCleanerEnabled",
        "orphanedFilesEnabled",
        "contentBlockerEnabled",
    ] {
        let cfg = config(json!({ field: false }));
        let value = serde_json::to_value(&cfg).expect("json");
        for (key, flag) in value.as_object().expect("object") {
            if key.ends_with("Enabled") {
                assert_eq!(flag.as_bool(), Some(key != field), "{field} -> {key}");
            }
        }
    }
}

#[test]
fn both_cleanuparr_lists_are_accepted() {
    for url in [CLEANUPARR_BLOCKLIST_STRICT, CLEANUPARR_BLOCKLIST_PERMISSIVE] {
        let cfg = config(json!({ "blocklistUrl": url }));
        assert!(cfg.validate().is_empty(), "{url}");
    }
}

#[test]
fn any_other_url_is_rejected() {
    let strict = CLEANUPARR_BLOCKLIST_STRICT;
    let bad = [
        "http://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist"
            .to_string(),
        format!("{strict}?x=1"),
        format!("{strict}#frag"),
        format!("{strict}/"),
        format!("{strict} "),
        strict.replace(
            "raw.githubusercontent.com",
            "user@raw.githubusercontent.com",
        ),
        strict.replace("blacklist", "bl%61cklist"),
        "https://169.254.169.254/latest/meta-data".to_string(),
        "https://example.com/list".to_string(),
        String::new(),
    ];
    for url in bad {
        let errors = config(json!({ "blocklistUrl": url })).validate();
        assert_eq!(errors.len(), 1, "{url:?} -> {errors:?}");
    }
}

proptest! {
    #[test]
    fn no_other_string_is_a_valid_blocklist(url in ".{0,200}") {
        prop_assume!(url != CLEANUPARR_BLOCKLIST_STRICT && url != CLEANUPARR_BLOCKLIST_PERMISSIVE);
        let cfg = CleanuparrConfig { blocklist_url: url, ..Default::default() };
        prop_assert!(!cfg.validate().is_empty());
    }
}

#[test]
fn the_orphaned_files_defaults_keep_files_and_wait_a_day() {
    let cfg = config(json!({ "orphanedFiles": [{ "transmissionRef": "tx" }] }));
    let entry = &cfg.orphaned_files[0];
    assert_eq!(entry.min_file_age_hours, 24);
    assert_eq!(entry.purge_after_hours, None);
    assert!(entry.exclude_patterns.is_empty());
    assert!(entry.scan_directories.is_empty());
    // A missing path is reported by the controller, not rejected at admission.
    assert!(cfg.validate().is_empty());
}

#[test]
fn a_valid_entry_passes() {
    let cfg = with_entry(entry(&["/downloads/complete"], "/downloads/.orphaned"));
    assert!(cfg.validate().is_empty(), "{:?}", cfg.validate());
}

#[test]
fn relative_dotted_and_root_paths_are_rejected() {
    for dir in ["downloads", "/downloads/../etc", "/downloads/./x", "/", ""] {
        let errors = with_entry(entry(&[dir], "/quarantine")).validate();
        assert_eq!(errors.len(), 1, "{dir:?} -> {errors:?}");
    }
    let errors = with_entry(entry(&["/downloads"], "relative")).validate();
    assert_eq!(errors.len(), 1, "{errors:?}");
}

#[test]
fn the_quarantine_may_not_equal_hold_or_sit_inside_a_scan_root() {
    let cases = [
        ("/downloads", "/downloads"),
        ("/downloads", "/downloads/orphaned"),
        ("/downloads/complete", "/downloads"),
        ("/downloads", "/downloads/"),
    ];
    for (scan, quarantine) in cases {
        let errors = with_entry(entry(&[scan], quarantine)).validate();
        assert_eq!(errors.len(), 1, "{scan} / {quarantine} -> {errors:?}");
    }
    // A sibling with the same text prefix is a different directory.
    assert!(
        with_entry(entry(&["/downloads"], "/downloads-orphaned"))
            .validate()
            .is_empty()
    );
}

#[test]
fn purge_after_zero_is_rejected_and_a_positive_value_passes() {
    let mut e = entry(&["/downloads"], "/quarantine");
    e.purge_after_hours = Some(0);
    assert_eq!(with_entry(e.clone()).validate().len(), 1);
    e.purge_after_hours = Some(72);
    assert!(with_entry(e.clone()).validate().is_empty());
    e.purge_after_hours = Some(u32::MAX);
    assert_eq!(with_entry(e).validate().len(), 1);
}

#[test]
fn a_reference_may_appear_once_and_may_not_be_empty() {
    let mut cfg = with_entry(entry(&["/downloads"], "/quarantine"));
    cfg.orphaned_files.push(entry(&["/other"], "/quarantine2"));
    assert_eq!(cfg.validate().len(), 1);
    let mut blank = entry(&["/downloads"], "/quarantine");
    blank.transmission_ref = " ".into();
    assert_eq!(with_entry(blank).validate().len(), 1);
}
