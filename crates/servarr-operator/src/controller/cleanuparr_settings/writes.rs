//! The Cleanuparr writes of one reconcile: the explicit disables, and the report of each send.

use serde_json::Value;
use servarr_api::{CleanuparrClient, ConfigSection};
use servarr_crds::{CleanuparrConfig, CleanuparrOrphanedFiles};

use super::{Snapshot, Target, Write, WriteKind, plan, rule_sync};

#[derive(Default)]
pub(super) struct Report {
    done: Vec<String>,
    pub failed: Vec<String>,
    first_error: Option<String>,
}

impl Report {
    pub(super) fn describe(&self) -> String {
        let cause = self
            .first_error
            .as_ref()
            .map(|e| format!("; cause: {e}"))
            .unwrap_or_default();
        format!(
            "written: [{}]; failed: [{}]{}",
            self.done.join(", "),
            self.failed.join(", "),
            cause
        )
    }
}

pub(super) async fn run_writes(api: &CleanuparrClient, writes: Vec<Write>, report: &mut Report) {
    for write in writes {
        let result = match &write.kind {
            WriteKind::Section(section, doc) => api.write_section(*section, doc).await,
            WriteKind::Orphaned(id, doc) => api.write_orphaned_files(id, doc).await,
            WriteKind::Rule(op) => rule_sync::send(api, op).await,
        };
        match result {
            Ok(()) => {
                tracing::info!(section = %write.name, "Cleanuparr accepted a settings write");
                report.done.push(write.name);
            }
            Err(e) => {
                let summary = e.log_summary();
                tracing::warn!(section = %write.name, error = %summary,
                    "Cleanuparr rejected a settings write");
                if report.first_error.is_none() {
                    report.first_error = Some(summary);
                }
                report.failed.push(write.name);
            }
        }
    }
}

pub(super) fn disable_writes(
    cfg: &CleanuparrConfig,
    snap: &Snapshot,
    targets: &[Target<'_>],
) -> Vec<Write> {
    let mut writes = Vec::new();
    let sections = [
        (
            cfg.queue_cleaner_enabled,
            "queueCleaner",
            ConfigSection::QueueCleaner,
            &snap.queue,
        ),
        (
            cfg.download_cleaner_enabled,
            "downloadCleaner",
            ConfigSection::DownloadCleaner,
            &snap.download,
        ),
        (
            cfg.content_blocker_enabled,
            "contentBlocker",
            ConfigSection::MalwareBlocker,
            &snap.malware,
        ),
    ];
    for (wanted, name, section, doc) in sections {
        if !wanted && let Some(off) = plan::with_enabled(doc, false) {
            writes.push(section_write(name, section, off));
        }
    }
    if !cfg.orphaned_files_enabled {
        for target in targets {
            let (Some(id), Some(existing)) = (&target.client_id, &target.existing) else {
                continue;
            };
            if let Some(off) = plan::with_enabled(existing, false) {
                writes.push(orphaned_write(target.entry, id, off));
            }
        }
    }
    writes
}

pub(super) fn section_write(name: &str, section: ConfigSection, doc: Value) -> Write {
    Write {
        name: name.to_owned(),
        kind: WriteKind::Section(section, doc),
    }
}

pub(super) fn orphaned_write(entry: &CleanuparrOrphanedFiles, id: &str, doc: Value) -> Write {
    Write {
        name: format!("orphanedFiles/{}", entry.transmission_ref),
        kind: WriteKind::Orphaned(id.to_owned(), doc),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_names_the_written_the_failed_and_the_first_cause() {
        let report = Report {
            done: vec!["a".into()],
            failed: vec!["b".into()],
            first_error: Some("HTTP 400".into()),
        };

        assert_eq!(
            report.describe(),
            "written: [a]; failed: [b]; cause: HTTP 400"
        );
    }
}
