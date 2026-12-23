//! The per-section preparation of the Cleanuparr settings writes (#981).
//!
//! Each section prepares on its own, so one bad reference or one failed read
//! does not stop the writes of the other sections.

use std::path::Path;

use serde_json::Value;
use servarr_api::{CleanuparrClient, ConfigSection};
use servarr_crds::{AppDefaults, CleanuparrConfig, ServarrApp};

use super::plan::OrphanedError;
use super::queue_doc;
use super::{
    Failure, Snapshot, Target, Write, WriteKind, failure, orphaned_write, plan, rule_sync, rules,
    section_write,
};

/// The writes of one feature section, and the failures that stopped its preparation (#981).
pub(super) struct Section {
    pub config: Vec<Write>,
    pub enable: Vec<Write>,
    pub failures: Vec<Failure>,
}

impl Section {
    fn ready(config: Vec<Write>, enable: Vec<Write>) -> Self {
        Section {
            config,
            enable,
            failures: Vec::new(),
        }
    }

    fn failed(failures: Vec<Failure>) -> Self {
        Section {
            config: Vec::new(),
            enable: Vec::new(),
            failures,
        }
    }
}

/// The reason order of the combined message. The first reason that appears wins.
///
/// `ServiceUnavailable` is last: it is the operator failing to resolve the app's
/// own storage, so a more specific reason from a section wins when both appear.
/// It must still be listed, or a lone `ServiceUnavailable` failure falls through
/// to the `ReadFailed` fallback with an empty message and loses its detail.
const REASON_ORDER: [&str; 6] = [
    "ApplyFailed",
    "ConfigurationRequired",
    "ReadFailed",
    "PrerequisiteMissing",
    "CompetingCleanupOwner",
    "ServiceUnavailable",
];

/// The combined failure carries the top reason, and the message lists every
/// failure grouped by reason in [`REASON_ORDER`], so a lower-priority failure
/// is not hidden behind the top reason.
pub(super) fn combine(failures: Vec<Failure>) -> Failure {
    let reason = REASON_ORDER
        .iter()
        .find(|r| failures.iter().any(|f| f.reason == **r))
        .copied()
        .unwrap_or("ReadFailed");
    let mut parts: Vec<String> = Vec::new();
    for r in REASON_ORDER {
        let msgs: Vec<&str> = failures
            .iter()
            .filter(|f| f.reason == r)
            .map(|f| f.message.as_str())
            .collect();
        if !msgs.is_empty() {
            parts.push(format!("{}: {}", r, msgs.join(", ")));
        }
    }
    // A reason outside the order still gets reported, after the ordered ones.
    for f in &failures {
        if !REASON_ORDER.contains(&f.reason) {
            parts.push(format!("{}: {}", f.reason, f.message));
        }
    }
    Failure {
        reason,
        message: parts.join("; "),
    }
}

/// The queue cleaner section: the failed-import settings, the stall and slow rules, and the flag.
pub(super) async fn queue(
    api: &CleanuparrClient,
    cfg: &CleanuparrConfig,
    snap: &Snapshot,
) -> Section {
    let state = match rule_sync::read_queue_state(api, cfg).await {
        Ok(state) => state,
        Err(f) => return Section::failed(vec![prefix("queueCleaner", f)]),
    };
    let mut config = Vec::new();
    let mut doc = snap.queue.clone();
    if let Some(settings) = queue_doc::queue_document(&doc, &cfg.queue_cleaner) {
        doc = settings.clone();
        config.push(section_write(
            "queueCleaner settings",
            ConfigSection::QueueCleaner,
            doc.clone(),
        ));
    }
    for write in rules::plan_queue(cfg, &state) {
        config.push(Write {
            name: write.name,
            kind: WriteKind::Rule(write.op),
        });
    }
    let mut enable = Vec::new();
    if let Some(on) = plan::with_enabled(&doc, true) {
        enable.push(section_write(
            "queueCleaner",
            ConfigSection::QueueCleaner,
            on,
        ));
    }
    Section::ready(config, enable)
}

/// The content blocker section: the blocklist and the flag. It never fails on its own.
pub(super) fn content(cfg: &CleanuparrConfig, snap: &Snapshot) -> Section {
    let mut config = Vec::new();
    let mut doc = snap.malware.clone();
    if let Some(with_list) = plan::with_blocklist(&doc, &cfg.blocklist_url) {
        doc = with_list;
        config.push(section_write(
            "contentBlocker",
            ConfigSection::MalwareBlocker,
            doc.clone(),
        ));
    }
    let mut enable = Vec::new();
    if let Some(on) = plan::with_enabled(&doc, true) {
        enable.push(section_write(
            "contentBlocker",
            ConfigSection::MalwareBlocker,
            on,
        ));
    }
    Section::ready(config, enable)
}

