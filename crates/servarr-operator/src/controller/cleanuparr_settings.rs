//! Management of the Cleanuparr feature settings (#792).
//!
//! Design: docs/designs/792-expose-cleanuparr-s-own-feature-toggles-in-the-crd-default-them-on.md

use std::path::Path;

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
use super::cleanuparr_downloads::read_ids;

mod plan;
mod prerequisites;

use plan::OrphanedError;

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
        .map_err(|e| failure("ApiKeyUnreadable", e.log_summary()))?;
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
    let targets = resolve_targets(client, app, cfg, &saved, &snap).await?;

    // An explicit false is always actionable, whatever the other prerequisites say.
    let disables = disable_writes(cfg, &snap, &targets);
    let mut report = Report::default();
    run_writes(api, disables, &mut report).await;

    let (config, enable) = enable_writes(app, cfg, &snap, &targets)?;
    if !config.is_empty() || !enable.is_empty() {
        prerequisites::check(client, app, cfg, api, &saved).await?;
        // Non-destructive settings first, so a failed enable leaves the safe state.
        run_writes(api, config, &mut report).await;
        if report.failed.is_empty() {
            run_writes(api, enable, &mut report).await;
        }
    }
    if !report.failed.is_empty() {
        return Err(failure("ApplyFailed", report.describe()));
    }
    verify(api, cfg, &targets).await
}

#[derive(Default)]
struct Report {
    done: Vec<String>,
    failed: Vec<String>,
}

impl Report {
    fn describe(&self) -> String {
        format!(
            "written: [{}]; failed: [{}]; see the operator log for the cause",
            self.done.join(", "),
            self.failed.join(", ")
        )
    }
}

async fn run_writes(api: &CleanuparrClient, writes: Vec<Write>, report: &mut Report) {
    for write in writes {
        let result = match &write.kind {
            WriteKind::Section(section, doc) => api.write_section(*section, doc).await,
            WriteKind::Orphaned(id, doc) => api.write_orphaned_files(id, doc).await,
        };
        match result {
            Ok(()) => report.done.push(write.name),
            Err(e) => {
                tracing::warn!(section = %write.name, error = %e.log_summary(),
                    "Cleanuparr rejected a settings write");
                report.failed.push(write.name);
            }
        }
    }
}

async fn read_snapshot(api: &CleanuparrClient) -> Result<Snapshot, Failure> {
    let read = |section| async move {
        api.read_section(section)
            .await
            .map_err(|e| failure("ReadFailed", format!("read settings: {}", e.log_summary())))
    };
    Ok(Snapshot {
        queue: read(ConfigSection::QueueCleaner).await?,
        download: read(ConfigSection::DownloadCleaner).await?,
        malware: read(ConfigSection::MalwareBlocker).await?,
    })
}

