//! Registration of the *arr apps in Prowlarr.

use super::*;

/// Sync discovered namespace apps into Prowlarr as registered applications.
pub(super) async fn sync_prowlarr_apps(
    client: &Client,
    prowlarr: &ServarrApp,
    target_ns: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let prowlarr_name = prowlarr.name_any();
    let ns = prowlarr.namespace().unwrap_or_else(|| "default".into());

    // Build Prowlarr client
    let secret_name = prowlarr
        .spec
        .api_key_secret
        .as_deref()
        .ok_or_else(|| TenantSafeMessage::new("Prowlarr sync requires api_key_secret"))?;
    let prowlarr_key = servarr_api::read_secret_key(client, &ns, secret_name, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Prowlarr API key: {}",
                e.public_summary()
            ))
        })?;

    let prowlarr_app_name = servarr_resources::common::service_name(prowlarr);
    let defaults = servarr_crds::AppDefaults::try_for_app(&prowlarr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = prowlarr.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    let prowlarr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{prowlarr_app_name}.{ns}.svc:{port}"));

    let prowlarr_client =
        servarr_api::ProwlarrClient::new(&prowlarr_url, &prowlarr_key).map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to create Prowlarr client: {}",
                e.log_summary()
            ))
        })?;

    // Discover apps in target namespace
    let Discovery {
        apps: discovered,
        unreadable,
        keyless,
    } = discover_apps(client, target_ns).await?;
    let mut failed: Vec<String> = unreadable_arr_apps(&unreadable);
    // A keyless app can never be synced, so it must not look like a vanished app
    // that auto-remove should delete. Block the removal while any exists.
    let all_read = failed.is_empty() && keyless.is_empty();

    // Get current Prowlarr applications
    let existing = prowlarr_client.list_applications().await.map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to list Prowlarr applications: {}",
            e.log_summary()
        ))
    })?;

    // Build a map of existing apps by base URL for diffing
    let existing_by_url: std::collections::HashMap<String, &servarr_api::prowlarr::ProwlarrApp> =
        existing
            .iter()
            .filter_map(|a| {
                a.fields
                    .iter()
                    .find(|f| f.name == "baseUrl")
                    .and_then(|f| f.value.as_str())
                    .map(|url| (url.to_string(), a))
            })
            .collect();

    let auto_remove = prowlarr
        .spec
        .prowlarr_sync
        .as_ref()
        .map(|s| s.auto_remove)
        .unwrap_or(true);

    // Add or update discovered apps
    let mut synced_urls = std::collections::HashSet::new();
    for app in &discovered {
        synced_urls.insert(app.base_url());

        let implementation = match app.app_type {
            AppType::Sonarr => "Sonarr",
            AppType::Radarr => "Radarr",
            AppType::Lidarr => "Lidarr",
            _ => continue,
        };

        let config_contract = match app.app_type {
            AppType::Sonarr => "SonarrSettings",
            AppType::Radarr => "RadarrSettings",
            AppType::Lidarr => "LidarrSettings",
            _ => continue,
        };

        let new_app = servarr_api::prowlarr::ProwlarrApp {
            id: None,
            name: app.name.clone(),
            sync_level: "fullSync".into(),
            implementation: implementation.into(),
            config_contract: config_contract.into(),
            fields: vec![
                servarr_api::prowlarr::ProwlarrAppField {
                    name: "baseUrl".into(),
                    value: serde_json::Value::String(app.base_url()),
                },
                servarr_api::prowlarr::ProwlarrAppField {
                    name: "apiKey".into(),
                    value: serde_json::Value::String(app.api_key.clone()),
                },
            ],
            tags: Vec::new(),
        };

        if let Some(existing_app) = existing_by_url.get(&app.base_url()) {
            // Update when the name or the API key changed. The operator manages
            // the key, so a rotated Secret must reach Prowlarr; comparing only
            // the name would leave the old key registered forever.
            let existing_key = existing_app
                .fields
                .iter()
                .find(|f| f.name == "apiKey")
                .and_then(|f| f.value.as_str());
            if existing_app.name != app.name || existing_key != Some(app.api_key.as_str()) {
                match existing_app.id {
                    Some(id) => {
                        info!(prowlarr = %prowlarr_name, app = %app.name, "updating Prowlarr application");
                        let mut updated = new_app;
                        updated.id = Some(id);
                        if let Err(e) = prowlarr_client.update_application(id, &updated).await {
                            let summary = e.log_summary();
                            warn!(
                                app = %app.name,
                                error = %summary,
                                "failed to update Prowlarr application"
                            );
                            failed.push(format!("{} {}: {summary}", app.app_type, app.name));
                        }
                    }
                    None => {
                        // Prowlarr returned no id, so there is no endpoint to update.
                        // Record it instead of PUTting to id 0.
                        warn!(prowlarr = %prowlarr_name, app = %app.name, "Prowlarr application has no id, cannot update");
                        failed.push(format!(
                            "{} {}: Prowlarr returned no id for the existing registration",
                            app.app_type, app.name
                        ));
                    }
                }
            }
        } else {
            // Add new
            info!(prowlarr = %prowlarr_name, app = %app.name, "adding application to Prowlarr");
            if let Err(e) = prowlarr_client.add_application(&new_app).await {
                let summary = e.log_summary();
                warn!(app = %app.name, error = %summary, "failed to add Prowlarr application");
                failed.push(format!("{} {}: {summary}", app.app_type, app.name));
            }
        }
    }

    // Remove stale apps (those in Prowlarr but not discovered)
    // An app that could not be read is not in the list, so it would look stale.
    if auto_remove && all_read {
        for app in &existing {
            let url = app
                .fields
                .iter()
                .find(|f| f.name == "baseUrl")
                .and_then(|f| f.value.as_str())
                .unwrap_or("");
            if !url.is_empty() && !synced_urls.contains(url) {
                match app.id {
                    Some(id) => {
                        info!(prowlarr = %prowlarr_name, app = %app.name, "removing stale application from Prowlarr");
                        cross_app::record_failure(
                            &mut failed,
                            "remove",
                            &app.name,
                            prowlarr_client.delete_application(id).await.err(),
                        );
                    }
                    None => {
                        // No id means no endpoint to delete. Record it so the operator
                        // sees the stale registration instead of it vanishing silently.
                        warn!(prowlarr = %prowlarr_name, app = %app.name, "stale Prowlarr application has no id, cannot remove");
                        cross_app::record_failure(
                            &mut failed,
                            "remove",
                            &app.name,
                            Some(servarr_api::ApiError::OperationFailed {
                                message: "Prowlarr returned no id for the registration".into(),
                            }),
                        );
                    }
                }
            }
        }
    }

    if !failed.is_empty() {
        let count = u32::try_from(failed.len()).unwrap_or(u32::MAX);
        let message = cross_app::failure_message(count, "Prowlarr", &failed);
        return Err(TenantSafeMessage::new(message));
    }

    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_: EventType::Normal,
            reason: "ProwlarrSyncComplete",
            note: TenantSafeMessage::new(format!("Synced {} apps to Prowlarr", discovered.len())),
            action: "ProwlarrSync",
        },
    )
    .await;
    Ok(())
}
