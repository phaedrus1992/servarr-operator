//! Poll the history of an arr app and report its download loops (#841).
//!
//! The report is a ConfigMap that the app owns. It also remembers which items were looping,
//! so that an Event is published only for a new one. A failed read keeps the last report.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k8s_openapi::jiff::{SignedDuration, Timestamp};
use kube::api::{Api, DeleteParams, ListParams, Patch, PatchParams};
use kube::{Client, ResourceExt};
use serde::{Deserialize, Serialize};
use servarr_api::{ServarrClient, TenantSafeMessage};
use servarr_crds::{AppType, Condition, DownloadLoopDetectionSpec, ServarrApp, condition_types};
use servarr_resources::common;
use tracing::warn;

use super::health_throttle::is_destructive_poll_throttled;
use super::loop_analysis::{LoopEntry, LoopKind, find_loops};
use super::{FIELD_MANAGER, kube_err_public_summary};
use crate::metrics::{API_OBSERVATION_LAST_SUCCESS, API_OBSERVATION_SUCCESS, LOOPING_ITEMS};

/// A long window is many pages. This bounds how long one reconcile waits.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// The most entry bytes that a report holds. A ConfigMap is limited to 1 MiB.
const MAX_REPORT_BYTES: usize = 256 * 1024;
/// The most looping ids that the report remembers.
const MAX_TRACKED: usize = 2000;
const SOURCE: &str = "history";

/// What one reconcile adds to the status, and the titles that started to loop.
#[derive(Debug, Default)]
pub(super) struct LoopStatus {
    pub(super) conditions: Vec<Condition>,
    pub(super) new_titles: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Report {
    schema_version: u32,
    app_uid: String,
    window_start: String,
    window_end: String,
    total: usize,
    counts: BTreeMap<String, usize>,
    entries: Vec<LoopEntry>,
    /// Every looping item, so that an item is announced once.
    active_ids: Vec<i32>,
}

/// Check one app. `api` is `None` when no client could be made.
pub(super) async fn check_download_loops(
    client: &Client,
    app: &ServarrApp,
    api: Option<&ServarrClient>,
    now: Timestamp,
) -> LoopStatus {
    let Some(spec) = enabled_spec(app) else {
        forget(client, app).await;
        return LoopStatus::default();
    };
    let observed = current(app, condition_types::DOWNLOAD_LOOPS_OBSERVED);
    let text = now.to_string();
    if is_destructive_poll_throttled(observed, Some(spec.poll_interval_seconds), &text) {
        return previous(app);
    }
    let Some(api) = api else {
        return failed(app, "cannot make an API client for this app", &text);
    };
    match poll(client, app, spec, api, now).await {
        Ok(status) => status,
        Err(cause) => failed(app, &cause, &text),
    }
}

fn enabled_spec(app: &ServarrApp) -> Option<&DownloadLoopDetectionSpec> {
    let has_history = matches!(
        app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr
    );
    app.spec
        .download_loop_detection
        .as_ref()
        .filter(|spec| spec.enabled && has_history)
}

fn current<'a>(app: &'a ServarrApp, condition_type: &str) -> Option<&'a Condition> {
    super::current_condition(app, condition_type)
}

fn previous(app: &ServarrApp) -> LoopStatus {
    LoopStatus {
        conditions: [
            condition_types::DOWNLOAD_LOOPS_OBSERVED,
            condition_types::DOWNLOAD_LOOPS_HEALTHY,
        ]
        .iter()
        .filter_map(|t| current(app, t).cloned())
        .collect(),
        new_titles: Vec::new(),
    }
}

/// The read failed. The last verdict stays, because a failed read proves no recovery.
fn failed(app: &ServarrApp, cause: &str, now: &str) -> LoopStatus {
    warn!(app = %app.name_any(), error = cause, "download loop check failed");
    record(app, false);
    let mut conditions = vec![Condition::unknown(
        condition_types::DOWNLOAD_LOOPS_OBSERVED,
        "HistoryReadFailed",
        TenantSafeMessage::new(cause),
        now,
    )];
    conditions.extend(current(app, condition_types::DOWNLOAD_LOOPS_HEALTHY).cloned());
    LoopStatus {
        conditions,
        new_titles: Vec::new(),
    }
}

