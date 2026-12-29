//! Remove the registration of a deleted app from a companion app.
//!
//! The operator records the id of each registration that it made, in a ConfigMap of the companion
//! app, with the address that each one had. It removes a registration only while it still has that
//! address, so an entry that a user added or changed stays.

use super::DiscoveredApp;
use super::cleanuparr_downloads::{read_ids, write_ids};
use super::cross_app::Kinds;
use kube::{Api, Client, ResourceExt, api::ListParams};
use servarr_api::k8s::kube_err_public_summary;
use servarr_api::{ApiError, ListEntries, TenantSafeMessage};
use servarr_crds::{AppType, ServarrApp};
use servarr_resources::common;
use std::collections::BTreeMap;
use tracing::info;

/// Each ServarrApp of `namespace`, with or without a usable API key.
pub(super) async fn existing_apps(
    client: &Client,
    namespace: &str,
) -> Result<Vec<ServarrApp>, TenantSafeMessage> {
    Api::<ServarrApp>::namespaced(client.clone(), namespace)
        .list(&ListParams::default())
        .await
        .map(|apps| apps.items)
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to list ServarrApps: {}",
                kube_err_public_summary(&e)
            ))
        })
}

/// The registrations that the operator made in one companion app.
pub(super) struct Records<'a> {
    client: &'a Client,
    owner: &'a ServarrApp,
    /// The namespace whose apps the sync reads now.
    namespace: &'a str,
    ids: BTreeMap<String, String>,
    saved: BTreeMap<String, String>,
}

fn map_name(owner: &ServarrApp) -> String {
    common::child_name(owner, "registrations")
}

impl<'a> Records<'a> {
    pub(super) async fn read(
        client: &'a Client,
        owner: &'a ServarrApp,
        namespace: &'a str,
    ) -> Result<Self, TenantSafeMessage> {
        let ids = read_ids(client, owner, &map_name(owner)).await?;
        Ok(Self {
            client,
            owner,
            namespace,
            saved: ids.clone(),
            ids,
        })
    }

    /// The ConfigMap is written only when a record changed, because the controller watches it.
    pub(super) async fn save(self) -> Result<(), TenantSafeMessage> {
        if self.ids == self.saved {
            return Ok(());
        }
        write_ids(self.client, self.owner, &map_name(self.owner), self.ids).await
    }

    fn key(&self, kind: &str, name: &str) -> String {
        format!("{}.{kind}.{name}", self.namespace)
    }

    /// Record the id of a registration and the address that it has.
    pub(super) fn insert(&mut self, kind: &str, name: &str, id: &str, url: &str) {
        let url = url.trim_end_matches('/');
        self.ids.insert(self.key(kind, name), format!("{id} {url}"));
    }

    pub(super) fn forget(&mut self, kind: &str, name: &str) {
        self.ids.remove(&self.key(kind, name));
    }

    /// Each record of `kind` whose app is not in `existing`.
    pub(super) fn deleted(
        &self,
        kind: &str,
        app_type: &AppType,
        existing: &[ServarrApp],
    ) -> Vec<Deleted> {
        let prefix = self.key(kind, "");
        self.ids
            .iter()
            .filter_map(|(key, value)| Some((key.strip_prefix(&prefix)?, value.split_once(' ')?)))
            .filter(|(name, _)| {
                !existing
                    .iter()
                    .any(|a| a.spec.app == *app_type && a.name_any() == *name)
            })
            .map(|(name, (id, url))| Deleted {
                name: name.to_owned(),
                id: id.to_owned(),
                url: url.to_owned(),
            })
            .collect()
    }
}

/// The record of a registration whose app is gone.
pub(super) struct Deleted {
    pub(super) name: String,
    pub(super) id: String,
    /// The address that the operator registered.
    pub(super) url: String,
}

/// True when the companion app no longer holds the registration.
pub(super) fn is_gone(result: &Result<(), ApiError>) -> bool {
    matches!(
        result,
        Ok(()) | Err(ApiError::ApiResponse { status: 404, .. })
    )
}

/// Remove each recorded registration whose app is gone. Returns one line for each failure.
///
/// A registration that no longer has the recorded address is forgotten and kept: a user changed
/// it, or the companion app gave its id to another entry.
pub(super) async fn remove_deleted<T: ListEntries>(
    api: &T,
    kinds: Kinds,
    existing: &[ServarrApp],
    records: &mut Records<'_>,
) -> Vec<String> {
    let mut failed = Vec::new();
    for (app_type, kind) in kinds {
        let deleted = records.deleted(kind, app_type, existing);
        if deleted.is_empty() {
            continue;
        }
        let entries = match api.list_entries(kind).await {
            Ok(entries) => entries,
            Err(e) => {
                failed.push(format!("list {kind} registrations: {}", e.log_summary()));
                continue;
            }
        };
        for Deleted { name, id, url } in deleted {
            let unchanged = entries
                .iter()
                .any(|e| e.id == id && e.url.trim_end_matches('/') == url);
            if unchanged {
                info!(kind, %name, "removing the registration of a deleted app");
                let result = api.remove(kind, &id).await;
                if !is_gone(&result) {
                    if let Err(e) = result {
                        failed.push(format!("remove {kind} {name}: {}", e.log_summary()));
                    }
                    continue;
                }
            }
            records.forget(kind, &name);
        }
    }
    failed
}

/// Record the id of each registration that has the name and the address of a discovered app.
pub(super) async fn record<T: ListEntries>(
    api: &T,
    kinds: Kinds,
    discovered: &[DiscoveredApp],
    records: &mut Records<'_>,
) -> Vec<String> {
    let mut failed = Vec::new();
    for (app_type, kind) in kinds {
        let apps: Vec<&DiscoveredApp> = discovered
            .iter()
            .filter(|a| a.app_type == *app_type)
            .collect();
        if apps.is_empty() {
            continue;
        }
        let entries = match api.list_entries(kind).await {
            Ok(entries) => entries,
            Err(e) => {
                failed.push(format!("list {kind} registrations: {}", e.log_summary()));
                continue;
            }
        };
        for app in apps {
            let url = app.base_url();
            let held = entries.iter().find(|entry| {
                entry.name == app.name
                    && entry.url.trim_end_matches('/') == url.trim_end_matches('/')
            });
            if let Some(entry) = held {
                records.insert(kind, &app.name, &entry.id, &entry.url);
            }
        }
    }
    failed
}

#[cfg(test)]
#[path = "registrations_tests.rs"]
mod tests;
