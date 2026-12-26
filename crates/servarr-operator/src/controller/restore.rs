//! Backup runs and restore from a backup.

use super::*;

pub(super) async fn maybe_run_backup(
    client: &Client,
    app: &ServarrApp,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Option<servarr_crds::BackupStatus> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let backup_spec = app.spec.backup.as_ref()?;
    if !backup_spec.enabled || backup_spec.schedule.trim().is_empty() {
        return None;
    }

    let secret_name = app.spec.api_key_secret.as_deref()?;
    let api_key = match servarr_api::read_secret_key(client, ns, secret_name, "api-key").await {
        Ok(k) => k,
        Err(e) => {
            warn!(error = %e.log_summary(), "backup: failed to read API key");
            // status.backupStatus.lastBackupResult is tenant-visible, so it must go through
            // the stricter public_summary(), not the plain Display.
            let result = format!("secret read error: {}", e.public_summary());
            return Some(backup_pending::status_with_result(app, result));
        }
    };

    // Only Servarr v3 apps support backup API
    if !matches!(
        app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr
    ) {
        return None;
    }

    // A backup that the app still ran at the end of the last reconcile has no result yet.
    if let Some(status) =
        backup_pending::resume(app, &api_key, base_url_override, recorder, obj_ref).await
    {
        return Some(status);
    }

    // Check if backup is due based on cron schedule.
    let schedule_expr = normalize_backup_schedule(&backup_spec.schedule);
    let schedule = match cron::Schedule::from_str(&schedule_expr) {
        Ok(s) => s,
        Err(e) => {
            warn!(error = %e, schedule = %backup_spec.schedule, "invalid cron schedule");
            // The cron crate's error text isn't something this codebase
            // audits for safety to surface verbatim — the full detail stays
            // in the structured warn! above; the user-facing Event/status
            // only echoes their own schedule string back (#398). Truncated:
            // the Events API rejects a note over 1024 chars, and an
            // arbitrarily long spec.backup.schedule would otherwise inflate
            // both the Event and the status patch on every reconcile.
            let schedule_display: String = backup_spec.schedule.trim().chars().take(64).collect();
            publish_event(
                recorder,
                obj_ref,
                TenantEvent {
                    type_: EventType::Warning,
                    reason: "InvalidBackupSchedule",
                    note: TenantSafeMessage::new(format!(
                        "Invalid backup schedule '{schedule_display}': not a valid cron expression"
                    )),
                    action: "Backup",
                },
            )
            .await;
            let result =
                format!("invalid schedule: '{schedule_display}' is not a valid cron expression");
            return Some(backup_pending::status_with_result(app, result));
        }
    };

    use chrono::Utc;
    let now = Utc::now();

    // Check last backup time from existing status
    let mut backup_time_corrupted = false;
    let last_backup = app
        .status
        .as_ref()
        .and_then(|s| s.backup_status.as_ref())
        .and_then(|bs| bs.last_backup_time.as_deref())
        .and_then(|t| match t.parse::<chrono::DateTime<Utc>>() {
            Ok(dt) => Some(dt),
            Err(e) => {
                warn!(last_backup_time = %t, error = %e, "failed to parse last_backup_time, treating as never backed up");
                backup_time_corrupted = true;
                None
            }
        });

    let is_due = match last_backup {
        Some(last) => schedule.after(&last).take(1).any(|next| next <= now),
        None => true, // Never backed up, do it now
    };

    if !is_due {
        // Return existing status unchanged
        return app.status.as_ref().and_then(|s| s.backup_status.clone());
    }

    let base_url = backup_pending::base_url(app, base_url_override)?;

    let app_kind = app_type_to_kind(&app.spec.app)?;
    // Safe as-is: `ServarrClient::new` builds the client but never sends a request, so it can
    // never return the response-body-derived `ApiResponse` variant; `{e}` here never echoes
    // external content.
    let api_client = match servarr_api::ServarrClient::new(&base_url, &api_key, app_kind) {
        Ok(c) => c,
        Err(e) => {
            return Some(backup_pending::status_with_result(
                app,
                format!("client error: {e}"),
            ));
        }
    };

    let trigger = backup_run::Trigger {
        time_corrupted: backup_time_corrupted,
        had_previous: last_backup.is_some(),
        retention: backup_spec.retention_count,
    };
    Some(backup_run::run(&api_client, app, &trigger, recorder, obj_ref).await)
}

