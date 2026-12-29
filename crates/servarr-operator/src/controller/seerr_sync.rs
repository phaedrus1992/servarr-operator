//! Registration of the Sonarr and Radarr servers in Seerr.

use super::*;

/// Sync discovered Sonarr/Radarr apps into Seerr as registered servers.
pub(super) async fn sync_seerr_servers(
    client: &Client,
    seerr: &ServarrApp,
    target_ns: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let seerr_name = seerr.name_any();
    let ns = seerr.namespace().unwrap_or_else(|| "default".into());

    // Build Seerr client
    let secret_name = seerr
        .spec
        .api_key_secret
        .as_deref()
        .ok_or_else(|| TenantSafeMessage::new("Seerr sync requires api_key_secret"))?;
    let seerr_key = servarr_api::read_secret_key(client, &ns, secret_name, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Seerr API key: {}",
                e.public_summary()
            ))
        })?;

    let seerr_app_name = servarr_resources::common::service_name(seerr);
    let defaults = servarr_crds::AppDefaults::try_for_app(&seerr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = seerr.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.url_port();
    let seerr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{seerr_app_name}.{ns}.svc:{port}"));

    let seerr_client = servarr_api::SeerrClient::new(&seerr_url, &seerr_key);

    // Discover Sonarr/Radarr apps in target namespace
    let Discovery {
        apps: discovered,
        unreadable,
        keyless,
        ..
    } = discover_apps(client, target_ns).await?;
    let mut failed = unreadable_arr_apps(&unreadable);
    // A keyless app can never be synced, so it must not look like a vanished app
    // that auto-remove should delete. Block the removal while any exists.
    let all_read = failed.is_empty() && keyless.is_empty();

    // Get existing server registrations
    let existing_sonarr = seerr_client
        .list_sonarr()
        .await
        .map_err(|e| list_failed("Sonarr", &e))?;
    let existing_radarr = seerr_client
        .list_radarr()
        .await
        .map_err(|e| list_failed("Radarr", &e))?;

    // Get Seerr config for default profile/directory settings
    let seerr_config = match &seerr.spec.app_config {
        Some(servarr_crds::AppConfig::Seerr(c)) => Some(c.as_ref()),
        _ => None,
    };

    let auto_remove = seerr
        .spec
        .seerr_sync
        .as_ref()
        .map(|s| s.auto_remove)
        .unwrap_or(true);

    // Track which hostname:port combos we sync so we can detect stale entries
    let mut synced_sonarr_keys: std::collections::HashSet<(String, i32)> =
        std::collections::HashSet::new();
    let mut synced_radarr_keys: std::collections::HashSet<(String, i32)> =
        std::collections::HashSet::new();

    for app in &discovered {
        let hostname = app.host.clone();
        let port = f64::from(app.port); // Seerr API uses f64 for port numbers
        let is4k = app.instance.as_deref() == Some("4k");

        match app.app_type {
            AppType::Sonarr => {
                let key = (hostname.clone(), app.port);
                synced_sonarr_keys.insert(key);

                let sonarr_defaults = seerr_config.and_then(|c| c.sonarr.as_ref());
                let (profile_id, profile_name, root_folder, enable_season_folders) = if is4k {
                    let four_k = sonarr_defaults.and_then(|d| d.four_k.as_ref());
                    (
                        four_k.map(|f| f.profile_id).unwrap_or(0.0),
                        four_k.map(|f| f.profile_name.clone()).unwrap_or_default(),
                        four_k.map(|f| f.root_folder.clone()).unwrap_or_default(),
                        four_k.and_then(|f| f.enable_season_folders).unwrap_or(true),
                    )
                } else {
                    (
                        sonarr_defaults.map(|d| d.profile_id).unwrap_or(0.0),
                        sonarr_defaults
                            .map(|d| d.profile_name.clone())
                            .unwrap_or_default(),
                        sonarr_defaults
                            .map(|d| d.root_folder.clone())
                            .unwrap_or_default(),
                        sonarr_defaults
                            .and_then(|d| d.enable_season_folders)
                            .unwrap_or(true),
                    )
                };

                let settings = overseerr::models::SonarrSettings::new(
                    app.name.clone(),
                    hostname.clone(),
                    port,
                    app.api_key.clone(),
                    false,
                    profile_id,
                    profile_name,
                    root_folder,
                    is4k,
                    enable_season_folders,
                    !is4k,
                );

                // Match existing by hostname + port
                if let Some(existing) = existing_sonarr
                    .iter()
                    .find(|s| s.hostname == hostname && s.port == port)
                {
                    let Some(id) = existing.id.map(|id| id as i32) else {
                        failed.push(format!("{}: the Seerr server has no id", existing.name));
                        continue;
                    };
                    let profile_given = if is4k {
                        sonarr_defaults.and_then(|d| d.four_k.as_ref()).is_some()
                    } else {
                        sonarr_defaults.is_some()
                    };
                    let optional = sonarr_defaults
                        .and_then(|d| {
                            if is4k {
                                d.four_k.as_ref().and_then(|f| f.enable_season_folders)
                            } else {
                                d.enable_season_folders
                            }
                        })
                        .map(|_| "enableSeasonFolders");
                    let outcome = match owned_fields(&settings, profile_given, optional) {
                        Ok(changes) => seerr_client.update_sonarr(id, changes).await,
                        Err(e) => Err(servarr_api::ApiError::Transport {
                            kind: "cannot encode the Seerr server",
                            detail: e.to_string(),
                        }),
                    };
                    cross_app::record_failure(&mut failed, "update", &app.name, outcome.err());
                } else {
                    info!(seerr = %seerr_name, app = %app.name, "adding Sonarr server to Seerr");
                    cross_app::record_failure(
                        &mut failed,
                        "add",
                        &app.name,
                        seerr_client.create_sonarr(settings).await.err(),
                    );
                }
            }
            AppType::Radarr => {
                let key = (hostname.clone(), app.port);
                synced_radarr_keys.insert(key);

                let radarr_defaults = seerr_config.and_then(|c| c.radarr.as_ref());
                let (profile_id, profile_name, root_folder, minimum_availability) = if is4k {
                    let four_k = radarr_defaults.and_then(|d| d.four_k.as_ref());
                    (
                        four_k.map(|f| f.profile_id).unwrap_or(0.0),
                        four_k.map(|f| f.profile_name.clone()).unwrap_or_default(),
                        four_k.map(|f| f.root_folder.clone()).unwrap_or_default(),
                        four_k
                            .and_then(|f| f.minimum_availability.clone())
                            .unwrap_or_else(|| "released".to_string()),
                    )
                } else {
                    (
                        radarr_defaults.map(|d| d.profile_id).unwrap_or(0.0),
                        radarr_defaults
                            .map(|d| d.profile_name.clone())
                            .unwrap_or_default(),
                        radarr_defaults
                            .map(|d| d.root_folder.clone())
                            .unwrap_or_default(),
                        radarr_defaults
                            .and_then(|d| d.minimum_availability.clone())
                            .unwrap_or_else(|| "released".to_string()),
                    )
                };

                let settings = overseerr::models::RadarrSettings::new(
                    app.name.clone(),
                    hostname.clone(),
                    port,
                    app.api_key.clone(),
                    false,
                    profile_id,
                    profile_name,
                    root_folder,
                    is4k,
                    minimum_availability,
                    !is4k,
                );

                // Match existing by hostname + port
                if let Some(existing) = existing_radarr
                    .iter()
                    .find(|s| s.hostname == hostname && s.port == port)
                {
                    let Some(id) = existing.id.map(|id| id as i32) else {
                        failed.push(format!("{}: the Seerr server has no id", existing.name));
                        continue;
                    };
                    let profile_given = if is4k {
                        radarr_defaults.and_then(|d| d.four_k.as_ref()).is_some()
                    } else {
                        radarr_defaults.is_some()
                    };
                    let optional = radarr_defaults
                        .and_then(|d| {
                            if is4k {
                                d.four_k
                                    .as_ref()
                                    .and_then(|f| f.minimum_availability.as_ref())
                            } else {
                                d.minimum_availability.as_ref()
                            }
                        })
                        .map(|_| "minimumAvailability");
                    let outcome = match owned_fields(&settings, profile_given, optional) {
                        Ok(changes) => seerr_client.update_radarr(id, changes).await,
                        Err(e) => Err(servarr_api::ApiError::Transport {
                            kind: "cannot encode the Seerr server",
                            detail: e.to_string(),
                        }),
                    };
                    cross_app::record_failure(&mut failed, "update", &app.name, outcome.err());
                } else {
                    info!(seerr = %seerr_name, app = %app.name, "adding Radarr server to Seerr");
                    cross_app::record_failure(
                        &mut failed,
                        "add",
                        &app.name,
                        seerr_client.create_radarr(settings).await.err(),
                    );
                }
            }
            _ => continue,
        }
    }

    // Remove stale servers
    // An app that could not be read is not in the list, so it would look stale.
    if auto_remove && all_read {
        for existing in &existing_sonarr {
            let key = (existing.hostname.clone(), existing.port as i32);
            if made_by_operator(&existing.hostname, target_ns) && !synced_sonarr_keys.contains(&key)
            {
                let Some(id) = existing.id.map(|id| id as i32) else {
                    failed.push(format!("{}: the Seerr server has no id", existing.name));
                    continue;
                };
                info!(seerr = %seerr_name, server = %existing.name, "removing stale Sonarr server from Seerr");
                cross_app::record_failure(
                    &mut failed,
                    "remove",
                    &existing.name,
                    seerr_client.delete_sonarr(id).await.err(),
                );
            }
        }
        for existing in &existing_radarr {
            let key = (existing.hostname.clone(), existing.port as i32);
            if made_by_operator(&existing.hostname, target_ns) && !synced_radarr_keys.contains(&key)
            {
                let Some(id) = existing.id.map(|id| id as i32) else {
                    failed.push(format!("{}: the Seerr server has no id", existing.name));
                    continue;
                };
                info!(seerr = %seerr_name, server = %existing.name, "removing stale Radarr server from Seerr");
                cross_app::record_failure(
                    &mut failed,
                    "remove",
                    &existing.name,
                    seerr_client.delete_radarr(id).await.err(),
                );
            }
        }
    }

    let sonarr_count = discovered
        .iter()
        .filter(|a| a.app_type == AppType::Sonarr)
        .count();
    let radarr_count = discovered
        .iter()
        .filter(|a| a.app_type == AppType::Radarr)
        .count();
    if !failed.is_empty() {
        let count = u32::try_from(failed.len()).unwrap_or(u32::MAX);
        let message = cross_app::failure_message(count, "Seerr", &failed);
        return Err(TenantSafeMessage::new(message));
    }

    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_: EventType::Normal,
            reason: "SeerrSyncComplete",
            note: TenantSafeMessage::new(format!(
                "Synced {sonarr_count} Sonarr + {radarr_count} Radarr servers to Seerr"
            )),
            action: "SeerrSync",
        },
    )
    .await;
    Ok(())
}

