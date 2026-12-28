//! Status conditions of a ServarrApp.

use super::*;
use crate::apply_error::apply_error;

use super::observation;

pub(super) struct StatusConditions {
    pub(super) health: Option<Condition>,
    pub(super) update: Option<Condition>,
    pub(super) admin_creds: Option<Condition>,
    /// Bazarr cross-app sync result (only set for Bazarr apps with sync enabled).
    pub(super) bazarr_sync: Option<Condition>,
    /// Subgen → Jellyfin sync result (only set for Subgen apps with sync enabled).
    pub(super) subgen_sync: Option<Condition>,
    /// Prowlarr cross-app sync result (only set for Prowlarr apps with sync enabled).
    pub(super) prowlarr_sync: Option<Condition>,
    /// Seerr cross-app sync result (only set for Seerr apps with sync enabled).
    pub(super) seerr_sync: Option<Condition>,
    /// Maintainerr cross-app sync result (only set for Maintainerr apps with sync enabled).
    pub(super) maintainerr_sync: Option<Condition>,
    /// Cleanuparr cross-app sync result (only set for Cleanuparr apps with sync enabled).
    pub(super) cleanuparr_sync: Option<Condition>,
    /// Cleanuparr account bootstrap result (only set when `adminCredentials` is set, #785).
    pub(super) cleanuparr_bootstrap: Option<Condition>,
    /// Cleanuparr feature settings result (only set with `appConfig.cleanuparr`, #792).
    pub(super) cleanuparr_config: Option<Condition>,
    /// Houndarr cross-app sync result, plus the adoption report (only set for
    /// Houndarr apps with sync enabled). The sync condition comes first; the
    /// `ExistingRegistrationUnmanaged` condition follows when instances stay
    /// unmanaged (#924).
    pub(super) houndarr_sync: Vec<Condition>,
    /// Houndarr account bootstrap result (only set when `adminCredentials` is set, #786).
    pub(super) houndarr_bootstrap: Option<Condition>,
    /// Backup restore result (only set when a restore was attempted this reconcile).
    pub(super) restore: Option<Condition>,
    /// Download-client data health (only set for Transmission apps with health checking
    /// enabled — see [`check_download_client_health`]).
    pub(super) download_data: Option<Condition>,
    /// Whether a peer blocklist sits behind a Gateway (#873).
    pub(super) peer_check: PeerCheck,
    pub(super) queue_observed: Option<Condition>,
    pub(super) download_loops: Vec<Condition>,
    pub(super) health_warnings: Option<u32>,
    /// Config-claim storage resolution (only set for apps with a protected config claim,
    /// #820).
    pub(super) config_storage: Option<Condition>,
    pub(super) rpc_auth: Option<Condition>,
    pub(super) transmission_settings: Option<Condition>,
}

/// The condition vocabulary for a reconcile sub-step: the type plus the
/// reason/message strings for both outcomes and the failure log line. Grouping
/// them keeps [`result_to_condition`] within the positional-arg budget. (#15)
pub(super) struct ConditionSpec<'a> {
    pub(super) condition_type: &'a str,
    pub(super) ok_reason: &'a str,
    /// Owned [`TenantSafeMessage`], not a `&str`, so each construction site must make its own
    /// explicit sanitizer call (#709). A `&str` field would turn [`result_to_condition`] into a
    /// single unreviewable escape hatch for every caller.
    pub(super) ok_message: TenantSafeMessage,
    pub(super) fail_reason: &'a str,
    pub(super) fail_log: &'a str,
}

/// Turn a reconcile sub-step `Result` into a status [`Condition`]: success
/// yields an `ok` condition, failure yields a `fail` condition carrying the
/// sanitized [`TenantSafeMessage`] and emits a `warn!` keyed on `name`. (#15)
///
/// The generic error must convert into a [`TenantSafeMessage`], so only
/// sanitizer output can ever reach the tenant-visible Condition message.
pub(super) fn result_to_condition<E: Into<TenantSafeMessage>>(
    result: Result<(), E>,
    spec: ConditionSpec<'_>,
    name: &str,
    now: &str,
) -> Condition {
    match result {
        Ok(()) => Condition::ok(spec.condition_type, spec.ok_reason, spec.ok_message, now),
        Err(e) => {
            let msg: TenantSafeMessage = e.into();
            warn!(%name, error = %msg, "{}", spec.fail_log);
            Condition::fail(spec.condition_type, spec.fail_reason, msg, now)
        }
    }
}

