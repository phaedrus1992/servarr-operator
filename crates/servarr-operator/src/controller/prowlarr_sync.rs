//! Registration of the *arr apps in Prowlarr.

use super::*;
use servarr_api::prowlarr::{ProwlarrApp, ProwlarrAppField};
use std::collections::{HashMap, HashSet};

/// Sync discovered namespace apps into Prowlarr as registered applications.
pub(super) async fn sync_prowlarr_apps(
    client: &Client,
    prowlarr: &ServarrApp,
    target_ns: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let sync = Registrar {
        api: prowlarr_client(client, prowlarr, base_url_override).await?,
        name: prowlarr.name_any(),
        url: service_url(prowlarr)?,
    };

    // Discover apps in target namespace
    let Discovery {
        apps: discovered,
        unreadable,
        keyless,
        ..
    } = discover_apps(client, target_ns).await?;
    let mut failed: Vec<String> = unreadable_arr_apps(&unreadable);
    // A keyless app can never be synced, so it must not look like a vanished app
    // that auto-remove should delete. Block the removal while any exists.
    let all_read = failed.is_empty() && keyless.is_empty();

    let existing = sync.api.list_applications().await.map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to list Prowlarr applications: {}",
            e.log_summary()
        ))
    })?;
    let by_url: HashMap<&str, &ProwlarrApp> = existing
        .iter()
        .filter_map(|a| base_url(a).map(|url| (url, a)))
        .collect();

    for app in &discovered {
        let held = by_url.get(app.base_url().as_str()).copied();
        sync.add_or_update(app, held, &mut failed).await;
    }

    let auto_remove = prowlarr
        .spec
        .prowlarr_sync
        .as_ref()
        .is_none_or(|s| s.auto_remove);
    // An app that could not be read is not in the list, so it would look stale.
    if auto_remove && all_read {
        let synced: HashSet<String> = discovered.iter().map(DiscoveredApp::base_url).collect();
        let owned = ownership_scope(&existing, target_ns);
        sync.remove_stale(&owned, &synced, &mut failed).await;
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

/// A client with the API key of this Prowlarr.
async fn prowlarr_client(
    client: &Client,
    prowlarr: &ServarrApp,
    base_url_override: Option<&str>,
) -> Result<servarr_api::ProwlarrClient, TenantSafeMessage> {
    let ns = prowlarr.namespace().unwrap_or_else(|| "default".into());
    let secret_name = prowlarr
        .spec
        .api_key_secret
        .as_deref()
        .ok_or_else(|| TenantSafeMessage::new("Prowlarr sync requires api_key_secret"))?;
    let key = servarr_api::read_secret_key(client, &ns, secret_name, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Prowlarr API key: {}",
                e.public_summary()
            ))
        })?;

    let url = match base_url_override {
        Some(url) => url.to_owned(),
        None => service_url(prowlarr)?,
    };

    servarr_api::ProwlarrClient::new(&url, &key).map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to create Prowlarr client: {}",
            e.log_summary()
        ))
    })
}

/// The URL of the Service of this Prowlarr. The operator calls it, and so does each *arr app.
fn service_url(prowlarr: &ServarrApp) -> Result<String, TenantSafeMessage> {
    let ns = prowlarr.namespace().unwrap_or_else(|| "default".into());
    let name = servarr_resources::common::service_name(prowlarr);
    let defaults = servarr_crds::AppDefaults::try_for_app(&prowlarr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let port = prowlarr
        .spec
        .service
        .as_ref()
        .unwrap_or(&defaults.service)
        .url_port();
    Ok(format!("http://{name}.{ns}.svc:{port}"))
}

fn ownership_scope<'a>(apps: &'a [ProwlarrApp], namespace: &str) -> Vec<&'a ProwlarrApp> {
    apps.iter()
        .filter(|app| {
            base_url(app).is_some_and(|url| cross_app::url_is_from_operator(url, namespace))
        })
        .collect()
}

fn base_url(app: &ProwlarrApp) -> Option<&str> {
    field(app, "baseUrl")
}

fn field<'a>(app: &'a ProwlarrApp, name: &str) -> Option<&'a str> {
    app.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| f.value.as_str())
}

/// The registration that Prowlarr must hold for `app`, or `None` for a type that it
/// cannot hold.
fn registration(app: &DiscoveredApp, prowlarr_url: &str) -> Option<ProwlarrApp> {
    let (implementation, contract) = match app.app_type {
        AppType::Sonarr => ("Sonarr", "SonarrSettings"),
        AppType::Radarr => ("Radarr", "RadarrSettings"),
        AppType::Lidarr => ("Lidarr", "LidarrSettings"),
        _ => return None,
    };
    let field = |name: &str, value: String| ProwlarrAppField {
        name: name.into(),
        value: serde_json::Value::String(value),
    };
    Some(ProwlarrApp {
        id: None,
        name: app.name.clone(),
        sync_level: "fullSync".into(),
        implementation: implementation.into(),
        config_contract: contract.into(),
        fields: vec![
            // Without it Prowlarr sends `localhost`, which no *arr app can reach (#1178).
            field("prowlarrUrl", prowlarr_url.to_owned()),
            field("baseUrl", app.base_url()),
            field("apiKey", app.api_key.clone()),
        ],
        tags: Vec::new(),
    })
}