/// True when the operator can have made a server with this host: a Service of `namespace`.
/// Every other server is one that a user added, and auto-remove keeps it.
fn made_by_operator(hostname: &str, namespace: &str) -> bool {
    hostname
        .strip_suffix(".svc")
        .and_then(|h| h.strip_suffix(namespace))
        .is_some_and(|h| h.len() > 1 && h.ends_with('.'))
}

/// The fields of `settings` that an update sets. The user keeps the rest, and keeps the
/// profile and the folder too when appConfig gives none.
fn owned_fields<T: serde::Serialize>(
    settings: &T,
    profile_given: bool,
    optional: Option<&str>,
) -> Result<serde_json::Map<String, serde_json::Value>, serde_json::Error> {
    let mut fields: serde_json::Map<String, serde_json::Value> =
        serde_json::from_value(serde_json::to_value(settings)?)?;
    let always = [
        "name",
        "hostname",
        "port",
        "apiKey",
        "useSsl",
        "is4k",
        "isDefault",
    ];
    let profile = ["activeProfileId", "activeProfileName", "activeDirectory"];
    fields.retain(|key, _| {
        always.contains(&key.as_str())
            || (profile_given && profile.contains(&key.as_str()))
            || optional == Some(key.as_str())
    });
    Ok(fields)
}

