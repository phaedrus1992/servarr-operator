//! Management of the Cleanuparr feature settings (#792).
//!
//! Design: docs/designs/792-expose-cleanuparr-s-own-feature-toggles-in-the-crd-default-them-on.md

use kube::{Client, ResourceExt};
use serde_json::Value;
use servarr_api::{CleanuparrClient, ConfigSection, SavedDownloadClient, TenantSafeMessage};
use servarr_crds::{
    AppConfig, AppType, CleanuparrConfig, CleanuparrOrphanedFiles, Condition, ServarrApp,
    condition_types,
};
use servarr_resources::common;

use super::chrono_now;
use super::cleanuparr_bootstrap::{self, Outcome};

mod plan;
mod prerequisites;
mod queue_doc;
mod rule_sync;
mod rules;
mod sections;
mod verify;

/// The type name that Cleanuparr gives a Transmission download client.
const TRANSMISSION: &str = "Transmission";

/// The reason and the text of a step that stopped the reconcile.
#[derive(Debug)]
struct Failure {
    reason: &'static str,
    message: String,
}

fn failure(reason: &'static str, message: impl Into<String>) -> Failure {
    Failure {
        reason,
        message: message.into(),
    }
}

/// The documents of the three global sections, as Cleanuparr holds them.
struct Snapshot {
    queue: Value,
    download: Value,
    malware: Value,
}

/// One `orphanedFiles` entry with the download client that it names.
struct Target<'a> {
    entry: &'a CleanuparrOrphanedFiles,
    client_id: Option<String>,
    existing: Option<Value>,
}

/// A write to Cleanuparr, with the name that a report uses for it.
struct Write {
    name: String,
    kind: WriteKind,
}

enum WriteKind {
    Section(ConfigSection, Value),
    Orphaned(String, Value),
    Rule(rules::RuleOp),
}

/// The step of the reconcile loop. `None` when the app has no `appConfig.cleanuparr`.
pub(super) async fn check(
    client: &Client,
    app: &ServarrApp,
    bootstrap: &Outcome,
    base_url_override: Option<&str>,
) -> Option<Condition> {
    let Some(AppConfig::Cleanuparr(ref cfg)) = app.spec.app_config else {
        return None;
    };
    if app.spec.app != AppType::Cleanuparr {
        return None;
    }
    let result = if bootstrap.blocks_sync() {
        Err(failure(
            "WaitingForBootstrap",
            "The Cleanuparr account bootstrap is not finished",
        ))
    } else {
        apply(client, app, cfg, base_url_override).await
    };
    let now = chrono_now();
    Some(match result {
        Ok(summary) => Condition::ok(
            condition_types::CLEANUPARR_CONFIG_READY,
            "Applied",
            TenantSafeMessage::new(summary),
            &now,
        ),
        Err(f) => {
            tracing::warn!(app = %app.name_any(), reason = f.reason, message = %f.message,
                "Cleanuparr settings are not applied");
            Condition::fail(
                condition_types::CLEANUPARR_CONFIG_READY,
                f.reason,
                TenantSafeMessage::new(f.message),
                &now,
            )
        }
    })
}

async fn apply(
    client: &Client,
    app: &ServarrApp,
    cfg: &CleanuparrConfig,
    base_url_override: Option<&str>,
) -> Result<String, Failure> {
    let problems = cfg.validate();
    if !problems.is_empty() {
        return Err(failure("InvalidConfiguration", problems.join("; ")));
    }
    let ns = common::app_namespace(app);
    let key_secret = app
        .spec
        .api_key_secret
        .as_deref()
        .ok_or_else(|| failure("ApiKeySecretMissing", "spec.apiKeySecret is not set"))?;
    let key = servarr_api::read_secret_key(client, &ns, key_secret, "api-key")
        .await
        .map_err(|e| {
            failure(
                "ApiKeyUnreadable",
                format!("Cannot read the Cleanuparr API key: {}", e.public_summary()),
            )
        })?;
    let url = cleanuparr_bootstrap::service_url(app, base_url_override)
        .map_err(|m| failure("ServiceUnavailable", m.to_string()))?;
    let api = CleanuparrClient::new(&url, &key)
        .map_err(|e| failure("ServiceUnavailable", e.log_summary()))?;
    reconcile(client, app, cfg, &api).await
}

