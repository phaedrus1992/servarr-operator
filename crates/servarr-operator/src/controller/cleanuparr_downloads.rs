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
    let (targets, mut failures, existing) = select_targets(client, &ns, spec).await?;
    let map_name = common::child_name(cleanuparr, "download-clients");
    let mut ids = read_ids(client, cleanuparr, &map_name).await?;
    let sync = cleanuparr.spec.cleanuparr_sync.as_ref();
    if sync.and_then(|s| s.auto_remove).unwrap_or(true) {
        let before = ids.clone();
        failures.extend(remove_deleted_clients(api, &mut ids, &existing).await);
        if ids != before {
            write_ids(client, cleanuparr, &map_name, ids.clone()).await?;
        }
    }
    if targets.is_empty() && failures.is_empty() {
        return Ok(());
    }
    let saved = api
        .list_download_clients()
        .await
        .map_err(|e| step_failed("list", &e))?;

    for target in &targets {
        let before = ids.clone();
        if let Err(message) = sync_one(client, api, target, &saved, &mut ids).await {
            warn!(app = %target.name_any(), error = %message, "download client sync failed");
            failures.push(format!("{}: {message}", target.name_any()));
        }
        // Save each new id at once, so an interrupted pass does not orphan the record.
        if ids != before {
            write_ids(client, cleanuparr, &map_name, ids.clone()).await?;
        }
    }
    warn_stale(cleanuparr, &ids, &targets);

    if failures.is_empty() {
        Ok(())
    } else {
        Err(TenantSafeMessage::new(format!(
            "download client sync failed: {}",
            failures.join("; ")
        )))
    }
}

/// Remove the clients that the operator made for an app that no longer exists.
async fn remove_deleted_clients(
    api: &CleanuparrClient,
    ids: &mut BTreeMap<String, String>,
    existing: &[String],
) -> Vec<String> {
    let gone: Vec<String> = ids
        .keys()
        .filter(|name| !existing.contains(name))
        .cloned()
        .collect();
    let mut failures = Vec::new();
    for name in gone {
        let Some(id) = ids.get(&name) else { continue };
        match api.delete_download_client(id).await {
            // A client that a user removed already answers 404.
            Ok(()) | Err(servarr_api::ApiError::ApiResponse { status: 404, .. }) => {
                ids.remove(&name);
            }
            Err(e) => failures.push(format!("{name}: cannot remove: {}", e.log_summary())),
        }
    }
    failures
}

/// The Transmission apps to register, a failure line for each reference with no app, and the
/// names of all Transmission apps.
async fn select_targets(
    client: &Client,
    ns: &str,
    spec: &CleanuparrDownloadClientsSpec,
) -> Result<(Vec<ServarrApp>, Vec<String>, Vec<String>), TenantSafeMessage> {
    let apps = Api::<ServarrApp>::namespaced(client.clone(), ns)
        .list(&ListParams::default())
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to list ServarrApps: {}",
                kube_err_public_summary(&e)
            ))
        })?;
    let existing = apps
        .items
        .iter()
        .filter(|app| app.spec.app == AppType::Transmission)
        .map(ResourceExt::name_any)
        .collect();
    let (targets, missing) = filter_targets(apps.items, &spec.transmission_refs);
    Ok((targets, missing, existing))
}

fn filter_targets(apps: Vec<ServarrApp>, refs: &[String]) -> (Vec<ServarrApp>, Vec<String>) {
    let targets: Vec<ServarrApp> = apps
        .into_iter()
        .filter(|app| app.spec.app == AppType::Transmission)
        .filter(|app| refs.is_empty() || refs.contains(&app.name_any()))
        .collect();
    let missing = refs
        .iter()
        .filter(|name| !targets.iter().any(|app| &app.name_any() == *name))
        .map(|name| format!("{name}: no Transmission ServarrApp with this name"))
        .inspect(|failure| warn!(%failure, "download client sync failed"))
        .collect();
    (targets, missing)
}

/// The Secret that the Transmission pod takes its RPC credentials from, with the names of its
/// username and password keys.
fn credentials_secret(app: &ServarrApp) -> Option<(&str, &str, &str)> {
    if let Some(ref admin) = app.spec.admin_credentials {
        return Some((&admin.secret_name, "username", "password"));
    }
    match app.spec.app_config {
        Some(AppConfig::Transmission(ref tc)) => tc
            .auth
            .as_ref()
            .map(|auth| (auth.secret_name.as_str(), "USER", "PASS")),
        _ => None,
    }
}

/// `true` when the pod gets its RPC credentials from `env`, which the operator cannot read.
fn sets_credentials_in_env(app: &ServarrApp) -> bool {
    app.spec.env.iter().any(|var| {
        matches!(
            var.name.as_str(),
            "USER" | "PASS" | "FILE__USER" | "FILE__PASS"
        )
    })
}