/// Take the tags, the sync level and each field that the operator does not set from `held`,
/// because Prowlarr replaces the whole application on an update.
fn keep_user_settings(wanted: &mut ProwlarrApp, held: &ProwlarrApp) {
    wanted.tags.clone_from(&held.tags);
    wanted.sync_level.clone_from(&held.sync_level);
    let theirs: Vec<ProwlarrAppField> = held
        .fields
        .iter()
        .filter(|h| !wanted.fields.iter().any(|w| w.name == h.name))
        .cloned()
        .collect();
    wanted.fields.extend(theirs);
}

struct Registrar {
    api: servarr_api::ProwlarrClient,
    name: String,
    url: String,
}

impl Registrar {
    async fn add_or_update(
        &self,
        app: &DiscoveredApp,
        held: Option<&ProwlarrApp>,
        failed: &mut Vec<String>,
    ) {
        let Some(mut wanted) = registration(app, &self.url) else {
            return;
        };
        let (verb, outcome) = match held {
            None => {
                info!(prowlarr = %self.name, app = %app.name, "adding application to Prowlarr");
                ("add", self.api.add_application(&wanted).await.map(|_| ()))
            }
            // The operator manages the key, so a rotated Secret must reach Prowlarr.
            Some(held) if held.name == app.name && field(held, "apiKey") == Some(&app.api_key) => {
                return;
            }
            Some(held) => {
                keep_user_settings(&mut wanted, held);
                let Some(id) = held.id else {
                    // No id means no endpoint, so do not PUT to id 0.
                    warn!(prowlarr = %self.name, app = %app.name,
                        "Prowlarr application has no id, cannot update");
                    failed.push(format!(
                        "{} {}: Prowlarr returned no id for the existing registration",
                        app.app_type, app.name
                    ));
                    return;
                };
                info!(prowlarr = %self.name, app = %app.name, "updating Prowlarr application");
                wanted.id = Some(id);
                (
                    "update",
                    self.api.update_application(id, &wanted).await.map(|_| ()),
                )
            }
        };
        if let Err(e) = outcome {
            let summary = e.log_summary();
            warn!(app = %app.name, error = %summary,
                "failed to {verb} the Prowlarr application");
            failed.push(format!("{} {}: {summary}", app.app_type, app.name));
        }
    }

    /// Delete each registration whose address no discovered app has.
    async fn remove_stale(
        &self,
        existing: &[&ProwlarrApp],
        synced: &HashSet<String>,
        failed: &mut Vec<String>,
    ) {
        let stale = existing
            .iter()
            .copied()
            .filter(|a| base_url(a).is_some_and(|url| !url.is_empty() && !synced.contains(url)));
        for app in stale {
            let error = match app.id {
                Some(id) => {
                    info!(prowlarr = %self.name, app = %app.name,
                        "removing stale application from Prowlarr");
                    self.api.delete_application(id).await.err()
                }
                // Record it, so that the registration does not stay with no report.
                None => {
                    warn!(prowlarr = %self.name, app = %app.name,
                        "stale Prowlarr application has no id, cannot remove");
                    Some(servarr_api::ApiError::UnexpectedPage(
                        "Prowlarr returned no id for the registration".into(),
                    ))
                }
            };
            cross_app::record_failure(failed, "remove", &app.name, error);
        }
    }
}

#[cfg(test)]
mod keep_tests {
    use super::{ProwlarrApp, ProwlarrAppField, keep_user_settings};

    fn app(sync_level: &str, tags: Vec<i64>, fields: &[(&str, &str)]) -> ProwlarrApp {
        ProwlarrApp {
            id: Some(1),
            name: "sonarr".into(),
            sync_level: sync_level.into(),
            implementation: "Sonarr".into(),
            config_contract: "SonarrSettings".into(),
            fields: fields
                .iter()
                .map(|(name, value)| ProwlarrAppField {
                    name: (*name).into(),
                    value: (*value).into(),
                })
                .collect(),
            tags,
        }
    }

    #[test]
    fn an_update_keeps_the_settings_of_the_user() {
        let held = app(
            "addOnly",
            vec![4],
            &[("apiKey", "old"), ("syncCategories", "5000")],
        );
        let mut wanted = app("fullSync", Vec::new(), &[("apiKey", "new")]);
        keep_user_settings(&mut wanted, &held);
        let expected = app(
            "addOnly",
            vec![4],
            &[("apiKey", "new"), ("syncCategories", "5000")],
        );
        assert_eq!(format!("{wanted:?}"), format!("{expected:?}"));
    }
}
