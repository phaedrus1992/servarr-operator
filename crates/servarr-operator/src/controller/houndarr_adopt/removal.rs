//! Remove the Houndarr instance of a deleted app. The registration map says which instances the
//! operator manages, so an instance that a user added stays.

use super::registration_map::{RegistrationMap, read_map, write_map};
use crate::controller::cross_app::made_by_operator;
use crate::controller::registrations::is_gone;
use kube::{Client, ResourceExt};
use servarr_api::{ApiError, CrossAppSync, HoundarrClient};
use servarr_crds::ServarrApp;
use tracing::info;

/// The UIDs of the mapped instances whose app is gone from `namespace`.
///
/// An app that a user deleted and made again has a new UID and the same Service, so its instance
/// stays for the adoption to take.
fn deleted_uids(map: &RegistrationMap, existing: &[ServarrApp], namespace: &str) -> Vec<String> {
    map.entries
        .keys()
        .filter(|uid| !existing.iter().any(|a| a.uid().as_ref() == Some(*uid)))
        .filter(|uid| {
            let Some(host) = map.urls.get(*uid).and_then(|url| host_of(url)) else {
                return false;
            };
            made_by_operator(host, namespace)
                && !existing.iter().any(|a| {
                    let service = servarr_resources::common::service_name(a);
                    host == format!("{service}.{namespace}.svc")
                })
        })
        .cloned()
        .collect()
}

fn host_of(url: &str) -> Option<&str> {
    url.split_once("://")?.1.split([':', '/', '?', '#']).next()
}

/// Remove each mapped instance whose app is gone. Returns one line for each failure.
pub(in crate::controller) async fn remove_deleted(
    client: &Client,
    houndarr_app: &ServarrApp,
    houndarr: &HoundarrClient,
    existing: &[ServarrApp],
    namespace: &str,
) -> Vec<String> {
    let mut map = match read_map(client, houndarr_app).await {
        Ok(map) => map,
        Err(e) => return vec![e],
    };
    let mut failed = Vec::new();
    let mut changed = false;
    for uid in deleted_uids(&map, existing, namespace) {
        let Some(&id) = map.entries.get(&uid) else {
            continue;
        };
        // A user can change the instance, and a new database gives the id to another one.
        let unchanged = match houndarr.get_instance_form(id).await {
            Ok(form) => map
                .urls
                .get(&uid)
                .is_some_and(|url| form.identity().2 == url),
            Err(ApiError::ApiResponse { status: 404, .. }) => false,
            Err(e) => {
                failed.push(format!("read instance {id}: {}", e.log_summary()));
                continue;
            }
        };
        if unchanged {
            info!(id, "removing the Houndarr instance of a deleted app");
            // Houndarr has one instance route for every kind.
            let result = houndarr.remove("sonarr", &id.to_string()).await;
            if !is_gone(&result) {
                if let Err(e) = result {
                    failed.push(format!("remove instance {id}: {}", e.log_summary()));
                }
                continue;
            }
        }
        map.entries.remove(&uid);
        map.urls.remove(&uid);
        changed = true;
    }
    if changed && let Err(e) = write_map(client, houndarr_app, &map).await {
        failed.push(e);
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, uid: &str) -> ServarrApp {
        serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": name, "namespace": "media", "uid": uid },
            "spec": { "app": "Sonarr" }
        }))
        .expect("app")
    }

    #[test]
    fn only_a_mapped_instance_of_a_deleted_app_is_removed() {
        let mut map = RegistrationMap::default();
        for (uid, url) in [
            ("live", "http://live.media.svc:8989"),
            ("gone", "http://gone.media.svc:8989"),
            ("remade-old", "http://remade.media.svc:8989"),
            ("outside", "http://192.168.1.5:8989"),
        ] {
            map.entries.insert(uid.into(), 1);
            map.urls.insert(uid.into(), url.into());
        }
        let existing = [app("live", "live"), app("remade", "remade-new")];

        assert_eq!(deleted_uids(&map, &existing, "media"), ["gone"]);
    }
}
