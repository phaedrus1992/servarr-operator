//! The queue cleaner document edit: the failed-import settings and the metadata strikes.

use serde_json::{Map, Value, json};
use servarr_crds::{CleanuparrPatternMode, CleanuparrQueueCleaner};

use super::rules::enum_like;

/// A copy of the queue cleaner document with the failed-import settings and the metadata strikes
/// of the spec. `None` when the document holds them.
pub(super) fn queue_document(doc: &Value, queue: &CleanuparrQueueCleaner) -> Option<Value> {
    let mut copy = doc.clone();
    let root = copy.as_object_mut()?;
    let failed = root
        .entry("failedImport")
        .or_insert_with(|| Value::Object(Map::new()));
    if !failed.is_object() {
        *failed = Value::Object(Map::new());
    }
    let fields = failed.as_object_mut()?;
    let spec = &queue.failed_import;
    let mode = match spec.pattern_mode {
        CleanuparrPatternMode::Exclude => "Exclude",
        CleanuparrPatternMode::Include => "Include",
    };
    let mode = enum_like(fields.get("patternMode"), &["Exclude", "Include"], mode);
    fields.insert("maxStrikes".into(), json!(spec.max_strikes));
    fields.insert("patternMode".into(), mode);
    fields.insert("patterns".into(), json!(spec.patterns));
    fields.insert("ignorePrivate".into(), json!(spec.ignore_private));
    fields.insert("deletePrivate".into(), json!(spec.delete_private));
    fields.insert(
        "skipIfNotFoundInClient".into(),
        json!(spec.skip_if_not_found_in_client),
    );
    root.insert(
        "downloadingMetadataMaxStrikes".into(),
        json!(queue.downloading_metadata_max_strikes),
    );
    (copy != *doc).then_some(copy)
}

#[cfg(test)]
#[path = "queue_doc_tests.rs"]
mod tests;
