//! Poll the history of an arr app and report its download loops (#841).
//!
//! The report is a ConfigMap that the app owns. It also remembers which items were looping,
//! so that an Event is published only for a new one. A failed read keeps the last report.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use k8s_openapi::api::core::v1::{ConfigMap, ObjectReference};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k8s_openapi::jiff::{SignedDuration, Timestamp};
use kube::api::{Api, ListParams, Patch, PatchParams};
use kube::runtime::events::{EventType, Recorder};
use kube::{Client, ResourceExt};
use serde::{Deserialize, Serialize};
use servarr_api::{LOOPING_TAG_LABEL, ServarrClient, TenantSafeMessage};
use servarr_crds::{AppType, Condition, DownloadLoopDetectionSpec, ServarrApp, condition_types};
use servarr_resources::common;
use tracing::warn;

use super::health_throttle::is_destructive_poll_throttled;
use super::loop_analysis::{LoopEntry, LoopKind, find_loops};
use super::{FIELD_MANAGER, TenantEvent, kube_err_public_summary, publish_event};
use crate::metrics::{API_OBSERVATION_LAST_SUCCESS, API_OBSERVATION_SUCCESS, LOOPING_ITEMS};

/// A long window is many pages. This bounds how long one reconcile waits.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// The most entry bytes that a report holds. A ConfigMap is limited to 1 MiB.
const MAX_REPORT_BYTES: usize = 256 * 1024;
/// The most looping ids that the report remembers.
const MAX_TRACKED: usize = 10_000;
const SOURCE: &str = "history";
/// A failed cleanup waits this long, so its new status does not retry it at once.
const CLEANUP_RETRY_SECONDS: u32 = 300;
/// The titles that the Event names, and the length of each. An Event note holds 1 KiB.
const EVENT_TITLES: usize = 3;
const EVENT_TITLE_CHARS: usize = 60;
/// The apps that this process read. The gauges are empty after a restart until a read.
static READ_APPS: LazyLock<Mutex<BTreeSet<String>>> = LazyLock::new(Mutex::default);

/// What one reconcile adds to the status, and the note for items that started to loop.
#[derive(Debug, Default)]
pub(super) struct LoopStatus {
    pub(super) conditions: Vec<Condition>,
    /// One note for all the new items, because Kubernetes merges Events of one reason.
    pub(super) announcement: Option<String>,
    /// The error from a tag write, when tagging is on and a write failed (#933).
    pub(super) tagging_error: Option<String>,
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

/// Check one app, publish the Event for new loops, and return the status conditions.
pub(super) async fn check_and_announce(
    client: &Client,
    app: &ServarrApp,
    base_url: Result<String, String>,
    recorder: &Recorder,
    obj_ref: &ObjectReference,
) -> Vec<Condition> {
    let status = check_download_loops(client, app, base_url, Timestamp::now()).await;
    if let Some(note) = status.announcement {
        let event = TenantEvent {
            type_: EventType::Warning,
            reason: "DownloadLoopDetected",
            note: TenantSafeMessage::new(note),
            action: "CheckDownloadLoops",
        };
        publish_event(recorder, obj_ref, event).await;
    }
    if let Some(err) = status.tagging_error {
        let event = TenantEvent {
            type_: EventType::Warning,
            reason: "DownloadLoopTagFailed",
            note: TenantSafeMessage::new(err),
            action: "CheckDownloadLoops",
        };
        publish_event(recorder, obj_ref, event).await;
    }
    status.conditions
}

/// Check one app. The arr client is made only when a read is due.
pub(super) async fn check_download_loops(
    client: &Client,
    app: &ServarrApp,
    base_url: Result<String, String>,
    now: Timestamp,
) -> LoopStatus {
    let Some(spec) = enabled_spec(app) else {
        return forget(client, app, &now.to_string()).await;
    };
    let observed = current(app, condition_types::DOWNLOAD_LOOPS_OBSERVED);
    let text = now.to_string();
    // The gate fails closed on a time that does not parse, so such a time is not throttled.
    if observed.is_some_and(|c| c.last_transition_time.parse::<Timestamp>().is_ok())
        && is_destructive_poll_throttled(observed, Some(spec.poll_interval_seconds), &text)
        && read_apps().contains(&app.uid().unwrap_or_default())
    {
        return previous(app);
    }
    read_apps().insert(app.uid().unwrap_or_default());
    if app.spec.api_key_secret.is_none() {
        return failed(app, "set spec.apiKeySecret to read the history", &text);
    }
    let api = match base_url {
        Ok(base_url) => super::observation::api_client(client, app, &base_url).await,
        Err(e) => return failed(app, &e, &text),
    };
    let Some(api) = api else {
        let cause = "cannot make an API client. Check the Secret in spec.apiKeySecret";
        return failed(app, cause, &text);
    };
    match poll(client, app, spec, &api, now).await {
        Ok(status) => status,
        Err(cause) => failed(app, &cause, &text),
    }
}

fn read_apps() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    READ_APPS.lock().unwrap_or_else(PoisonError::into_inner)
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
        announcement: None,
        tagging_error: None,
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
        announcement: None,
        tagging_error: None,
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
    // A date that does not parse stays in the window, and then fails the read below.
    let is_old = |date: &str| date.parse::<Timestamp>().is_ok_and(|t| t < start);
    let history = tokio::time::timeout(READ_TIMEOUT, api.history_since(is_old))
        .await
        .map_err(|_| "the history read took too long".to_string())?
        .map_err(|e| e.log_summary())?;
    if history.iter().any(|r| r.date.parse::<Timestamp>().is_err()) {
        return Err("a history record has a time that cannot be read".into());
    }
    let minimum = usize::try_from(spec.minimum_grabs).unwrap_or(usize::MAX);
    let entries = find_loops(&history, minimum);

