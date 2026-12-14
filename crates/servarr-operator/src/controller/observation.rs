//! Health and queue observation of the apps that the operator polls (#835).
//!
//! `check_api_health` probes that an app answers. This module adds what the app reports
//! about itself, and its result replaces the `AppHealthy` condition of the probe, so one
//! writer sets that condition.
//!
//! Health messages can hold paths and credentials, so only their source names are
//! published.

use std::collections::BTreeSet;
use std::time::Duration;

use kube::{Client, ResourceExt};
use servarr_api::{
    HealthCheckResult, QUEUE_STATES, QUEUE_STATUSES, QueueCounts, ServarrClient, TenantSafeMessage,
};
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};
use tracing::warn;

use super::health_throttle::{CorruptTimestampPolicy, is_health_poll_throttled};
use super::transmission_access::TransmissionAccess;
use crate::metrics::{
    API_OBSERVATION_LAST_SUCCESS, API_OBSERVATION_SUCCESS, QUEUE_ITEMS, TRANSMISSION_TORRENTS,
};

/// A poll of a large queue reads many pages. This bounds how long one reconcile waits.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(60);
/// The most source names that a condition message lists.
const MAX_SOURCES: usize = 16;

const HEALTH: &str = "health";
const QUEUE: &str = "queue";
const TORRENTS: &str = "torrents";

/// The label values of Transmission's `error` field.
const TORRENT_ERRORS: &[(i64, &str)] = &[
    (1, "tracker_warning"),
    (2, "tracker_error"),
    (3, "local_error"),
];

/// What one poll adds to the status of an app.
#[derive(Debug, Default)]
pub(super) struct Observation {
    /// Replaces the `AppHealthy` condition of the probe.
    pub(super) health: Option<Condition>,
    pub(super) warnings: Option<u32>,
    pub(super) queue: Option<Condition>,
}

impl Observation {
    /// The values from the last poll, for a reconcile that does not poll.
    pub(super) fn previous(app: &ServarrApp) -> Self {
        let status = app.status.as_ref();
        Self {
            health: None,
            warnings: status.and_then(|s| s.health_warning_count),
            queue: status.and_then(|s| {
                s.conditions
                    .iter()
                    .find(|c| c.condition_type == condition_types::QUEUE_OBSERVED)
                    .cloned()
            }),
        }
    }
}

/// Where the series of one app live.
struct Series {
    namespace: String,
    app: String,
    app_type: &'static str,
}

impl Series {
    fn of(app: &ServarrApp) -> Self {
        Self {
            namespace: app.namespace().unwrap_or_else(|| "default".into()),
            app: app.name_any(),
            app_type: app.spec.app.as_str(),
        }
    }

    fn record(&self, source: &str, succeeded: bool) {
        let labels = [self.namespace.as_str(), self.app.as_str(), source];
        API_OBSERVATION_SUCCESS
            .with_label_values(&labels)
            .set(i64::from(succeeded));
        if succeeded {
            API_OBSERVATION_LAST_SUCCESS
                .with_label_values(&labels)
                .set(k8s_openapi::jiff::Timestamp::now().as_second());
        }
    }

    /// Set every bucket, so a bucket that became empty reads zero.
    fn publish_queue(&self, counts: &QueueCounts) {
        for state in QUEUE_STATES {
            for status in QUEUE_STATUSES {
                let count = counts.get(&(*state, *status)).copied().unwrap_or(0);
                QUEUE_ITEMS
                    .with_label_values(&[
                        self.namespace.as_str(),
                        self.app.as_str(),
                        self.app_type,
                        state,
                        status,
                    ])
                    .set(i64::from(count));
            }
        }
    }
}