/// The download cleaner section: the seeding rules, dead-torrent, unlinked, and the flag.
pub(super) async fn download(
    api: &CleanuparrClient,
    cfg: &CleanuparrConfig,
    ids: &std::collections::BTreeMap<String, String>,
    saved: &[servarr_api::SavedDownloadClient],
    snap: &Snapshot,
) -> Section {
    // Resolve each cleaner ref to a client id. A duplicate name or an unmatched ref
    // fails this section only (#981).
    let (matched, unmatched) = match rule_sync::match_cleaner_refs(cfg, ids, saved) {
        Ok(found) => found,
        Err(f) => return Section::failed(vec![prefix("downloadCleaner", f)]),
    };
    if !unmatched.is_empty() {
        return Section::failed(vec![failure(
            "ConfigurationRequired",
            prefix_text("downloadCleaner", unmatched.join("; ")),
        )]);
    }
    let seeding = match rule_sync::read_seeding_state(api, cfg, &matched).await {
        Ok(seeding) => seeding,
        Err(f) => return Section::failed(vec![prefix("downloadCleaner", f)]),
    };
    let mut config = Vec::new();
    for write in rules::plan_download(cfg, &matched, &seeding, &snap.download) {
        config.push(Write {
            name: write.name,
            kind: WriteKind::Rule(write.op),
        });
    }
    let mut enable = Vec::new();
    if let Some(on) = plan::with_enabled(&snap.download, true) {
        enable.push(section_write(
            "downloadCleaner",
            ConfigSection::DownloadCleaner,
            on,
        ));
    }
    Section::ready(config, enable)
}