fn list_failed(kind: &str, error: &servarr_api::ApiError) -> TenantSafeMessage {
    let hint = match error {
        servarr_api::ApiError::ApiResponse {
            status: 401 | 403, ..
        } => ". Copy the API key from Settings > General of Seerr into the Secret of apiKeySecret",
        _ => "",
    };
    TenantSafeMessage::new(format!(
        "failed to list Seerr {kind} servers: {}{hint}",
        error.log_summary()
    ))
}

#[cfg(test)]
mod server_field_tests {
    use super::{made_by_operator, owned_fields};

    #[test]
    fn only_a_service_of_the_namespace_is_from_the_operator() {
        assert!(made_by_operator("sonarr.media.svc", "media"));
        for host in [
            "sonarr",
            "192.168.1.5",
            "sonarr.example.com",
            "sonarr.other.svc",
            "sonarr.notmedia.svc",
            ".media.svc",
        ] {
            assert!(!made_by_operator(host, "media"), "{host}");
        }
    }

    #[test]
    fn an_update_sets_the_profile_only_when_appconfig_gives_one() {
        let settings = overseerr::models::RadarrSettings::default();
        let without = owned_fields(&settings, false, None).expect("fields");
        let mut keys: Vec<&str> = without.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "apiKey",
                "hostname",
                "is4k",
                "isDefault",
                "name",
                "port",
                "useSsl"
            ]
        );
        let with = owned_fields(&settings, true, Some("minimumAvailability")).expect("fields");
        for key in ["activeProfileId", "activeDirectory", "minimumAvailability"] {
            assert!(with.contains_key(key), "{key}");
        }
    }
}
