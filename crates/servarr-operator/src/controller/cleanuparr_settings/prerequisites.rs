//! The checks that must pass before the operator turns a Cleanuparr feature on (#792).

use k8s_openapi::api::batch::v1::CronJob;
use kube::api::{Api, ListParams};
use kube::{Client, ResourceExt};
use servarr_api::{CleanuparrClient, CrossAppSync, SavedDownloadClient};
use servarr_crds::{AppType, CleanuparrConfig, ServarrApp};
use servarr_resources::common;

use super::{Failure, failure};
use crate::controller::kube_err_public_summary;

/// The name of the unmanaged CronJob that the operator treats as a competing owner (#791).
const LEGACY_CRONJOB: &str = "download-cleanup";
/// The *arr kinds whose registration counts as a working *arr connection.
const ARR_KINDS: [&str; 3] = ["sonarr", "radarr", "lidarr"];

/// Stop when another cleanup is active, or when a feature has nothing to work on.
pub(super) async fn check(
    client: &Client,
    app: &ServarrApp,
    cfg: &CleanuparrConfig,
    api: &CleanuparrClient,
    saved: &[SavedDownloadClient],
) -> Result<(), Failure> {
    let ns = common::app_namespace(app);
    let owners = competing_owners(client, &ns).await?;
    if !owners.is_empty() {
        return Err(failure(
            "CompetingCleanupOwner",
            format!("another cleanup is active: {}", owners.join("; ")),
        ));
    }
    let needs_arr = cfg.queue_cleaner_enabled || cfg.content_blocker_enabled;
    if needs_arr && !arr_registered(api).await? {
        return Err(failure(
            "PrerequisiteMissing",
            "no *arr instance is registered in Cleanuparr",
        ));
    }
    if !saved.iter().any(|c| c.enabled) {
        return Err(failure(
            "PrerequisiteMissing",
            "Cleanuparr has no enabled download client",
        ));
    }
    Ok(())
}

async fn arr_registered(api: &CleanuparrClient) -> Result<bool, Failure> {
    for kind in ARR_KINDS {
        let names = api.list_registered(kind).await.map_err(|e| {
            failure(
                "ReadFailed",
                format!("list {kind} instances: {}", e.log_summary()),
            )
        })?;
        if !names.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Other tools that delete downloads in the same namespace.
async fn competing_owners(client: &Client, ns: &str) -> Result<Vec<String>, Failure> {
    let unreadable = |what: &str, e: &kube::Error| {
        failure(
            "ConflictCheckFailed",
            format!("cannot check {what}: {}", kube_err_public_summary(e)),
        )
    };
    let mut found = Vec::new();
    let jobs = Api::<CronJob>::namespaced(client.clone(), ns)
        .list(&ListParams::default().fields(&format!("metadata.name={LEGACY_CRONJOB}")))
        .await
        .map_err(|e| unreadable("the download-cleanup CronJob", &e))?;
    let active = jobs.items.iter().any(|job| {
        job.name_any() == LEGACY_CRONJOB
            && !job.spec.as_ref().and_then(|s| s.suspend).unwrap_or(false)
    });
    if active {
        found.push(format!("the CronJob {LEGACY_CRONJOB} is not suspended"));
    }
    let apps = Api::<ServarrApp>::namespaced(client.clone(), ns)
        .list(&ListParams::default())
        .await
        .map_err(|e| unreadable("the other apps", &e))?;
    for other in &apps.items {
        let auto_remove = other
            .spec
            .api_health_check
            .as_ref()
            .is_some_and(|h| h.auto_remove_orphaned_torrents);
        if other.spec.app == AppType::Transmission && auto_remove {
            found.push(format!(
                "{}: apiHealthCheck.autoRemoveOrphanedTorrents is on",
                other.name_any()
            ));
        }
    }
    Ok(found)
}