async fn poll(
    client: &Client,
    app: &ServarrApp,
    spec: &DownloadLoopDetectionSpec,
    api: &ServarrClient,
    now: Timestamp,
) -> Result<LoopStatus, String> {
    let start = now - SignedDuration::from_hours(24 * i64::from(spec.window_days));
    // A date that does not parse stays in the window, and the analysis sorts it as text.
    let is_old = |date: &str| date.parse::<Timestamp>().is_ok_and(|t| t < start);
    let history = tokio::time::timeout(READ_TIMEOUT, api.history_since(is_old))
        .await
        .map_err(|_| "the history read took too long".to_string())?
        .map_err(|e| e.log_summary())?;
    let minimum = usize::try_from(spec.minimum_grabs).unwrap_or(usize::MAX);
    let entries = find_loops(&history, minimum);

    let name = common::child_name(app, "download-loops");
    let before = read_report(client, app, &name).await?;
    let known: BTreeSet<i32> = before.active_ids.into_iter().collect();
    let new_titles = entries
        .iter()
        .filter(|e| !known.contains(&e.content_id))
        .map(|e| e.title.clone())
        .collect();
    let report = build_report(app, spec, &entries, start, now);
    write_report(client, app, &name, &report).await?;

    publish_counts(app, &entries);
    record(app, true);
    Ok(LoopStatus {
        conditions: conditions(entries.len(), &name, &now.to_string()),
        new_titles,
    })
}

fn conditions(total: usize, report: &str, now: &str) -> Vec<Condition> {
    let observed = Condition::ok(
        condition_types::DOWNLOAD_LOOPS_OBSERVED,
        "Observed",
        TenantSafeMessage::new("The history window was read"),
        now,
    );
    let healthy = if total == 0 {
        Condition::ok(
            condition_types::DOWNLOAD_LOOPS_HEALTHY,
            "NoLoops",
            TenantSafeMessage::new("No item reached the grab threshold"),
            now,
        )
    } else {
        Condition::fail(
            condition_types::DOWNLOAD_LOOPS_HEALTHY,
            "LoopsDetected",
            TenantSafeMessage::new(format!(
                "{total} item(s) are downloaded again and again. See ConfigMap {report}."
            )),
            now,
        )
    };
    vec![observed, healthy]
}

fn build_report(
    app: &ServarrApp,
    spec: &DownloadLoopDetectionSpec,
    entries: &[LoopEntry],
    start: Timestamp,
    end: Timestamp,
) -> Report {
    let mut counts = BTreeMap::new();
    for entry in entries {
        *counts.entry(entry.kind.label().to_string()).or_default() += 1;
    }
    let limit = usize::try_from(spec.report_limit).unwrap_or(usize::MAX);
    let mut used = 0;
    let listed = entries
        .iter()
        .take(limit)
        .take_while(|entry| {
            used += serde_json::to_string(entry).map_or(MAX_REPORT_BYTES, |json| json.len());
            used <= MAX_REPORT_BYTES
        })
        .cloned()
        .collect();
    Report {
        schema_version: 1,
        app_uid: app.uid().unwrap_or_default(),
        window_start: start.to_string(),
        window_end: end.to_string(),
        total: entries.len(),
        counts,
        entries: listed,
        active_ids: entries
            .iter()
            .take(MAX_TRACKED)
            .map(|e| e.content_id)
            .collect(),
    }
}

/// The report map of this name, or `None`. A map that another owner made is an error.
async fn find_map(
    client: &Client,
    app: &ServarrApp,
    name: &str,
) -> Result<Option<ConfigMap>, String> {
    // The operator has `list` on ConfigMaps, not `get`.
    let maps = Api::<ConfigMap>::namespaced(client.clone(), &common::app_namespace(app))
        .list(&ListParams::default().fields(&format!("metadata.name={name}")))
        .await
        .map_err(|e| format!("cannot read the report: {}", kube_err_public_summary(&e)))?;
    let Some(map) = maps.items.into_iter().find(|m| m.name_any() == name) else {
        return Ok(None);
    };
    let uid = app.uid();
    if map
        .owner_references()
        .iter()
        .any(|o| Some(&o.uid) == uid.as_ref())
    {
        Ok(Some(map))
    } else {
        Err(format!(
            "ConfigMap {name} exists and this app does not own it"
        ))
    }
}

