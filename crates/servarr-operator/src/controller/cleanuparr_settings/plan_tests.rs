use super::*;
use serde_json::json;

const URL: &str =
    "https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist";

fn entry(scan: &[&str], quarantine: &str) -> CleanuparrOrphanedFiles {
    CleanuparrOrphanedFiles {
        transmission_ref: "tx".into(),
        scan_directories: scan.iter().map(ToString::to_string).collect(),
        orphaned_directory: quarantine.into(),
        exclude_patterns: vec!["*.part".into()],
        min_file_age_hours: 48,
        purge_after_hours: None,
    }
}

#[test]
fn with_enabled_changes_only_the_flag_and_keeps_unknown_fields() {
    let doc = json!({"enabled": false, "cronExpression": "0 0 * * * ?", "extra": {"a": [1]}});
    let on = with_enabled(&doc, true).expect("changed");
    assert_eq!(
        on,
        json!({"enabled": true, "cronExpression": "0 0 * * * ?", "extra": {"a": [1]}})
    );
    assert!(
        with_enabled(&on, true).is_none(),
        "no write when it matches"
    );
    assert!(is_enabled(&on));
    assert!(!is_enabled(&doc));
}

#[test]
fn with_enabled_adds_a_missing_flag_and_ignores_a_non_object() {
    assert_eq!(
        with_enabled(&json!({}), false),
        Some(json!({"enabled": false}))
    );
    assert!(with_enabled(&json!([1]), true).is_none());
}

#[test]
fn the_blocklist_is_set_for_sonarr_and_radarr_only() {
    let doc = json!({
        "enabled": false,
        "sonarr": {"enabled": false, "blocklistType": "Whitelist", "blocklistPath": "x"},
        "lidarr": {"enabled": false, "blocklistType": "Whitelist", "blocklistPath": "keep"},
        "ignoredDownloads": ["a"]
    });
    let out = with_blocklist(&doc, URL).expect("changed");
    for kind in ["sonarr", "radarr"] {
        assert_eq!(out[kind]["enabled"], true, "{kind}");
        assert_eq!(out[kind]["blocklistType"], "Blacklist", "{kind}");
        assert_eq!(out[kind]["blocklistPath"], URL, "{kind}");
    }
    assert_eq!(out["lidarr"], doc["lidarr"]);
    assert_eq!(out["ignoredDownloads"], json!(["a"]));
    assert_eq!(out["enabled"], false, "the global flag is a later step");
    assert!(with_blocklist(&out, URL).is_none());
}

#[test]
fn a_numeric_blocklist_type_stays_numeric() {
    let doc = json!({"sonarr": {"blocklistType": 1}, "radarr": {"blocklistType": 0}});
    let out = with_blocklist(&doc, URL).expect("changed");
    assert_eq!(out["sonarr"]["blocklistType"], 0);
    assert_eq!(out["radarr"]["blocklistType"], 0);
}

#[test]
fn a_bad_shape_for_an_arr_entry_is_replaced() {
    let out = with_blocklist(&json!({"sonarr": null, "radarr": 3}), URL).expect("changed");
    assert!(has_blocklist(&out, URL));
}

#[test]
fn an_other_url_is_not_a_match() {
    let out = with_blocklist(&json!({}), URL).expect("changed");
    assert!(!has_blocklist(&out, "https://example.com/other"));
}

fn client_doc() -> Value {
    json!({"enabled": true, "clients": [
        {"downloadClientId": "id-1", "orphanedFilesConfig": {"enabled": false, "scanDirectories": ["/downloads/a"], "orphanedDirectory": "/downloads/.q"}},
        {"downloadClientId": "id-2", "orphanedFilesConfig": null},
        {"downloadClientId": "id-3"}
    ]})
}

#[test]
fn existing_orphaned_finds_only_a_real_object() {
    let doc = client_doc();
    assert!(existing_orphaned(&doc, "id-1").is_some());
    assert!(existing_orphaned(&doc, "id-2").is_none());
    assert!(existing_orphaned(&doc, "id-3").is_none());
    assert!(existing_orphaned(&doc, "other").is_none());
    assert!(existing_orphaned(&json!({}), "id-1").is_none());
}

#[test]
fn the_spec_sets_every_field_of_the_document() {
    let doc = orphaned_doc(
        None,
        &entry(&["/downloads/complete"], "/downloads/.q"),
        true,
    )
    .expect("doc");
    assert_eq!(
        doc,
        json!({
            "enabled": true,
            "scanDirectories": ["/downloads/complete"],
            "orphanedDirectory": "/downloads/.q",
            "excludePatterns": ["*.part"],
            "minFileAgeHours": 48,
            "purgeAfterHours": null
        })
    );
}

#[test]
fn missing_paths_are_a_distinct_error_and_never_default() {
    assert_eq!(
        orphaned_doc(None, &entry(&[], ""), true),
        Err(OrphanedError::PathsMissing)
    );
    assert_eq!(
        orphaned_doc(None, &entry(&["/downloads"], ""), true),
        Err(OrphanedError::PathsMissing)
    );
    assert_eq!(
        orphaned_doc(None, &entry(&[], "/q"), true),
        Err(OrphanedError::PathsMissing)
    );
}

#[test]
fn paths_left_out_of_the_spec_are_adopted_and_checked() {
    let doc = client_doc();
    let existing = existing_orphaned(&doc, "id-1");
    let out = orphaned_doc(existing, &entry(&[], ""), false).expect("adopted");
    assert_eq!(out["scanDirectories"], json!(["/downloads/a"]));
    assert_eq!(out["orphanedDirectory"], "/downloads/.q");
    assert_eq!(out["enabled"], false);
    assert_eq!(
        out["minFileAgeHours"], 48,
        "other fields come from the spec"
    );
}

#[test]
fn spec_paths_win_over_existing_paths() {
    let doc = client_doc();
    let out = orphaned_doc(
        existing_orphaned(&doc, "id-1"),
        &entry(&["/downloads/b"], "/downloads/.z"),
        true,
    )
    .expect("doc");
    assert_eq!(out["scanDirectories"], json!(["/downloads/b"]));
    assert_eq!(out["orphanedDirectory"], "/downloads/.z");
}

#[test]
fn an_adopted_path_that_breaks_a_rule_is_invalid() {
    let existing = json!({"scanDirectories": ["/downloads"], "orphanedDirectory": "/downloads/q"});
    match orphaned_doc(Some(&existing), &entry(&[], ""), true) {
        Err(OrphanedError::Invalid(problems)) => assert_eq!(problems.len(), 1),
        other => panic!("expected Invalid, got {other:?}"),
    }
}