/// Whether a throttle reads the time of this condition as the time of its last check (#835).
/// The health throttle holds a `True` result and a report of health errors only.
fn is_check_timed(c: &Condition) -> bool {
    match c.condition_type.as_str() {
        condition_types::APP_HEALTHY => {
            c.status == "True" || c.reason == observation::HEALTH_ERRORS
        }
        condition_types::DOWNLOAD_DATA_HEALTHY | condition_types::DOWNLOAD_LOOPS_OBSERVED => true,
        _ => false,
    }
}

fn keep_transition_times(conditions: &mut [Condition], prior: &[Condition]) {
    conditions
        .iter_mut()
        .filter(|c| !is_check_timed(c))
        .for_each(|c| c.keep_time(prior));
}

pub(super) async fn update_status(
    client: &Client,
    app: &ServarrApp,
    conditions: StatusConditions,
    backup_status: Option<servarr_crds::BackupStatus>,
) -> Result<(), Error> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let name = app.name_any();
    let name = name.as_str();
    let StatusConditions {
        health: health_condition,
        update: update_condition,
        admin_creds: admin_creds_condition,
        bazarr_sync: bazarr_sync_condition,
        subgen_sync: subgen_sync_condition,
        prowlarr_sync: prowlarr_sync_condition,
        seerr_sync: seerr_sync_condition,
        maintainerr_sync: maintainerr_sync_condition,
        cleanuparr_sync: cleanuparr_sync_condition,
        cleanuparr_bootstrap: cleanuparr_bootstrap_condition,
        cleanuparr_config: cleanuparr_config_condition,
        houndarr_sync: houndarr_sync_condition,
        houndarr_bootstrap: houndarr_bootstrap_condition,
        restore: restore_condition,
        download_data: download_data_condition,
        peer_check,
        queue_observed,
        download_loops,
        health_warnings,
        config_storage: config_storage_condition,
        rpc_auth,
        transmission_settings,
    } = conditions;
    let deploy_api = Api::<Deployment>::namespaced(client.clone(), ns);
    let (ready, ready_replicas, unread) = match deploy_api.get(name).await {
        Ok(deploy) => {
            let replicas = deploy
                .status
                .as_ref()
                .and_then(|s| s.ready_replicas)
                .unwrap_or(0);
            (replicas > 0, replicas, None)
        }
        Err(e) => {
            warn!(%name, error = %kube_err_summary(&e), "failed to get Deployment for status check, reporting not-ready");
            let summary = kube_err_public_summary(&e);
            (
                false,
                0,
                Some(format!("cannot read the Deployment: {summary}")),
            )
        }
    };
    let replicas_note = unread.unwrap_or_else(|| format!("{ready_replicas} replica(s) ready"));

    let generation = app.metadata.generation.unwrap_or(0);
    let now = chrono_now();
    let mut status = ServarrAppStatus {
        ready,
        ready_replicas,
        observed_generation: generation,
        conditions: Vec::new(),
        backup_status,
        health_warning_count: health_warnings,
        // Its own field manager writes it, so this apply must not claim it.
        cleanuparr_rule_record: None,
    };

    // DeploymentReady
    if ready {
        status.set_condition(Condition::ok(
            condition_types::DEPLOYMENT_READY,
            "ReplicasAvailable",
            TenantSafeMessage::new(replicas_note.as_str()),
            &now,
        ));
    } else {
        status.set_condition(Condition::fail(
            condition_types::DEPLOYMENT_READY,
            "ReplicasUnavailable",
            TenantSafeMessage::new(replicas_note.as_str()),
            &now,
        ));
    }

    // ServiceReady — we just applied it, so mark true
    status.set_condition(Condition::ok(
        condition_types::SERVICE_READY,
        "Applied",
        TenantSafeMessage::new("Service applied"),
        &now,
    ));

    // ConfigStorageReady — only for apps that own a protected config claim (#820).
    if let Some(cond) = config_storage_condition {
        status.set_condition(cond);
    }

    // Progressing is false now (reconcile completed)
    status.set_condition(Condition::fail(
        condition_types::PROGRESSING,
        "ReconcileComplete",
        TenantSafeMessage::new("Reconciliation finished"),
        &now,
    ));

    // Overall Ready
    status.set_condition(if ready {
        Condition::ok(
            condition_types::READY,
            "DeploymentReady",
            TenantSafeMessage::new(replicas_note.as_str()),
            &now,
        )
    } else {
        Condition::fail(
            condition_types::READY,
            "DeploymentNotReady",
            TenantSafeMessage::new(replicas_note.as_str()),
            &now,
        )
    });

    status.set_condition(peer_blocklist::degraded_condition(
        ready,
        ready_replicas,
        &peer_check,
        &now,
    ));

    // Optional sub-step conditions, applied in a stable order. Each is present
    // only when its reconcile sub-step ran (API health, update check, admin
    // creds, cross-app sync, restore). (#15)
    let bootstraps = [
        &cleanuparr_bootstrap_condition,
        &houndarr_bootstrap_condition,
    ];
    let admin_account = admin_account::verified_condition(app, bootstraps, &now);
    let account_created =
        admin_account::created_condition(app, &cleanuparr_bootstrap_condition, &now);
    for cond in [
        ssh_users::skipped_condition(app, &now),
        admin_account,
        account_created,
        rpc_auth,
        transmission_settings,
        health_condition,
        update_condition,
        admin_creds_condition,
        bazarr_sync_condition,
        subgen_sync_condition,
        prowlarr_sync_condition,
        seerr_sync_condition,
        maintainerr_sync_condition,
        cleanuparr_sync_condition,
        cleanuparr_bootstrap_condition,
        cleanuparr_config_condition,
        houndarr_bootstrap_condition,
        restore_condition,
        download_data_condition,
        queue_observed,
    ]
    .into_iter()
    .flatten()
    .chain(houndarr_sync_condition)
    .chain(download_loops)
    {
        status.set_condition(cond);
    }

    let prior = app.status.as_ref().map_or(&[][..], |s| &s.conditions);
    keep_transition_times(&mut status.conditions, prior);

    let status_patch = serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "status": status,
    });

    let apps = Api::<ServarrApp>::namespaced(client.clone(), ns);
    apps.patch_status(
        name,
        &PatchParams::apply(FIELD_MANAGER).force(),
        &Patch::Apply(status_patch),
    )
    .await
    .map_err(apply_error(format!("status of ServarrApp {name}")))?;

    Ok(())
}

#[cfg(test)]
mod transition_time_tests {
    use super::*;

    fn condition(kind: &str, status: &str, time: &str) -> Condition {
        Condition {
            condition_type: kind.into(),
            status: status.into(),
            last_transition_time: time.into(),
            ..Default::default()
        }
    }

    #[test]
    fn only_a_changed_status_or_a_check_time_gets_the_new_time() {
        let cases = [
            (condition_types::READY, "True", "old"),
            (condition_types::APP_HEALTHY, "True", "new"),
            (condition_types::APP_HEALTHY, "Unknown", "old"),
            (condition_types::UPDATE_AVAILABLE, "False", "old"),
            (condition_types::DOWNLOAD_DATA_HEALTHY, "False", "new"),
        ];
        for (kind, status, expected) in cases {
            let prior = [condition(kind, status, "old")];
            let mut next = [condition(kind, status, "new")];
            keep_transition_times(&mut next, &prior);
            assert_eq!(next[0].last_transition_time, expected, "{kind} {status}");
        }
        let mut flipped = [condition(condition_types::READY, "False", "new")];
        keep_transition_times(
            &mut flipped,
            &[condition(condition_types::READY, "True", "old")],
        );
        assert_eq!(flipped[0].last_transition_time, "new");
    }
}
