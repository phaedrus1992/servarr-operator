//! Registration of Transmission apps as Cleanuparr download clients (#793).
//!
//! The record ids that the operator created live in a ConfigMap that the Cleanuparr app
//! owns. A saved client that has no id there belongs to the user and is not changed.

use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{Api, ListParams, Patch, PatchParams};
use kube::{Client, ResourceExt};
use servarr_api::{
    CleanuparrClient, DownloadClientSettings, SavedDownloadClient, TenantSafeMessage,
};
use servarr_crds::{AppConfig, AppDefaults, AppType, CleanuparrDownloadClientsSpec, ServarrApp};
use servarr_resources::common;
use tracing::warn;

use super::{FIELD_MANAGER, kube_err_public_summary};

/// The value of Cleanuparr's `DownloadClientTypeName` enum.
const TYPE_NAME: &str = "Transmission";
/// Cleanuparr appends `/rpc` to this base, which gives Transmission's RPC path.
const URL_BASE: &str = "transmission";

/// Register every Transmission app that the spec selects. Returns one line per failure.
pub(super) async fn sync_download_clients(
    client: &Client,
    cleanuparr: &ServarrApp,
    spec: &CleanuparrDownloadClientsSpec,
    api: &CleanuparrClient,
) -> Result<(), TenantSafeMessage> {
    let ns = common::app_namespace(cleanuparr);
    let (targets, mut failures) = select_targets(client, &ns, spec).await?;
    if targets.is_empty() && failures.is_empty() {
        return Ok(());
    }
    let map_name = common::child_name(cleanuparr, "download-clients");
    let mut ids = read_ids(client, &ns, &map_name).await?;
    let saved = api
        .list_download_clients()
        .await
        .map_err(|e| step_failed("list", &e))?;

    for target in &targets {
        if let Err(message) = sync_one(client, api, target, &saved, &mut ids).await {
            failures.push(format!("{}: {message}", target.name_any()));
        }
    }
    warn_stale(cleanuparr, &ids, &targets);
    write_ids(client, cleanuparr, &map_name, ids).await?;

    if failures.is_empty() {
        Ok(())
    } else {
        Err(TenantSafeMessage::new(format!(
            "download client sync failed: {}",
            failures.join("; ")
        )))
    }
}

/// The Transmission apps to register, and a failure line for each reference with no app.
async fn select_targets(
    client: &Client,
    ns: &str,
    spec: &CleanuparrDownloadClientsSpec,
) -> Result<(Vec<ServarrApp>, Vec<String>), TenantSafeMessage> {
    let apps = Api::<ServarrApp>::namespaced(client.clone(), ns)
        .list(&ListParams::default())
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to list ServarrApps: {}",
                kube_err_public_summary(&e)
            ))
        })?;
    let targets: Vec<ServarrApp> = apps
        .into_iter()
        .filter(|app| app.spec.app == AppType::Transmission)
        .filter(|app| {
            spec.transmission_refs.is_empty() || spec.transmission_refs.contains(&app.name_any())
        })
        .collect();
    let missing = spec
        .transmission_refs
        .iter()
        .filter(|name| !targets.iter().any(|app| &app.name_any() == *name))
        .map(|name| format!("{name}: no Transmission ServarrApp with this name"))
        .collect();
    Ok((targets, missing))
}

/// The Secret that the Transmission pod takes its RPC credentials from.
fn credentials_secret(app: &ServarrApp) -> Option<&str> {
    if let Some(ref admin) = app.spec.admin_credentials {
        return Some(&admin.secret_name);
    }
    match app.spec.app_config {
        Some(AppConfig::Transmission(ref tc)) => {
            tc.auth.as_ref().map(|auth| auth.secret_name.as_str())
        }
        _ => None,
    }
}

async fn desired_settings(
    client: &Client,
    app: &ServarrApp,
) -> Result<DownloadClientSettings, String> {
    let ns = common::app_namespace(app);
    // A named Secret that cannot be read is an error, never an anonymous registration.
    let (username, password) = match credentials_secret(app) {
        Some(secret) => {
            let read = |key| servarr_api::read_secret_key(client, &ns, secret, key);
            (
                read("username").await.map_err(|e| e.public_summary())?,
                read("password").await.map_err(|e| e.public_summary())?,
            )
        }
        None => (String::new(), String::new()),
    };
    let defaults = AppDefaults::try_for_app(&app.spec.app).map_err(|e| e.to_string())?;
    let service = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = service
        .ports
        .first()
        .map(|p| p.port)
        .ok_or("the service spec has no ports")?;
    Ok(DownloadClientSettings {
        enabled: true,
        name: app.name_any(),
        type_name: TYPE_NAME.into(),
        host: format!("http://{}.{ns}.svc:{port}", common::service_name(app)),
        username,
        password,
        url_base: URL_BASE.into(),
        external_url: None,
        download_directory_source: None,
        download_directory_target: None,
    })
}