    let name = common::child_name(app, "download-loops");
    let before_report = read_report(client, app, &name).await?;
    let known: BTreeSet<i32> = before_report.active_ids.iter().copied().collect();
    let announcement = announcement(&entries, &known, &name);
    let report = build_report(app, spec, &entries, start, now);
    // The controller watches its ConfigMaps, so a write with no new finding starts a loop.
    if !report.has_findings_of(&before_report) {
        write_report(client, app, &name, &report).await?;
    }

    // Tag the parent entities when tagging is on (#933). A tag failure does not erase the
    // detection result; the error is reported through the status.
    let tagging_error = if spec.tag_detected_items && !entries.is_empty() {
        tag_looping_items(api, app.spec.app.clone(), &entries)
            .await
            .err()
    } else {
        None
    };

    publish_counts(app, &entries);
    record(app, true);
    Ok(LoopStatus {
        conditions: conditions(entries.len(), &name, &now.to_string()),
        announcement,
        tagging_error,
    })
}

/// Add the `looping` tag to the parent entity of each detected item (#933).
///
/// Sonarr tags the series, Radarr the movie, Lidarr the artist. The tag is added once per
/// unique parent, and every existing tag is kept.
async fn tag_looping_items(
    api: &ServarrClient,
    app_type: AppType,
    entries: &[LoopEntry],
) -> Result<(), String> {
    let tag_id = api
        .ensure_tag(LOOPING_TAG_LABEL)
        .await
        .map_err(|e| e.log_summary())?;

    match app_type {
        AppType::Sonarr => {
            let mut series_ids = BTreeSet::new();
            for entry in entries {
                let series_id = api
                    .episode_series_id(entry.content_id)
                    .await
                    .map_err(|e| e.log_summary())?;
                series_ids.insert(series_id);
            }
            for series_id in series_ids {
                api.add_tag_to_series(series_id, tag_id)
                    .await
                    .map_err(|e| e.log_summary())?;
            }
        }
        AppType::Radarr => {
            for entry in entries {
                api.add_tag_to_movie(entry.content_id, tag_id)
                    .await
                    .map_err(|e| e.log_summary())?;
            }
        }
        AppType::Lidarr => {
            let mut artist_ids = BTreeSet::new();
            for entry in entries {
                let artist_id = api
                    .album_artist_id(entry.content_id)
                    .await
                    .map_err(|e| e.log_summary())?;
                artist_ids.insert(artist_id);
            }
            for artist_id in artist_ids {
                api.add_tag_to_artist(artist_id, tag_id)
                    .await
                    .map_err(|e| e.log_summary())?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The Event note for the items that the last report did not hold.
fn announcement(entries: &[LoopEntry], known: &BTreeSet<i32>, report: &str) -> Option<String> {
    let new: Vec<&LoopEntry> = entries
        .iter()
        .filter(|e| !known.contains(&e.content_id))
        .collect();
    if new.is_empty() {
        return None;
    }
    let titles: Vec<String> = new
        .iter()
        .take(EVENT_TITLES)
        .map(|e| e.title.chars().take(EVENT_TITLE_CHARS).collect())
        .collect();
    let more = match new.len().saturating_sub(EVENT_TITLES) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    Some(format!(
        "Downloaded again and again: {}{more}. See ConfigMap {report}.",
        titles.join("; ")
    ))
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

impl Report {
    /// True when both hold the same items. The window times are not compared.
    fn has_findings_of(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.app_uid == other.app_uid
            && self.total == other.total
            && self.counts == other.counts
            && self.entries == other.entries
            && self.active_ids == other.active_ids
    }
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

/// The map of this name, and whether this app owns it.
async fn find_map(
    client: &Client,
    app: &ServarrApp,
    name: &str,
) -> Result<Option<(ConfigMap, bool)>, String> {
    // The operator has `list` on ConfigMaps, not `get`.
    let maps = Api::<ConfigMap>::namespaced(client.clone(), &common::app_namespace(app))
        .list(&ListParams::default().fields(&format!("metadata.name={name}")))
        .await
        .map_err(|e| format!("cannot read the report: {}", kube_err_public_summary(&e)))?;
    let Some(map) = maps.items.into_iter().find(|m| m.name_any() == name) else {
        return Ok(None);
    };
    let uid = app.uid();
    let owned = map
        .owner_references()
        .iter()
        .any(|o| Some(&o.uid) == uid.as_ref());
    Ok(Some((map, owned)))
}

/// The report map of this app. A map that another owner made is an error.
async fn find_own_map(
    client: &Client,
    app: &ServarrApp,
    name: &str,
) -> Result<Option<ConfigMap>, String> {
    match find_map(client, app, name).await? {
        Some((_, false)) => Err(format!(
            "ConfigMap {name} exists and this app does not own it"
        )),
        found => Ok(found.map(|(map, _)| map)),
    }
}

async fn read_report(client: &Client, app: &ServarrApp, name: &str) -> Result<Report, String> {
    let json = find_own_map(client, app, name)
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
            // A hand edit of the report must not block it. The caller checked the owner.
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&map),
        )
        .await
        .map(drop)
        .map_err(|e| format!("cannot save the report: {}", kube_err_public_summary(&e)))
}

/// Empty the report and drop the series of an app that no longer asks for detection.
///
/// The ConfigMap stays until the app is deleted, so the operator needs no delete permission.
async fn forget(client: &Client, app: &ServarrApp, now: &str) -> LoopStatus {
    remove_series(app);
    // Only an app that once reported has a condition, so other apps cost no API call.
    let Some(observed) = current(app, condition_types::DOWNLOAD_LOOPS_OBSERVED) else {
        return LoopStatus::default();
    };
    if observed.reason == "CleanupFailed"
        && observed.last_transition_time.parse::<Timestamp>().is_ok()
        && is_destructive_poll_throttled(Some(observed), Some(CLEANUP_RETRY_SECONDS), now)
    {
        return previous(app);
    }
    let name = common::child_name(app, "download-loops");
    let result = match find_map(client, app, &name).await {
        Ok(Some((_, true))) => write_report(client, app, &name, &Report::default()).await,
        // A map of another owner holds nothing of this app.
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    };
    let Err(error) = result else {
        return LoopStatus::default();
    };
    warn!(app = %app.name_any(), %error, "cannot empty the loop report");
    // The condition stays, so the next reconcile tries the cleanup again.
    LoopStatus {
        conditions: vec![Condition::unknown(
            condition_types::DOWNLOAD_LOOPS_OBSERVED,
            "CleanupFailed",
            TenantSafeMessage::new(error),
            now,
        )],
        announcement: None,
        tagging_error: None,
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
    read_apps().remove(&app.uid().unwrap_or_default());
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