/// The orphaned files section: one document per entry, each checked against the mounts.
pub(super) fn orphaned(app: &ServarrApp, targets: &[Target<'_>]) -> Section {
    let mounts = match data_mounts(app) {
        Ok(mounts) => mounts,
        Err(f) => return Section::failed(vec![prefix("orphanedFiles", f)]),
    };
    let mut config = Vec::new();
    let mut enable = Vec::new();
    let mut failures = Vec::new();
    for target in targets {
        let name = &target.entry.transmission_ref;
        let Some(id) = &target.client_id else {
            // A duplicate name carries its own reason, so it is not reported
            // as a missing client.
            let (reason, message) = match &target.client_failure {
                Some(f) => (f.reason, f.message.clone()),
                None => (
                    "ConfigurationRequired",
                    format!("{name}: no saved Transmission download client with this name"),
                ),
            };
            failures.push(prefix("orphanedFiles", failure(reason, message)));
            continue;
        };
        let current = target.existing.as_ref();
        let was_on = current.is_some_and(plan::is_enabled);
        let doc = match plan::orphaned_doc(current, target.entry, was_on) {
            Ok(doc) => doc,
            Err(OrphanedError::PathsMissing) => {
                failures.push(prefix(
                    "orphanedFiles",
                    failure(
                        "ConfigurationRequired",
                        format!("{name}: scanDirectories and orphanedDirectory are required"),
                    ),
                ));
                continue;
            }
            Err(OrphanedError::Invalid(problems)) => {
                failures.push(prefix(
                    "orphanedFiles",
                    failure(
                        "ConfigurationRequired",
                        format!("{name}: {}", problems.join(", ")),
                    ),
                ));
                continue;
            }
        };
        if let Some(outside) = outside_mounts(&doc, &mounts) {
            failures.push(prefix(
                "orphanedFiles",
                failure(
                    "ConfigurationRequired",
                    format!("{name}: '{outside}' is not under a downloads mount of Cleanuparr"),
                ),
            ));
            continue;
        }
        if current != Some(&doc) {
            config.push(orphaned_write(target.entry, id, doc.clone()));
        }
        if let Some(on) = plan::with_enabled(&doc, true) {
            enable.push(orphaned_write(target.entry, id, on));
        }
    }
    Section {
        config,
        enable,
        failures,
    }
}

/// Prefix a failure message with the section name, so the combined report names the section.
fn prefix(section: &str, f: Failure) -> Failure {
    Failure {
        reason: f.reason,
        message: prefix_text(section, f.message),
    }
}

fn prefix_text(section: &str, message: String) -> String {
    format!("{section}: {message}")
}

/// The mount paths of the Cleanuparr volumes that can hold downloads: every volume except
/// the config volume.
fn data_mounts(app: &ServarrApp) -> Result<Vec<String>, Failure> {
    let defaults = AppDefaults::try_for_app(&app.spec.app).map_err(|e| {
        failure(
            "ServiceUnavailable",
            format!("failed to load app defaults: {e}"),
        )
    })?;
    let persistence = defaults.resolve_persistence(app).map_err(|e| {
        failure(
            "ServiceUnavailable",
            format!("failed to resolve the volumes: {e}"),
        )
    })?;
    Ok(persistence
        .volumes
        .iter()
        .filter(|v| v.name != "config")
        .map(|v| v.mount_path.clone())
        .chain(persistence.nfs_mounts.iter().map(|m| m.mount_path.clone()))
        .collect())
}

/// The first scan or quarantine directory of the document that is outside every mount.
fn outside_mounts(doc: &Value, mounts: &[String]) -> Option<String> {
    let inside = |dir: &str| {
        let path = Path::new(dir);
        // A '..' component can escape the mount, so the path is not inside.
        if path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return false;
        }
        mounts.iter().any(|m| path.starts_with(m))
    };
    let scan = doc.get("scanDirectories")?.as_array()?;
    let quarantine = doc.get("orphanedDirectory").and_then(Value::as_str);
    scan.iter()
        .filter_map(Value::as_str)
        .chain(quarantine)
        .find(|dir| !inside(dir))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_directory_that_escapes_the_mount_is_outside() {
        // /data/../etc resolves to /etc, outside the /data mount, so the '..'
        // component must not let it pass the inside check.
        let doc = json!({ "scanDirectories": ["/data/../etc"] });
        assert_eq!(
            outside_mounts(&doc, &["/data".to_string()]).as_deref(),
            Some("/data/../etc")
        );
    }

    #[test]
    fn a_sibling_prefix_is_outside() {
        // /data2 does not start with the /data mount on component boundaries.
        let doc = json!({ "scanDirectories": ["/data2"] });
        assert_eq!(
            outside_mounts(&doc, &["/data".to_string()]).as_deref(),
            Some("/data2")
        );
    }

    #[test]
    fn a_directory_inside_the_mount_is_not_outside() {
        let doc = json!({ "scanDirectories": ["/data/downloads"] });
        assert_eq!(outside_mounts(&doc, &["/data".to_string()]), None);
    }

    #[test]
    fn a_lone_service_unavailable_keeps_its_reason_and_message() {
        // The orphaned section reports ServiceUnavailable when the app's storage
        // cannot be resolved. It must not fall through to the ReadFailed fallback
        // with an empty message (#981 review).
        let combined = combine(vec![failure(
            "ServiceUnavailable",
            "orphanedFiles: failed to resolve the volumes: mount collision",
        )]);
        assert_eq!(combined.reason, "ServiceUnavailable");
        assert!(combined.message.contains("mount collision"));
    }

    #[test]
    fn a_more_specific_reason_wins_over_service_unavailable() {
        let combined = combine(vec![
            failure("ServiceUnavailable", "failed to resolve the volumes"),
            failure("ConfigurationRequired", "downloadCleaner: unmatched ref"),
        ]);
        assert_eq!(combined.reason, "ConfigurationRequired");
        assert!(combined.message.contains("unmatched ref"));
    }

    #[test]
    fn messages_of_one_reason_are_joined() {
        let combined = combine(vec![
            failure("ReadFailed", "queueCleaner: read failed"),
            failure("ReadFailed", "downloadCleaner: read failed"),
        ]);
        assert_eq!(combined.reason, "ReadFailed");
        assert_eq!(
            combined.message,
            "ReadFailed: queueCleaner: read failed, downloadCleaner: read failed"
        );
    }

    #[test]
    fn a_lower_priority_reason_is_reported_after_the_top_reason() {
        // A ConfigurationRequired failure must not hide a ReadFailed failure
        // behind it: the message lists both, grouped by reason.
        let combined = combine(vec![
            failure("ReadFailed", "queueCleaner: read failed"),
            failure("ConfigurationRequired", "downloadCleaner: unmatched ref"),
        ]);
        assert_eq!(combined.reason, "ConfigurationRequired");
        assert_eq!(
            combined.message,
            "ConfigurationRequired: downloadCleaner: unmatched ref; ReadFailed: queueCleaner: read failed"
        );
    }
}

#[cfg(test)]
#[path = "sections_tests.rs"]
mod combine_tests;
