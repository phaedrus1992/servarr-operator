//! Management of the Cleanuparr feature settings (#792).
//!
//! Design: docs/designs/792-expose-cleanuparr-s-own-feature-toggles-in-the-crd-default-them-on.md

use std::collections::BTreeMap;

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
mod rule_ownership;
mod rule_retire;
mod rule_sync;
mod rules;
mod sections;
mod tracked;
mod verify;
mod writes;

use writes::{Report, disable_writes, orphaned_write, run_writes, section_write};

/// The type name that Cleanuparr gives a Transmission download client.
const TRANSMISSION: &str = "Transmission";

pub(super) use rule_ownership::owned_config_map_watch;

/// The names of the two cleaners that run rules. Their enable writes use these names.
const QUEUE_CLEANER: &str = "queueCleaner";
const DOWNLOAD_CLEANER: &str = "downloadCleaner";

/// The reason and the text of a step that stopped the reconcile.
#[derive(Debug, Clone)]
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
    /// The reason the client lookup failed, when it did. The orphaned section
    /// reports this instead of a generic "no client with this name", so a
    /// duplicate name is not reported as a missing one.
    client_failure: Option<Failure>,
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

/// The connections and the spec of one reconcile.
struct Env<'a> {
    client: &'a Client,
    app: &'a ServarrApp,
    cfg: &'a CleanuparrConfig,
    api: &'a CleanuparrClient,
}

/// What the cluster and Cleanuparr hold before the first write.
struct Found<'a> {
    snap: Snapshot,
    saved: Vec<SavedDownloadClient>,
    ids: BTreeMap<String, String>,
    targets: Vec<Target<'a>>,
}

/// The writes that wait for the prerequisite checks, and the failures so far.
struct Batch {
    config: Vec<Write>,
    enable: Vec<Write>,
    failures: Vec<Failure>,
    /// The download cleaner section prepared its writes without a failure.
    download_ready: bool,
}

async fn reconcile(
    client: &Client,
    app: &ServarrApp,
    cfg: &CleanuparrConfig,
    api: &CleanuparrClient,
) -> Result<String, Failure> {
    let env = Env {
        client,
        app,
        cfg,
        api,
    };
    let found = read_found(&env).await?;

    // An explicit false is always actionable, whatever the other prerequisites say.
    let mut report = Report::default();
    let disables = disable_writes(cfg, &found.snap, &found.targets);
    run_writes(api, disables, &mut report).await;
    // A rule of the operator that left the spec is turned off like any explicit disable.
    let (mut tracked, mut lists) = tracked::prepare(&env, &found).await;
    run_writes(api, std::mem::take(&mut lists.retire), &mut report).await;

    let mut batch = gather(&env, &found, lists);
    let (held, conflicts) = tracked.conflicts(&mut batch.config);
    batch.enable.retain(|w| !held.contains(w.name.as_str()));
    batch.failures.extend(conflicts);
    // A scan that the spec turns off must not be skipped without a message.
    if !cfg.orphaned_files_enabled {
        let refs = cfg.orphaned_files.iter().map(|e| &e.transmission_ref);
        batch
            .failures
            .extend(refs.filter_map(|r| rule_sync::find_client(&found.ids, &found.saved, r).err()));
    }
    let mut failures = apply_batch(&env, &found, &mut tracked, batch, &mut report).await;
    if !report.failed.is_empty() {
        failures.push(failure("ApplyFailed", report.describe()));
    }
    if !failures.is_empty() {
        return Err(sections::combine(failures));
    }
    // The rules of a disabled cleaner are not applied, so there is nothing to match (#1018).
    let matched = if cfg.download_cleaner_enabled {
        tracked.matched.clone()
    } else {
        BTreeMap::new()
    };
    verify::verify(api, cfg, &found.targets, &matched, tracked.record()).await
}

async fn read_found<'a>(env: &Env<'a>) -> Result<Found<'a>, Failure> {
    let snap = read_snapshot(env.api).await?;
    let saved = env.api.list_download_clients().await.map_err(|e| {
        failure(
            "ReadFailed",
            format!("list download clients: {}", e.log_summary()),
        )
    })?;
    let ids = rule_sync::read_client_ids(env.client, env.app).await?;
    let targets = rule_sync::resolve_targets(env.cfg, &ids, &saved, &snap);
    Ok(Found {
        snap,
        saved,
        ids,
        targets,
    })
}

/// The writes of each section. Each section prepares on its own, so one bad reference or one
/// failed read does not stop the other sections (#981).
fn gather(env: &Env<'_>, found: &Found<'_>, lists: tracked::Lists) -> Batch {
    let (cfg, app) = (env.cfg, env.app);
    let mut prepared: Vec<sections::Section> = Vec::new();
    if cfg.queue_cleaner_enabled {
        prepared.push(sections::queue(cfg, &found.snap, lists.queue));
    }
    if cfg.content_blocker_enabled {
        prepared.push(sections::content(cfg, &found.snap));
    }
    let mut download_ready = false;
    if cfg.download_cleaner_enabled {
        let section = sections::download(cfg, &found.ids, &found.saved, &found.snap, lists.seeding);
        download_ready = section.failures.is_empty();
        prepared.push(section);
    }
    if cfg.orphaned_files_enabled {
        prepared.push(sections::orphaned(app, &found.targets));
    }
    let mut batch = Batch {
        config: Vec::new(),
        enable: Vec::new(),
        failures: Vec::new(),
        download_ready,
    };
    for section in prepared {
        batch.failures.extend(section.failures);
        batch.config.extend(section.config);
        batch.enable.extend(section.enable);
    }
    batch
}

/// Check the prerequisites, then write the settings and, when each succeeds, the enable flags.
async fn apply_batch(
    env: &Env<'_>,
    found: &Found<'_>,
    tracked: &mut tracked::Tracked,
    batch: Batch,
    report: &mut Report,
) -> Vec<Failure> {
    let Batch {
        mut config,
        mut enable,
        mut failures,
        download_ready,
    } = batch;
    if !config.is_empty() || !enable.is_empty() {
        let checked =
            prerequisites::check(env.client, env.app, env.cfg, env.api, &found.saved).await;
        if let Err(f) = checked {
            failures.push(f);
            return failures;
        }
    }
    // A rule that is not on record would later be taken for a rule of the user.
    if let Err(f) = tracked.claim(env, &config, download_ready).await {
        failures.push(failure(
            f.reason,
            format!(
                "{}; no cleanup rule was created or updated, and no cleaner was turned on",
                f.message
            ),
        ));
        config.retain(|w| !matches!(w.kind, WriteKind::Rule(_)));
        enable.retain(|w| w.name != QUEUE_CLEANER && w.name != DOWNLOAD_CLEANER);
    }
    // Non-destructive settings first, so a failed enable leaves the safe state.
    run_writes(env.api, config, report).await;
    for (cleaner, f) in tracked.settle_after_writes(env).await {
        enable.retain(|w| w.name != cleaner);
        failures.push(failure(
            f.reason,
            format!("{}; {cleaner} was not turned on", f.message),
        ));
    }
    if report.failed.is_empty() {
        run_writes(env.api, enable, report).await;
    } else if !enable.is_empty() {
        let message = "no cleaner or content blocker was turned on, because a write failed";
        failures.push(failure("ApplyFailed", message.to_owned()));
    }
    failures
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

#[cfg(test)]
#[path = "cleanuparr_settings_fake.rs"]
mod fake;

#[cfg(test)]
#[path = "cleanuparr_settings_tests.rs"]
mod tests;