async fn sync_one(
    client: &Client,
    api: &CleanuparrClient,
    app: &ServarrApp,
    saved: &[SavedDownloadClient],
    ids: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let mut settings = desired_settings(client, app).await?;
    let key = app.uid().ok_or("the app has no uid")?;
    let managed = ids
        .get(&key)
        .and_then(|id| saved.iter().find(|record| &record.id == id));
    let id = match managed {
        Some(record) => {
            settings.external_url.clone_from(&record.external_url);
            settings
                .download_directory_source
                .clone_from(&record.download_directory_source);
            settings
                .download_directory_target
                .clone_from(&record.download_directory_target);
            api.update_download_client(&record.id, &settings)
                .await
                .map_err(|e| format!("update failed: {}", e.log_summary()))?;
            record.id.clone()
        }
        None => create(api, &settings, saved).await?,
    };
    // Keep the id before the test, so a retry tests the same record.
    ids.insert(key, id.clone());
    api.test_download_client(&id, &settings)
        .await
        .map_err(|e| format!("connection test failed: {}", e.log_summary()))
}

async fn create(
    api: &CleanuparrClient,
    settings: &DownloadClientSettings,
    saved: &[SavedDownloadClient],
) -> Result<String, String> {
    if saved.iter().any(|record| record.name == settings.name) {
        return Err(
            "a download client with this name exists and the operator did not create it".into(),
        );
    }
    match api.create_download_client(settings).await {
        Ok(record) => Ok(record.id),
        // Cleanuparr can save the record and still fail to answer, so look before failing.
        Err(e) => find_created(api, settings)
            .await
            .ok_or_else(|| format!("create failed: {}", e.log_summary())),
    }
}

/// The id of the one record that matches the settings, when there is exactly one.
async fn find_created(api: &CleanuparrClient, settings: &DownloadClientSettings) -> Option<String> {
    let saved = api
        .list_download_clients()
        .await
        .inspect_err(|e| warn!(error = %e.log_summary(), "cannot list after a failed create"))
        .ok()?;
    let mut matches = saved.into_iter().filter(|record| {
        record.name == settings.name
            && record.type_name == settings.type_name
            && record.host.as_deref().map(|h| h.trim_end_matches('/'))
                == Some(settings.host.as_str())
    });
    match (matches.next(), matches.next()) {
        (Some(record), None) => Some(record.id),
        _ => None,
    }
}

fn step_failed(step: &str, error: &servarr_api::ApiError) -> TenantSafeMessage {
    TenantSafeMessage::new(format!(
        "download client {step} failed: {}",
        error.log_summary()
    ))
}

/// Records of apps that the spec no longer selects stay in Cleanuparr for the user to remove.
fn warn_stale(cleanuparr: &ServarrApp, ids: &BTreeMap<String, String>, targets: &[ServarrApp]) {
    let stale = ids
        .keys()
        .filter(|uid| {
            !targets
                .iter()
                .any(|app| app.uid().as_deref() == Some(uid.as_str()))
        })
        .count();
    if stale > 0 {
        warn!(cleanuparr = %cleanuparr.name_any(), stale,
            "Cleanuparr still has download clients for apps that are not selected");
    }
}

async fn read_ids(
    client: &Client,
    ns: &str,
    name: &str,
) -> Result<BTreeMap<String, String>, TenantSafeMessage> {
    // The operator has `list` on ConfigMaps, not `get`.
    let maps = Api::<ConfigMap>::namespaced(client.clone(), ns)
        .list(&ListParams::default().fields(&format!("metadata.name={name}")))
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read the download client ids: {}",
                kube_err_public_summary(&e)
            ))
        })?;
    Ok(maps
        .items
        .into_iter()
        .find(|map| map.name_any() == name)
        .and_then(|map| map.data)
        .unwrap_or_default())
}

async fn write_ids(
    client: &Client,
    cleanuparr: &ServarrApp,
    name: &str,
    ids: BTreeMap<String, String>,
) -> Result<(), TenantSafeMessage> {
    let ns = common::app_namespace(cleanuparr);
    let map = ConfigMap {
        metadata: ObjectMeta {
            name: Some(name.to_string()),
            namespace: Some(ns.clone()),
            labels: Some(common::labels(cleanuparr)),
            owner_references: Some(vec![common::owner_reference(cleanuparr)]),
            ..Default::default()
        },
        data: Some(ids),
        ..Default::default()
    };
    Api::<ConfigMap>::namespaced(client.clone(), &ns)
        .patch(
            name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&map),
        )
        .await
        .map(drop)
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to save the download client ids: {}",
                kube_err_public_summary(&e)
            ))
        })
}

#[cfg(test)]
#[path = "cleanuparr_downloads_tests.rs"]
mod tests;