/// Attempt a backup restore for `app`, and remove the annotation after a success.
///
/// The app takes the restore call over its API, so it keeps running during the call.
///
/// # Errors
///
/// Returns `Err` for an app type with no restore API, a bad ID, a failed API key read, client
/// creation or restore call, and a failed annotation removal. The caller shows the error as a
/// status condition, because a kept annotation starts the restore again.
pub(super) async fn maybe_restore_backup(
    client: &Client,
    app: &ServarrApp,
    restore_id: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let name = app.name_any();
    let name = name.as_str();
    // Only Servarr v3 apps support backup/restore API
    if !matches!(
        app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr
    ) {
        return Err(TenantSafeMessage::new(format!(
            "restore is not supported for {}; remove the servarr.dev/restore-from annotation",
            app.spec.app.as_str()
        )));
    }

    // The API takes a 32-bit ID, and a larger number would name another backup.
    let backup_id: i32 = restore_id.parse().map_err(|_| {
        TenantSafeMessage::new(format!(
            "invalid restore-from value {restore_id:?}: expected integer backup ID"
        ))
    })?;

    let backup_id = i64::from(backup_id);
    if app.annotations().get(ATTEMPTED).map(String::as_str) == Some(restore_id) {
        return Err(TenantSafeMessage::new(format!(
            "a restore of backup {backup_id} did not confirm success; check the app, then \
             remove the {ATTEMPTED} annotation to try again"
        )));
    }

    info!(%name, backup_id, "restore-from-backup triggered");

    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_: EventType::Normal,
            reason: "RestoreStarted",
            note: TenantSafeMessage::new(format!("Restoring from backup {backup_id}")),
            action: "Restore",
        },
    )
    .await;

    // The app takes the restore call, so it must run.
    let restart_failure =
        try_restore(client, app, backup_id, recorder, obj_ref, base_url_override).await?;

    // Step 4: Remove the restore-from annotation to prevent re-triggering.
    // Return Err if removal fails so the status condition reflects the failure and
    // operators can diagnose the re-trigger loop.
    let servarr_api_resource = Api::<ServarrApp>::namespaced(client.clone(), ns);
    let remove_annotation = serde_json::json!({
        "metadata": {
            "annotations": {
                "servarr.dev/restore-from": null,
                "servarr.dev/restore-attempted": null
            }
        }
    });
    servarr_api_resource
        .patch(
            name,
            &PatchParams::default(),
            &Patch::Merge(remove_annotation),
        )
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "restore succeeded but failed to remove annotation \
                 (will re-trigger on next reconcile): {}",
                kube_err_public_summary(&e)
            ))
        })?;

    restart_failure.map_or(Ok(()), Err)
}

/// Names the backup of a restore call with no success answer, so the call is not repeated.
const ATTEMPTED: &str = "servarr.dev/restore-attempted";

/// Record that the restore call of `backup_id` did not confirm success.
async fn mark_attempted(client: &Client, app: &ServarrApp, backup_id: i64) {
    let ns = servarr_resources::common::app_namespace(app);
    let marker = serde_json::json!({
        "metadata": { "annotations": { ATTEMPTED: backup_id.to_string() } }
    });
    let patch = Patch::Merge(marker);
    if let Err(e) = Api::<ServarrApp>::namespaced(client.clone(), &ns)
        .patch(&app.name_any(), &PatchParams::default(), &patch)
        .await
    {
        warn!(app = %app.name_any(), error = %kube_err_summary(&e),
            "cannot record the restore attempt, so the next pass sends it again");
    }
}

/// Send the restore call, restart the app and publish the Event. The `Ok` value says that
/// the restart call failed.
pub(super) async fn try_restore(
    client: &Client,
    app: &ServarrApp,
    backup_id: i64,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<Option<TenantSafeMessage>, TenantSafeMessage> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let name = app.name_any();
    let name = name.as_str();
    let secret_name =
        app.spec.api_key_secret.as_deref().ok_or_else(|| {
            TenantSafeMessage::new("no api_key_secret configured, cannot restore")
        })?;
    let api_key = servarr_api::read_secret_key(client, ns, secret_name, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read API key for restore: {}",
                e.public_summary()
            ))
        })?;

    let app_name = servarr_resources::common::service_name(app);
    let defaults = servarr_crds::AppDefaults::try_for_app(&app.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.url_port();
    let base_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{app_name}.{ns}.svc:{port}"));

    let Some(app_kind) = app_type_to_kind(&app.spec.app) else {
        return Err(TenantSafeMessage::new(format!(
            "restore: app type {:?} has no AppKind mapping",
            app.spec.app
        )));
    };

    // `ServarrClient::new` can fail with any `ApiError` variant (an invalid base URL, an
    // API-key charset rejection, a client-build transport error); `log_summary()` drops any
    // echoed input so the tenant-facing message never carries external content.
    let servarr_client =
        servarr_api::ServarrClient::new(&base_url, &api_key, app_kind).map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to create API client for restore: {}",
                e.log_summary()
            ))
        })?;

    match servarr_client.restore_backup(backup_id).await {
        Ok(()) => {
            info!(%name, backup_id, "restore completed successfully");
            increment_backup_operations(app.spec.app.as_str(), "restore", "success");
            publish_event(
                recorder,
                obj_ref,
                TenantEvent {
                    type_: EventType::Normal,
                    reason: "RestoreComplete",
                    note: TenantSafeMessage::new(format!(
                        "Successfully restored from backup {backup_id}"
                    )),
                    action: "Restore",
                },
            )
            .await;
            // The app loads the restored database at its next start.
            Ok(servarr_client.restart().await.err().map(|e| {
                TenantSafeMessage::new(format!(
                    "backup {backup_id} is restored, but the restart call failed: {}; \
                     restart the app if it did not restart",
                    e.log_summary()
                ))
            }))
        }
        Err(e) => {
            let summary = e.log_summary();
            warn!(%name, backup_id, error = %summary, "restore API call failed");
            mark_attempted(client, app, backup_id).await;
            increment_backup_operations(app.spec.app.as_str(), "restore", "error");
            publish_event(
                recorder,
                obj_ref,
                TenantEvent {
                    type_: EventType::Warning,
                    reason: "RestoreFailed",
                    note: TenantSafeMessage::new(format!(
                        "Failed to restore from backup {backup_id}: {summary}"
                    )),
                    action: "Restore",
                },
            )
            .await;
            Err(TenantSafeMessage::new(format!(
                "restore API call failed: {summary}"
            )))
        }
    }
}