/// Match each `orphanedFiles` entry to a saved Transmission download client.
async fn resolve_targets<'a>(
    client: &Client,
    app: &ServarrApp,
    cfg: &'a CleanuparrConfig,
    saved: &[SavedDownloadClient],
    snap: &Snapshot,
) -> Result<Vec<Target<'a>>, Failure> {
    if cfg.orphaned_files.is_empty() {
        return Ok(Vec::new());
    }
    let map = common::child_name(app, "download-clients");
    let ids = read_ids(client, app, &map)
        .await
        .map_err(|m| failure("ReadFailed", m.to_string()))?;
    Ok(cfg
        .orphaned_files
        .iter()
        .map(|entry| {
            let by_map = ids.get(&entry.transmission_ref).and_then(|id| {
                saved
                    .iter()
                    .find(|c| &c.id == id && c.type_name == TRANSMISSION)
            });
            let by_name = || {
                saved
                    .iter()
                    .find(|c| c.name == entry.transmission_ref && c.type_name == TRANSMISSION)
            };
            let client_id = by_map.or_else(by_name).map(|c| c.id.clone());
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
        .collect())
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

/// The writes that set non-destructive fields, and the writes that turn features on.
fn enable_writes(
    app: &ServarrApp,
    cfg: &CleanuparrConfig,
    snap: &Snapshot,
    targets: &[Target<'_>],
) -> Result<(Vec<Write>, Vec<Write>), Failure> {
    let (mut config, mut enable) = (Vec::new(), Vec::new());
    if cfg.content_blocker_enabled {
        let mut doc = snap.malware.clone();
        if let Some(with_list) = plan::with_blocklist(&doc, &cfg.blocklist_url) {
            doc = with_list;
            config.push(section_write(
                "contentBlocker",
                ConfigSection::MalwareBlocker,
                doc.clone(),
            ));
        }
        if let Some(on) = plan::with_enabled(&doc, true) {
            enable.push(section_write(
                "contentBlocker",
                ConfigSection::MalwareBlocker,
                on,
            ));
        }
    }
    for (wanted, name, section, doc) in [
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
    ] {
        if wanted && let Some(on) = plan::with_enabled(doc, true) {
            enable.push(section_write(name, section, on));
        }
    }
    if cfg.orphaned_files_enabled {
        orphaned_enable_writes(app, targets, &mut config, &mut enable)?;
    }
    Ok((config, enable))
}

fn orphaned_enable_writes(
    app: &ServarrApp,
    targets: &[Target<'_>],
    config: &mut Vec<Write>,
    enable: &mut Vec<Write>,
) -> Result<(), Failure> {
    let mounts = data_mounts(app);
    let mut missing = Vec::new();
    for target in targets {
        let name = &target.entry.transmission_ref;
        let Some(id) = &target.client_id else {
            missing.push(format!(
                "{name}: no saved Transmission download client with this name"
            ));
            continue;
        };
        let current = target.existing.as_ref();
        let was_on = current.is_some_and(plan::is_enabled);
        let doc = match plan::orphaned_doc(current, target.entry, was_on) {
            Ok(doc) => doc,
            Err(OrphanedError::PathsMissing) => {
                missing.push(format!(
                    "{name}: scanDirectories and orphanedDirectory are required"
                ));
                continue;
            }
            Err(OrphanedError::Invalid(problems)) => {
                missing.push(format!("{name}: {}", problems.join(", ")));
                continue;
            }
        };
        if let Some(outside) = outside_mounts(&doc, &mounts) {
            missing.push(format!(
                "{name}: '{outside}' is not under a downloads mount of Cleanuparr"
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
    if missing.is_empty() {
        Ok(())
    } else {
        Err(failure("ConfigurationRequired", missing.join("; ")))
    }
}

/// The mount paths of the Cleanuparr volumes that can hold downloads: every volume except
/// the config volume.
fn data_mounts(app: &ServarrApp) -> Vec<String> {
    let Ok(defaults) = servarr_crds::AppDefaults::try_for_app(&app.spec.app) else {
        return Vec::new();
    };
    let Ok(persistence) = defaults.resolve_persistence(app) else {
        return Vec::new();
    };
    persistence
        .volumes
        .iter()
        .filter(|v| v.name != "config")
        .map(|v| v.mount_path.clone())
        .chain(persistence.nfs_mounts.iter().map(|m| m.mount_path.clone()))
        .collect()
}

/// The first directory of the document that is outside every mount.
fn outside_mounts(doc: &Value, mounts: &[String]) -> Option<String> {
    let inside = |dir: &str| mounts.iter().any(|m| Path::new(dir).starts_with(m));
    let scan = doc.get("scanDirectories")?.as_array()?;
    scan.iter()
        .filter_map(Value::as_str)
        .find(|dir| !inside(dir))
        .map(str::to_owned)
}

/// Read the settings again and report configured against effective state.
async fn verify(
    api: &CleanuparrClient,
    cfg: &CleanuparrConfig,
    targets: &[Target<'_>],
) -> Result<String, Failure> {
    let snap = read_snapshot(api).await?;
    // A blocker that is on counts as on, whatever list it holds. A blocker that the spec turns
    // on must also hold the list of the spec.
    let blocker_on = plan::is_enabled(&snap.malware);
    let effective_blocker = blocker_on
        && (!cfg.content_blocker_enabled || plan::has_blocklist(&snap.malware, &cfg.blocklist_url));
    let mut rows = vec![
        row(
            "queueCleaner",
            cfg.queue_cleaner_enabled,
            plan::is_enabled(&snap.queue),
        ),
        row(
            "downloadCleaner",
            cfg.download_cleaner_enabled,
            plan::is_enabled(&snap.download),
        ),
        row(
            "contentBlocker",
            cfg.content_blocker_enabled,
            effective_blocker,
        ),
    ];
    if !targets.is_empty() {
        let on = targets
            .iter()
            .filter(|t| {
                t.client_id
                    .as_deref()
                    .and_then(|id| plan::existing_orphaned(&snap.download, id))
                    .is_some_and(plan::is_enabled)
            })
            .count();
        // One scan that is on is enough to count as on when the spec turns the scans off.
        let effective = if cfg.orphaned_files_enabled {
            on == targets.len()
        } else {
            on > 0
        };
        rows.push(row("orphanedFiles", cfg.orphaned_files_enabled, effective));
    }
    let drift: Vec<&str> = rows.iter().filter(|r| !r.matches).map(|r| r.name).collect();
    let summary = rows
        .iter()
        .map(|r| {
            format!(
                "{}: configured {}, effective {}",
                r.name,
                onoff(r.configured),
                onoff(r.effective)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    if drift.is_empty() {
        Ok(summary)
    } else {
        Err(failure(
            "ReadbackMismatch",
            format!("Cleanuparr does not hold the settings after the write ({summary})"),
        ))
    }
}

struct Row {
    name: &'static str,
    configured: bool,
    effective: bool,
    matches: bool,
}

fn row(name: &'static str, configured: bool, effective: bool) -> Row {
    Row {
        name,
        configured,
        effective,
        matches: configured == effective,
    }
}

fn onoff(flag: bool) -> &'static str {
    if flag { "on" } else { "off" }
}

#[cfg(test)]
#[path = "cleanuparr_settings_tests.rs"]
mod tests;