async fn read_report(client: &Client, app: &ServarrApp, name: &str) -> Result<Report, String> {
    let json = find_map(client, app, name)
        .await?
        .and_then(|map| map.data)
        .and_then(|mut data| data.remove("report.json"));
    // A report that does not parse is replaced. Its items are announced again.
    Ok(json
        .and_then(|j| {
            serde_json::from_str(&j)
                .inspect_err(|e| warn!(app = %app.name_any(), error = %e, "bad loop report"))
                .ok()
        })
        .unwrap_or_default())
}

async fn write_report(
    client: &Client,
    app: &ServarrApp,
    name: &str,
    report: &Report,
) -> Result<(), String> {
    let json = serde_json::to_string_pretty(report).map_err(|e| e.to_string())?;
    let namespace = common::app_namespace(app);
    let map = ConfigMap {
        metadata: ObjectMeta {
            name: Some(name.to_string()),
            namespace: Some(namespace.clone()),
            labels: Some(common::labels(app)),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        data: Some(BTreeMap::from([("report.json".to_string(), json)])),
        ..Default::default()
    };
    Api::<ConfigMap>::namespaced(client.clone(), &namespace)
        .patch(
            name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&map),
        )
        .await
        .map(drop)
        .map_err(|e| format!("cannot save the report: {}", kube_err_public_summary(&e)))
}

/// Remove the report and the series of an app that no longer asks for detection.
async fn forget(client: &Client, app: &ServarrApp) {
    remove_series(app);
    // Only an app that once reported has a condition, so other apps cost no API call.
    if current(app, condition_types::DOWNLOAD_LOOPS_OBSERVED).is_none() {
        return;
    }
    let name = common::child_name(app, "download-loops");
    let result = match find_map(client, app, &name).await {
        Ok(Some(_)) => Api::<ConfigMap>::namespaced(client.clone(), &common::app_namespace(app))
            .delete(&name, &DeleteParams::default())
            .await
            .map(drop)
            .map_err(|e| kube_err_public_summary(&e)),
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(error) = result {
        warn!(app = %app.name_any(), %error, "cannot delete the loop report");
    }
}

fn labels(app: &ServarrApp) -> (String, String) {
    (common::app_namespace(app), app.name_any())
}

fn publish_counts(app: &ServarrApp, entries: &[LoopEntry]) {
    let (namespace, name) = labels(app);
    for kind in LoopKind::ALL {
        let count = entries.iter().filter(|e| e.kind == kind).count();
        LOOPING_ITEMS
            .with_label_values(&[&namespace, &name, app.spec.app.as_str(), kind.label()])
            .set(i64::try_from(count).unwrap_or(i64::MAX));
    }
}

fn record(app: &ServarrApp, succeeded: bool) {
    let (namespace, name) = labels(app);
    let series = [namespace.as_str(), name.as_str(), SOURCE];
    API_OBSERVATION_SUCCESS
        .with_label_values(&series)
        .set(i64::from(succeeded));
    if succeeded {
        API_OBSERVATION_LAST_SUCCESS
            .with_label_values(&series)
            .set(Timestamp::now().as_second());
    }
}

/// Drop the series of an app that is deleted or no longer checked.
pub(crate) fn remove_series(app: &ServarrApp) {
    let (namespace, name) = labels(app);
    // Removal fails only for a series that does not exist, which is the wanted state.
    for app_type in ["sonarr", "radarr", "lidarr"] {
        for kind in LoopKind::ALL {
            let _ = LOOPING_ITEMS.remove_label_values(&[&namespace, &name, app_type, kind.label()]);
        }
    }
    let _ = API_OBSERVATION_SUCCESS.remove_label_values(&[&namespace, &name, SOURCE]);
    let _ = API_OBSERVATION_LAST_SUCCESS.remove_label_values(&[&namespace, &name, SOURCE]);
}

#[cfg(test)]
#[path = "download_loops_tests.rs"]
mod tests;