/// Drop every series of an app that is deleted or no longer observed.
pub(crate) fn remove_series(app: &ServarrApp) {
    let series = Series::of(app);
    let (namespace, name) = (series.namespace.as_str(), series.app.as_str());
    // Removal fails only for a series that does not exist, which is the wanted state.
    for state in QUEUE_STATES {
        for status in QUEUE_STATUSES {
            let labels = [namespace, name, series.app_type, state, status];
            let _ = QUEUE_ITEMS.remove_label_values(&labels);
        }
    }
    for (_, error) in TORRENT_ERRORS {
        let _ = TRANSMISSION_TORRENTS.remove_label_values(&[namespace, name, error]);
    }
    for source in [HEALTH, QUEUE, TORRENTS] {
        let _ = API_OBSERVATION_SUCCESS.remove_label_values(&[namespace, name, source]);
        let _ = API_OBSERVATION_LAST_SUCCESS.remove_label_values(&[namespace, name, source]);
    }
}

/// `true` for the apps whose health report the operator reads.
fn has_health_report(app_type: &AppType) -> bool {
    matches!(
        app_type,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr
    )
}

/// The condition of an arr app that has no `apiKeySecret`, which cannot be observed.
fn missing_api_key(now: &str) -> Observation {
    Observation {
        health: Some(Condition::unknown(
            condition_types::APP_HEALTHY,
            "MissingApiKey",
            TenantSafeMessage::new("apiHealthCheck needs spec.apiKeySecret for this app"),
            now,
        )),
        ..Default::default()
    }
}

/// Read the health report and the queue of an arr app. `probe` is the `AppHealthy` result
/// of the reachability check.
async fn observe_arr(
    app: &ServarrApp,
    api: &ServarrClient,
    probe: Option<&Condition>,
    now: &str,
) -> Observation {
    let series = Series::of(app);
    let health = api.health().await.map_err(|e| {
        let summary = e.log_summary();
        warn!(app = %series.app, error = %summary, "health report read failed");
        summary
    });
    series.record(HEALTH, health.is_ok());
    let probe_failed = probe.is_some_and(|c| c.status == "False");
    let (health, warnings) = judge_health(health, probe_failed, now);
    Observation {
        health,
        warnings,
        queue: observe_queue(api, &series, now).await,
    }
}

async fn observe_queue(api: &ServarrClient, series: &Series, now: &str) -> Option<Condition> {
    let result = match tokio::time::timeout(QUEUE_TIMEOUT, api.queue_counts()).await {
        Ok(Ok(None)) => return None,
        Ok(Ok(Some(counts))) => Ok(counts),
        Ok(Err(e)) => Err(e.log_summary()),
        Err(_) => Err("the queue read took too long".to_string()),
    };
    series.record(QUEUE, result.is_ok());
    Some(match result {
        Ok(counts) => {
            series.publish_queue(&counts);
            let total: u32 = counts.values().sum();
            Condition::ok(
                condition_types::QUEUE_OBSERVED,
                "Observed",
                TenantSafeMessage::new(format!("{total} queue item(s)")),
                now,
            )
        }
        Err(summary) => {
            warn!(app = %series.app, error = %summary, "queue read failed");
            Condition::unknown(
                condition_types::QUEUE_OBSERVED,
                "QueueReadFailed",
                TenantSafeMessage::new(summary),
                now,
            )
        }
    })
}

/// A source is the class name of a health check. Anything else is not published.
fn source_name(source: &str) -> &str {
    let is_class_name =
        (1..=64).contains(&source.len()) && source.bytes().all(|b| b.is_ascii_alphanumeric());
    if is_class_name { source } else { "other" }
}

