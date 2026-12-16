//! Pure edits of the Cleanuparr settings documents (#792). Nothing here does I/O.

use serde_json::{Map, Value, json};
use servarr_crds::CleanuparrOrphanedFiles;

/// The *arr kinds that get the content blocklist. Lidarr needs its own test data first.
const BLOCKLIST_KINDS: [&str; 2] = ["sonarr", "radarr"];
/// The `BlocklistType` value that blocks what the list names.
const BLOCKLIST_TYPE: &str = "Blacklist";

/// Why an orphaned-files document cannot be built.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum OrphanedError {
    /// No scan directory or no quarantine directory is set, in the spec or in Cleanuparr.
    PathsMissing,
    /// The paths break a rule. Each string is one sentence.
    Invalid(Vec<String>),
}

/// The top-level `enabled` flag of a section.
pub(super) fn is_enabled(doc: &Value) -> bool {
    doc.get("enabled").and_then(Value::as_bool).unwrap_or(false)
}

/// A copy of `doc` with `enabled` set. `None` when the flag already has this value.
pub(super) fn with_enabled(doc: &Value, on: bool) -> Option<Value> {
    if doc.get("enabled").and_then(Value::as_bool) == Some(on) {
        return None;
    }
    let mut copy = doc.clone();
    copy.as_object_mut()?
        .insert("enabled".into(), Value::Bool(on));
    Some(copy)
}

/// `true` when the document holds the blocklist that the operator sets.
pub(super) fn has_blocklist(doc: &Value, url: &str) -> bool {
    BLOCKLIST_KINDS.iter().all(|kind| {
        let arr = doc.get(*kind);
        let field = |name: &str| arr.and_then(|a| a.get(name));
        field("enabled").and_then(Value::as_bool) == Some(true)
            && field("blocklistPath").and_then(Value::as_str) == Some(url)
            && field("blocklistType").is_some_and(is_blocklist_type)
    })
}

fn is_blocklist_type(value: &Value) -> bool {
    value.as_str() == Some(BLOCKLIST_TYPE) || value.as_i64() == Some(0)
}

/// A copy of `doc` with the blocklist set for Sonarr and Radarr. `None` when it is set.
pub(super) fn with_blocklist(doc: &Value, url: &str) -> Option<Value> {
    if has_blocklist(doc, url) {
        return None;
    }
    let mut copy = doc.clone();
    let root = copy.as_object_mut()?;
    for kind in BLOCKLIST_KINDS {
        let entry = root
            .entry(kind)
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let fields = entry.as_object_mut()?;
        // Cleanuparr sends an enum as a number when its writer is set to numbers.
        let type_value = match fields.get("blocklistType") {
            Some(Value::Number(_)) => json!(0),
            _ => json!(BLOCKLIST_TYPE),
        };
        fields.insert("enabled".into(), Value::Bool(true));
        fields.insert("blocklistType".into(), type_value);
        fields.insert("blocklistPath".into(), json!(url));
    }
    Some(copy)
}

/// The orphaned-files config that Cleanuparr holds for a download client, when there is one.
pub(super) fn existing_orphaned<'a>(
    download_cleaner: &'a Value,
    client_id: &str,
) -> Option<&'a Value> {
    download_cleaner
        .get("clients")?
        .as_array()?
        .iter()
        .find(|c| c.get("downloadClientId").and_then(Value::as_str) == Some(client_id))?
        .get("orphanedFilesConfig")
        .filter(|config| config.is_object())
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Build the document for the orphaned-files `PUT`.
///
/// The spec sets every field. A path that the spec leaves empty comes from the config that
/// Cleanuparr already holds. The result must pass the same rules as a spec.
pub(super) fn orphaned_doc(
    existing: Option<&Value>,
    entry: &CleanuparrOrphanedFiles,
    enabled: bool,
) -> Result<Value, OrphanedError> {
    let mut merged = entry.clone();
    if merged.scan_directories.is_empty() {
        merged.scan_directories = string_list(existing.and_then(|e| e.get("scanDirectories")));
    }
    if merged.orphaned_directory.is_empty() {
        merged.orphaned_directory = existing
            .and_then(|e| e.get("orphanedDirectory"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
    }
    if merged.scan_directories.is_empty() || merged.orphaned_directory.is_empty() {
        return Err(OrphanedError::PathsMissing);
    }
    let problems = merged.validate("orphanedFiles");
    if !problems.is_empty() {
        return Err(OrphanedError::Invalid(problems));
    }
    Ok(json!({
        "enabled": enabled,
        "scanDirectories": merged.scan_directories,
        "orphanedDirectory": merged.orphaned_directory,
        "excludePatterns": merged.exclude_patterns,
        "minFileAgeHours": merged.min_file_age_hours,
        "purgeAfterHours": merged.purge_after_hours,
    }))
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
