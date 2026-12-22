use serde_json::{Value, json};
use servarr_crds::CleanuparrConfig;

use super::queue_document;

fn cfg(value: Value) -> CleanuparrConfig {
    serde_json::from_value(value).expect("config")
}

#[test]
fn a_fresh_queue_document_gets_the_failed_import_settings_and_keeps_other_fields() {
    let doc = json!({"enabled": false, "errored": {"maxStrikes": 5}, "failedImport": {"forceImport": true, "maxStrikes": 0}});
    let q = cfg(json!({})).queue_cleaner;
    let out = queue_document(&doc, &q).expect("changed");
    assert_eq!(out["failedImport"]["maxStrikes"], 12);
    assert_eq!(out["failedImport"]["patternMode"], "Exclude");
    assert_eq!(out["failedImport"]["ignorePrivate"], true);
    assert_eq!(out["failedImport"]["deletePrivate"], false);
    assert_eq!(out["failedImport"]["skipIfNotFoundInClient"], true);
    assert_eq!(out["failedImport"]["patterns"], json!([]));
    assert_eq!(
        out["failedImport"]["forceImport"], true,
        "unowned nested field stays"
    );
    assert_eq!(out["errored"], json!({"maxStrikes": 5}));
    assert_eq!(out["downloadingMetadataMaxStrikes"], 12);
    assert!(queue_document(&out, &q).is_none(), "idempotent");
}

#[test]
fn a_numeric_pattern_mode_stays_numeric() {
    let q = cfg(
        json!({"queueCleaner": {"failedImport": {"patternMode": "Include", "patterns": ["x"]}}}),
    )
    .queue_cleaner;
    let out = queue_document(&json!({"failedImport": {"patternMode": 0}}), &q).expect("changed");
    assert_eq!(out["failedImport"]["patternMode"], 1);
    let named =
        queue_document(&json!({"failedImport": {"patternMode": "Exclude"}}), &q).expect("changed");
    assert_eq!(named["failedImport"]["patternMode"], "Include");
}

#[test]
fn a_failed_import_that_is_not_an_object_is_replaced() {
    let q = cfg(json!({})).queue_cleaner;
    let out = queue_document(&json!({"failedImport": null}), &q).expect("changed");
    assert_eq!(out["failedImport"]["maxStrikes"], 12);
}