/// The replacement `AppHealthy` condition, if the report calls for one, and the warning count.
fn judge_health(
    report: Result<Vec<HealthCheckResult>, String>,
    probe_failed: bool,
    now: &str,
) -> (Option<Condition>, Option<u32>) {
    let entries = match report {
        Ok(entries) => entries,
        // A failed probe already says more than an unreadable report.
        Err(_) if probe_failed => return (None, None),
        Err(summary) => {
            let condition = Condition::unknown(
                condition_types::APP_HEALTHY,
                "HealthReadFailed",
                TenantSafeMessage::new(summary),
                now,
            );
            return (Some(condition), None);
        }
    };
    let of_type = |wanted: &str| {
        entries
            .iter()
            .filter(|e| e.check_type.eq_ignore_ascii_case(wanted))
            .collect::<Vec<_>>()
    };
    let warnings = u32::try_from(of_type("warning").len()).unwrap_or(u32::MAX);
    let errors = of_type("error");
    if errors.is_empty() {
        return (None, Some(warnings));
    }
    let sources: BTreeSet<&str> = errors.iter().map(|e| source_name(&e.source)).collect();
    let listed: Vec<&str> = sources.into_iter().take(MAX_SOURCES).collect();
    let condition = Condition::fail(
        condition_types::APP_HEALTHY,
        "HealthErrors",
        TenantSafeMessage::new(format!(
            "{} health error(s) from: {}. See the app UI for details.",
            errors.len(),
            listed.join(", ")
        )),
        now,
    );
    (Some(condition), Some(warnings))
}

/// Publish how many torrents Transmission reports with each kind of error.
async fn observe_transmission(
    app: &ServarrApp,
    access: Option<&Result<TransmissionAccess, String>>,
) {
    let Some(Ok(access)) = access else {
        return;
    };
    let series = Series::of(app);
    let torrents = access.client.torrent_get(&["id", "error"], None).await;
    series.record(TORRENTS, torrents.is_ok());
    match torrents {
        Ok(torrents) => {
            for (code, label) in TORRENT_ERRORS {
                let count = torrents.iter().filter(|t| t.error == Some(*code)).count();
                TRANSMISSION_TORRENTS
                    .with_label_values(&[series.namespace.as_str(), series.app.as_str(), label])
                    .set(i64::try_from(count).unwrap_or(i64::MAX));
            }
        }
        Err(e) => warn!(app = %series.app, error = %e.log_summary(), "torrent list failed"),
    }
}

/// Observe one app. The observation runs when the reachability probe runs, and keeps the
/// last values while the probe is throttled.
pub(super) async fn observe_app(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
    access: Option<&Result<TransmissionAccess, String>>,
    probe: Option<&Condition>,
    now: &str,
) -> Observation {
    let Some(check) = app.spec.api_health_check.as_ref().filter(|c| c.enabled) else {
        remove_series(app);
        return Observation::default();
    };
    let existing = super::current_condition(app, condition_types::APP_HEALTHY);
    if is_health_poll_throttled(
        existing,
        check.interval_seconds,
        now,
        CorruptTimestampPolicy::FailOpen,
    ) {
        return Observation::previous(app);
    }
    if app.spec.app == AppType::Transmission {
        observe_transmission(app, access).await;
        return Observation::default();
    }
    if !has_health_report(&app.spec.app) {
        return Observation::default();
    }
    if app.spec.api_key_secret.is_none() {
        return missing_api_key(now);
    }
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    // A bad base URL or an unreadable key already has its condition from the probe.
    let Ok(base_url) = super::resolve_service_base_url(app, &ns, base_url_override) else {
        return Observation::default();
    };
    match api_client(client, app, &base_url).await {
        Some(api) => observe_arr(app, &api, probe, now).await,
        None => Observation::default(),
    }
}

async fn api_client(client: &Client, app: &ServarrApp, base_url: &str) -> Option<ServarrClient> {
    let secret = app.spec.api_key_secret.as_deref()?;
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let kind = super::app_type_to_kind(&app.spec.app)?;
    let key = servarr_api::read_secret_key(client, &ns, secret, "api-key")
        .await
        .inspect_err(|e| {
            warn!(app = %app.name_any(), error = %e.log_summary(), "observation: cannot read key")
        })
        .ok()?;
    ServarrClient::new(base_url, &key, kind)
        .inspect_err(|e| warn!(app = %app.name_any(), error = %e.log_summary(), "observation"))
        .ok()
}

#[cfg(test)]
#[path = "observation_tests.rs"]
mod tests;
