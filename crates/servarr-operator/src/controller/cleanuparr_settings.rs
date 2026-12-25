//! Management of the Cleanuparr feature settings (#792).
//!
//! Design: docs/designs/792-expose-cleanuparr-s-own-feature-toggles-in-the-crd-default-them-on.md

use kube::{Client, ResourceExt};
use serde_json::Value;
use servarr_api::{CleanuparrClient, ConfigSection, TenantSafeMessage};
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
    let targets = rule_sync::resolve_targets(cfg, &ids, &saved, &snap);

    // An explicit false is always actionable, whatever the other prerequisites say.
    let mut disables = disable_writes(cfg, &snap, &targets);
    let mut report = Report::default();
    // A rule of the operator that left the spec is turned off like any explicit disable.
    let mut tracked = tracked::prepare(client, app, api, cfg, &ids, &saved, &snap).await?;
    disables.append(&mut tracked.retire);
    run_writes(api, disables, &mut report).await;

    // Each section prepares on its own, so one bad reference or one failed read
    // does not stop the other sections (#981).
    let mut prepared: Vec<sections::Section> = Vec::new();
    if cfg.queue_cleaner_enabled {
        prepared.extend(tracked.queue.take().map(|q| sections::queue(cfg, &snap, q)));
    }
    if cfg.content_blocker_enabled {
        prepared.push(sections::content(cfg, &snap));
    }
    if cfg.download_cleaner_enabled {
        let seeding = tracked.seeding.take();
        prepared.extend(seeding.map(|s| sections::download(cfg, &ids, &saved, &snap, s)));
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
    failures.extend(tracked.conflicts(&mut config));
    // A scan that the spec turns off must not be skipped without a message.
    if !cfg.orphaned_files_enabled {
        let refs = cfg.orphaned_files.iter().map(|e| &e.transmission_ref);
        failures.extend(refs.filter_map(|r| rule_sync::find_client(&ids, &saved, r).err()));
    }
    let prerequisite = if config.is_empty() && enable.is_empty() {
        Ok(())
    } else {
        prerequisites::check(client, app, cfg, api, &saved).await
    };
    match prerequisite {
        Err(f) => failures.push(f),
        // A failed section holds no writes, so the other sections still apply (#981).
        Ok(()) => {
            // Non-destructive settings first, so a failed enable leaves the safe state.
            tracked.claim(client, app, &config).await?;
            run_writes(api, config, &mut report).await;
            let matched = rule_sync::match_cleaner_refs(cfg, &ids, &saved)
                .map(|m| m.0)
                .unwrap_or_default();
            if let Err(f) = tracked
                .settle_after_writes(client, app, api, cfg, &matched)
                .await
            {
                failures.push(f);
            } else if report.failed.is_empty() {
                run_writes(api, enable, &mut report).await;
            }
        }
    }
    if !report.failed.is_empty() {
        failures.push(failure("ApplyFailed", report.describe()));
    }
    if !failures.is_empty() {
        return Err(sections::combine(failures));
    }
    // The rules of a disabled cleaner are not applied, so there is nothing to match (#1018).
    let matched = if cfg.download_cleaner_enabled {
        rule_sync::match_cleaner_refs(cfg, &ids, &saved)?.0
    } else {
        std::collections::BTreeMap::new()
    };
    let record = tracked
        .settle_after_writes(client, app, api, cfg, &matched)
        .await?;
    verify::verify(api, cfg, &targets, &matched, record).await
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