async fn desired_settings(
    client: &Client,
    app: &ServarrApp,
) -> Result<DownloadClientSettings, String> {
    let ns = common::app_namespace(app);
    // A named Secret that cannot be read is an error, never an anonymous registration.
    let (username, password) = match credentials_secret(app) {
        Some((secret, user_key, password_key)) => {
            let keys = [user_key, password_key];
            let [username, password] = servarr_api::read_secret_keys(client, &ns, secret, keys)
                .await
                .map_err(|e| e.public_summary())?;
            (username, password)
        }
        // Cleanuparr reports an anonymous client as healthy even when the RPC rejects it.
        None if sets_credentials_in_env(app) => {
            return Err("the app sets RPC credentials in env; use adminCredentials".into());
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
        http_auth_type: None,
        http_auth_username: None,
        http_auth_password: None,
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
    let key = app.name_any();
    let managed = ids
        .get(&key)
        .and_then(|id| saved.iter().find(|record| &record.id == id))
        .filter(|record| record.type_name == TYPE_NAME);
    let id = match managed {
        Some(record) => {
            // These fields belong to the user. An update resets any that it leaves out.
            settings.enabled = record.enabled;
            settings.http_auth_type.clone_from(&record.http_auth_type);
            settings
                .http_auth_username
                .clone_from(&record.http_auth_username);
            // Cleanuparr keeps the stored password when it gets its own mask back.
            settings
                .http_auth_password
                .clone_from(&record.http_auth_password);
            settings.external_url.clone_from(&record.external_url);
            settings
                .download_directory_source
                .clone_from(&record.download_directory_source);
            settings
                .download_directory_target
                .clone_from(&record.download_directory_target);
            api.update_download_client(&record.id, &settings)
                .await
                .map_err(|e| step_message("update", &e))?;
            record.id.clone()
        }
        None => create(api, &settings, saved).await?,
    };
    // Keep the id before the test, so a retry tests the same record.
    ids.insert(key, id.clone());
    api.test_download_client(&id, &settings)
        .await
        .map_err(|e| step_message("connection test", &e))
}

async fn create(
    api: &CleanuparrClient,
    settings: &DownloadClientSettings,
    saved: &[SavedDownloadClient],
) -> Result<String, String> {
    if saved.iter().any(|record| record.name == settings.name) {
        return Err(
            "a download client with this name exists and the operator did not create \
                    it; delete or rename it in Cleanuparr"
                .into(),
        );
    }
    match api.create_download_client(settings).await {
        Ok(record) => Ok(record.id),
        // Cleanuparr can save the record and still fail to answer, so look before failing.
        Err(e) => find_created(api, settings)
            .await
            .ok_or_else(|| step_message("create", &e)),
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

/// The response body can echo the request, so the user finds the cause in Cleanuparr's log.
fn step_message(step: &str, error: &servarr_api::ApiError) -> String {
    format!(
        "{step} failed: {}; see the Cleanuparr log for the cause",
        error.log_summary()
    )
}

fn step_failed(step: &str, error: &servarr_api::ApiError) -> TenantSafeMessage {
    TenantSafeMessage::new(format!("download client {}", step_message(step, error)))
}

/// Records of apps that the spec no longer selects stay in Cleanuparr for the user to remove.
fn warn_stale(cleanuparr: &ServarrApp, ids: &BTreeMap<String, String>, targets: &[ServarrApp]) {
    let stale = ids
        .keys()
        .filter(|name| !targets.iter().any(|app| &app.name_any() == *name))
        .count();
    if stale > 0 {
        warn!(cleanuparr = %cleanuparr.name_any(), stale,
            "Cleanuparr still has download clients for apps that are not selected");
    }
}

pub(super) async fn read_ids(
    client: &Client,
    cleanuparr: &ServarrApp,
    name: &str,
) -> Result<BTreeMap<String, String>, TenantSafeMessage> {
    let ns = common::app_namespace(cleanuparr);
    // The operator has `list` on ConfigMaps, not `get`.
    let maps = match Api::<ConfigMap>::namespaced(client.clone(), &ns)
        .list(&ListParams::default().fields(&format!("metadata.name={name}")))
        .await
    {
        Ok(maps) => maps,
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => return Ok(BTreeMap::new()),
        Err(e) => {
            return Err(TenantSafeMessage::new(format!(
                "failed to read the registration ids: {}",
                kube_err_public_summary(&e)
            )));
        }
    };
    let Some(map) = maps.items.into_iter().find(|map| map.name_any() == name) else {
        return Ok(BTreeMap::new());
    };
    let uid = cleanuparr.uid();
    let owned = map
        .owner_references()
        .iter()
        .any(|o| Some(&o.uid) == uid.as_ref());
    if !owned {
        // A forced apply would take over a map that someone else made.
        return Err(TenantSafeMessage::new(format!(
            "ConfigMap {name} exists and this app does not own it; delete or rename it"
        )));
    }
    Ok(map.data.unwrap_or_default())
}

pub(super) async fn write_ids(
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
                "failed to save the registration ids: {}",
                kube_err_public_summary(&e)
            ))
        })
}

#[cfg(test)]
#[path = "cleanuparr_downloads_tests.rs"]
mod tests;