async fn reconcile(
    client: &Client,
    app: &ServarrApp,
    cfg: &CleanuparrConfig,
    api: &CleanuparrClient,
) -> Result<String, Failure> {
    let snap = read_snapshot(api).await?;
    let saved = api.list_download_clients().await.map_err(|e| {
        failure(
            "ReadFailed",
            format!("list download clients: {}", e.log_summary()),
        )
    })?;
    let ids = rule_sync::read_client_ids(client, app).await?;
    let targets = resolve_targets(cfg, &ids, &saved, &snap);

    // An explicit false is always actionable, whatever the other prerequisites say.
    let disables = disable_writes(cfg, &snap, &targets);
    let mut report = Report::default();
    run_writes(api, disables, &mut report).await;

    // Each section prepares on its own, so one bad reference or one failed read
    // does not stop the other sections (#981).
    let mut prepared: Vec<sections::Section> = Vec::new();
    if cfg.queue_cleaner_enabled {
        prepared.push(sections::queue(api, cfg, &snap).await);
    }
    if cfg.content_blocker_enabled {
        prepared.push(sections::content(cfg, &snap));
    }
    if cfg.download_cleaner_enabled {
        prepared.push(sections::download(api, cfg, &ids, &saved, &snap).await);
    }
    if cfg.orphaned_files_enabled {
        prepared.push(sections::orphaned(app, &targets));
    }

    let mut failures = Vec::new();
    let mut config = Vec::new();
    let mut enable = Vec::new();
    for section in prepared {
        failures.extend(section.failures);
        config.extend(section.config);
        enable.extend(section.enable);
    }
    if (!config.is_empty() || !enable.is_empty())
        && let Err(f) = prerequisites::check(client, app, cfg, api, &saved).await
    {
        failures.push(f);
    }
    if failures.is_empty() {
        // Non-destructive settings first, so a failed enable leaves the safe state.
        run_writes(api, config, &mut report).await;
        if report.failed.is_empty() {
            run_writes(api, enable, &mut report).await;
        }
    }
    if !report.failed.is_empty() {
        failures.push(failure("ApplyFailed", report.describe()));
    }
    if !failures.is_empty() {
        return Err(sections::combine(failures));
    }
    verify::verify(api, cfg, &targets, &ids).await
}

#[derive(Default)]
struct Report {
    done: Vec<String>,
    failed: Vec<String>,
    first_error: Option<String>,
}

impl Report {
    fn describe(&self) -> String {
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

async fn run_writes(api: &CleanuparrClient, writes: Vec<Write>, report: &mut Report) {
    for write in writes {
        let result = match &write.kind {
            WriteKind::Section(section, doc) => api.write_section(*section, doc).await,
            WriteKind::Orphaned(id, doc) => api.write_orphaned_files(id, doc).await,
            WriteKind::Rule(op) => rule_sync::send(api, op).await,
        };
        match result {
            Ok(()) => report.done.push(write.name),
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

async fn read_snapshot(api: &CleanuparrClient) -> Result<Snapshot, Failure> {
    let read = |section| async move {
        let doc = api
            .read_section(section)
            .await
            .map_err(|e| failure("ReadFailed", format!("read settings: {}", e.log_summary())))?;
        // A non-object answer would turn every edit into "no change".
        if doc.is_object() {
            Ok(doc)
        } else {
            Err(failure(
                "ReadFailed",
                "a Cleanuparr settings section is not a JSON object",
            ))
        }
    };
    Ok(Snapshot {
        queue: read(ConfigSection::QueueCleaner).await?,
        download: read(ConfigSection::DownloadCleaner).await?,
        malware: read(ConfigSection::MalwareBlocker).await?,
    })
}

/// Match each `orphanedFiles` entry to its saved Transmission download client.
/// A duplicate name gives `None`, and the orphaned section reports it (#981).
fn resolve_targets<'a>(
    cfg: &'a CleanuparrConfig,
    ids: &std::collections::BTreeMap<String, String>,
    saved: &[SavedDownloadClient],
    snap: &Snapshot,
) -> Vec<Target<'a>> {
    cfg.orphaned_files
        .iter()
        .map(|entry| {
            let client_id = rule_sync::find_client(ids, saved, &entry.transmission_ref)
                .ok()
                .flatten();
            let existing = client_id
                .as_deref()
                .and_then(|id| plan::existing_orphaned(&snap.download, id))
                .cloned();
            Target {
                entry,
                client_id,
                existing,
            }
        })
        .collect()
}

fn disable_writes(cfg: &CleanuparrConfig, snap: &Snapshot, targets: &[Target<'_>]) -> Vec<Write> {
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

fn section_write(name: &str, section: ConfigSection, doc: Value) -> Write {
    Write {
        name: name.to_owned(),
        kind: WriteKind::Section(section, doc),
    }
}

fn orphaned_write(entry: &CleanuparrOrphanedFiles, id: &str, doc: Value) -> Write {
    Write {
        name: format!("orphanedFiles/{}", entry.transmission_ref),
        kind: WriteKind::Orphaned(id.to_owned(), doc),
    }
}

#[cfg(test)]
#[path = "cleanuparr_settings_fake.rs"]
mod fake;

#[cfg(test)]
#[path = "cleanuparr_settings_tests.rs"]
mod tests;
