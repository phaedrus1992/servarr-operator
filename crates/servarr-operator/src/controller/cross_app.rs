//! Registration of *arr apps into the companion apps Cleanuparr and Houndarr (#776, #789).

use super::houndarr_login::{self, Reach};
use kube::{Client, ResourceExt};
use servarr_api::{HoundarrSearchModes, TenantSafeMessage};
use servarr_crds::HoundarrSonarrSearchMode;
use servarr_crds::{AppType, ServarrApp};
use tracing::{error, info, warn};

use super::cleanuparr_downloads::sync_download_clients;
use super::registrations::{self, Records};
use super::{DiscoveredApp, discover_apps};

/// The *arr kinds a companion app accepts, paired with the `AppType` discovery filter.
pub(super) type Kinds = &'static [(AppType, &'static str)];

const CLEANUPARR_KINDS: Kinds = &[
    (AppType::Sonarr, "sonarr"),
    (AppType::Radarr, "radarr"),
    (AppType::Lidarr, "lidarr"),
];

pub(super) const HOUNDARR_KINDS: Kinds =
    &[(AppType::Sonarr, "sonarr"), (AppType::Radarr, "radarr")];

/// Outcome of [`sync_cross_app`]: how many instances were newly registered per
/// *arr kind, and how many operations (list or register) failed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct SyncCounts {
    pub(super) registered: std::collections::HashMap<&'static str, u32>,
    pub(super) failures: u32,
    /// One entry per failure, with the kind, the instance, and a cause that a tenant may see.
    failed: Vec<String>,
}

/// Log a failed registration change and keep it for the condition message.
pub(super) fn record_failure(
    failed: &mut Vec<String>,
    action: &str,
    name: &str,
    error: Option<servarr_api::ApiError>,
) {
    if let Some(error) = error {
        let summary = error.log_summary();
        warn!(app = %name, error = %summary, "failed to {action}");
        failed.push(format!("{action} {name}: {summary}"));
    }
}

/// The names that one condition message lists.
const NAMED_FAILURES: usize = 5;

/// The condition message for a sync that failed, so a tenant sees which instance failed.
pub(super) fn failure_message(failures: u32, target: &str, failed: &[String]) -> String {
    let named: Vec<&str> = failed
        .iter()
        .take(NAMED_FAILURES)
        .map(String::as_str)
        .collect();
    let list = match (
        named.is_empty(),
        failed.len().saturating_sub(NAMED_FAILURES),
    ) {
        (true, _) => "see the operator log".to_string(),
        (false, 0) => named.join("; "),
        (false, more) => format!("{} and {more} more", named.join("; ")),
    };
    format!("{failures} app(s) failed to sync into {target}: {list}")
}

/// List-then-register the *arr instances discovered in the target namespace
/// into a companion app implementing [`servarr_api::CrossAppSync`].
///
/// Extracted from Maintainerr's original Sonarr/Radarr sync logic (#776) so
/// Cleanuparr and Houndarr share the same idempotent list-then-add behavior:
/// existing registrations are listed first via `list_registered` and
/// already-registered names are skipped, so repeated reconciles don't
/// accumulate duplicates.
///
/// A `list_registered` failure for one kind aborts registration attempts for
/// *that kind only* (to avoid duplicate registrations on a transient error) —
/// it does not abort the other kinds. A `register` failure for one instance is
/// logged and counted but does not abort the rest of the sweep.
pub(super) async fn sync_cross_app<T: servarr_api::CrossAppSync>(
    client: &T,
    app_name: &str,
    kinds: Kinds,
    discovered: &[DiscoveredApp],
) -> SyncCounts {
    let mut counts = SyncCounts::default();
    for (app_type, kind) in kinds {
        let existing: std::collections::HashSet<String> = match client.list_registered(kind).await {
            Ok(names) => names.into_iter().collect(),
            Err(e) => {
                let summary = e.log_summary();
                error!(app_name, kind, error = %summary,
                    "failed to list existing {kind} instances; skipping {kind} registration to prevent duplicates");
                counts.failures += 1;
                counts.failed.push(format!("{kind} list: {summary}"));
                continue;
            }
        };
        for discovered_app in discovered.iter().filter(|a| &a.app_type == app_type) {
            if existing.contains(&discovered_app.name) {
                continue;
            }
            let instance = servarr_api::RegisteredArrInstance {
                name: discovered_app.name.clone(),
                base_url: discovered_app.base_url(),
                api_key: discovered_app.api_key.clone(),
            };
            match client.register(kind, &instance).await {
                Ok(()) => {
                    *counts.registered.entry(kind).or_default() += 1;
                }
                Err(e) => {
                    warn!(app_name, kind, instance = %discovered_app.name, error = %e.log_summary(),
                        "failed to register {kind} instance");
                    counts.failures += 1;
                    let name = &discovered_app.name;
                    counts
                        .failed
                        .push(format!("{kind} {name}: {}", e.log_summary()));
                }
            }
        }
    }
    counts
}

fn sonarr_mode(mode: HoundarrSonarrSearchMode) -> &'static str {
    match mode {
        HoundarrSonarrSearchMode::Episode => "episode",
        HoundarrSonarrSearchMode::SeasonContext => "season_context",
    }
}

fn search_modes(houndarr: &ServarrApp) -> HoundarrSearchModes {
    houndarr
        .spec
        .houndarr_sync
        .as_ref()
        .and_then(|sync| sync.search_defaults.as_ref())
        .map_or_else(HoundarrSearchModes::default, |defaults| {
            HoundarrSearchModes {
                missing: defaults.missing_enabled,
                cutoff: defaults.cutoff_enabled,
                upgrade: defaults.upgrade_enabled,
                batch_size: defaults.batch_size,
                hourly_cap: defaults.hourly_cap,
                sonarr_search_mode: defaults.sonarr_search_mode.map(sonarr_mode),
            }
        })
}

/// The apps of these kinds whose API key the operator could not read. A failed read is a
/// failed registration, not an absent app.
fn unreadable_names(kinds: Kinds, unreadable: &[(AppType, String, String)]) -> Vec<String> {
    unreadable
        .iter()
        .filter_map(|(app_type, name, cause)| {
            let (_, kind) = kinds.iter().find(|(kind, _)| kind == app_type)?;
            Some(format!(
                "{kind} {name}: cannot read the API key Secret: {cause}"
            ))
        })
        .collect()
}

/// Record what Cleanuparr holds for each app, and remove what a deleted app left.
async fn keep_records(
    client: &Client,
    cleanuparr: &ServarrApp,
    target_ns: &str,
    api: &servarr_api::CleanuparrClient,
    discovered: &[DiscoveredApp],
    auto_remove: bool,
) -> Result<Vec<String>, TenantSafeMessage> {
    let mut records = Records::read(client, cleanuparr, target_ns).await?;
    let mut failed = registrations::record(api, CLEANUPARR_KINDS, discovered, &mut records).await;
    if auto_remove {
        let existing = registrations::existing_apps(client, target_ns).await?;
        failed.extend(
            registrations::remove_deleted(api, CLEANUPARR_KINDS, &existing, &mut records).await,
        );
    }
    records.save().await?;
    Ok(failed)
}

/// Sync Sonarr, Radarr, and Lidarr into Cleanuparr via its JSON `ArrConfigController` API.
///
/// Called on every reconcile when `cleanuparr_sync.enabled` is true. Reuses the
/// operator's generic `apiKeySecret` mechanism (same as Maintainerr/Seerr) —
/// Cleanuparr has no operator-managed key of its own, unlike Bazarr.
pub(super) async fn sync_cleanuparr_apps(
    client: &Client,
    cleanuparr: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let cleanuparr_name = cleanuparr.name_any();
    let ns = cleanuparr.namespace().unwrap_or_else(|| "default".into());

    let api_key_secret = cleanuparr.spec.api_key_secret.as_deref().ok_or_else(|| {
        TenantSafeMessage::new("cleanuparrSync is enabled but spec.apiKeySecret is not set")
    })?;
    let cleanuparr_key = servarr_api::read_secret_key(client, &ns, api_key_secret, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Cleanuparr API key: {}",
                e.public_summary()
            ))
        })?;

    let cleanuparr_url = super::cleanuparr_bootstrap::service_url(cleanuparr, base_url_override)?;

    let cleanuparr_client = servarr_api::CleanuparrClient::new(&cleanuparr_url, &cleanuparr_key)
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to create Cleanuparr client: {}",
                e.log_summary()
            ))
        })?;

    let discovery = discover_apps(client, target_ns).await?;
    let counts = sync_cross_app(
        &cleanuparr_client,
        &cleanuparr_name,
        CLEANUPARR_KINDS,
        &discovery.apps,
    )
    .await;
    // A failure of the records goes into the condition, and does not stop the rest of the sync.
    let auto_remove = cleanuparr
        .spec
        .cleanuparr_sync
        .as_ref()
        .and_then(|s| s.auto_remove)
        .unwrap_or(true);
    let removal_failed = keep_records(
        client,
        cleanuparr,
        target_ns,
        &cleanuparr_client,
        &discovery.apps,
        auto_remove,
    )
    .await
    .unwrap_or_else(|e| vec![e.to_string()]);
    let unreadable = unreadable_names(CLEANUPARR_KINDS, &discovery.unreadable);
    let failed: Vec<String> = removal_failed
        .into_iter()
        .chain(counts.failed.iter().cloned())
        .chain(unreadable)
        .collect();
    let failures = u32::try_from(failed.len()).unwrap_or(u32::MAX);

    let downloads = cleanuparr
        .spec
        .cleanuparr_sync
        .as_ref()
        .and_then(|sync| sync.download_clients.as_ref())
        .filter(|spec| spec.enabled);
    let download_result = match downloads {
        Some(spec) => sync_download_clients(client, cleanuparr, spec, &cleanuparr_client).await,
        None => Ok(()),
    };

    info!(cleanuparr = %cleanuparr_name,
        sonarr_registered = counts.registered.get("sonarr").copied().unwrap_or(0),
        radarr_registered = counts.registered.get("radarr").copied().unwrap_or(0),
        lidarr_registered = counts.registered.get("lidarr").copied().unwrap_or(0),
        failures, "Cleanuparr sync complete");

    // Both kinds of failure go into the condition.
    let mut errors = Vec::new();
    if failures > 0 {
        errors.push(failure_message(failures, "Cleanuparr", &failed));
    }
    if let Err(e) = download_result {
        errors.push(e.as_ref().to_string());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(TenantSafeMessage::new(errors.join("; ")))
    }
}

/// Sync Sonarr and Radarr into Houndarr via its session/CSRF-protected settings form.
///
/// Called on every reconcile when `houndarr_sync.enabled` is true. Houndarr has no
/// JSON registration API (see `HoundarrClient`), so this logs in as the admin
/// account's username/password on every reconcile rather than reusing a
/// long-lived client. The Secret comes from the generic
/// `spec.adminCredentials.secretName`, or the legacy
/// `houndarrSync.adminCredentialsSecret` when the generic reference is absent (#786).
pub(super) async fn sync_houndarr_apps(
    client: &Client,
    houndarr: &ServarrApp,
    target_ns: &str,
    reach: &Reach<'_>,
) -> Result<Vec<String>, TenantSafeMessage> {
    let houndarr_name = houndarr.name_any();
    let ns = houndarr.namespace().unwrap_or_else(|| "default".into());

    let creds_secret = houndarr.spec.houndarr_admin_secret().ok_or_else(|| {
        TenantSafeMessage::new(
            "houndarrSync is enabled but no admin credentials Secret is set; \
             set spec.adminCredentials.secretName",
        )
    })?;
    let keys = ["username", "password"];
    let account = servarr_api::read_secret_keys(client, &ns, creds_secret, keys)
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read the Houndarr admin account: {}",
                e.public_summary()
            ))
        })?;

    let houndarr_app_name = servarr_resources::common::service_name(houndarr);
    let defaults = servarr_crds::AppDefaults::try_for_app(&houndarr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = houndarr.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).ok_or_else(|| {
        TenantSafeMessage::new(
            "Houndarr service spec has no ports; check spec.service or app defaults",
        )
    })?;
    let houndarr_url = reach
        .url
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{houndarr_app_name}.{ns}.svc:{port}"));

    let houndarr_client = houndarr_login::login(houndarr, reach.holds, &houndarr_url, &account)
        .await?
        .with_search_modes(search_modes(houndarr));

    let discovery = discover_apps(client, target_ns).await?;
    let adopted =
        super::houndarr_adopt::adopt_existing(client, houndarr, &houndarr_client, &discovery.apps)
            .await;
    // Removal runs after the registration, so a failure here does not stop it.
    let mut failed = unreadable_names(HOUNDARR_KINDS, &discovery.unreadable);
    let sync = houndarr.spec.houndarr_sync.as_ref();
    if sync.and_then(|s| s.auto_remove).unwrap_or(true) {
        let existing = registrations::existing_apps(client, target_ns).await?;
        failed.extend(
            super::houndarr_adopt::remove_deleted(
                client,
                houndarr,
                &houndarr_client,
                &existing,
                target_ns,
            )
            .await,
        );
    }
    let unmanaged = match adopted {
        Ok(unmanaged) => unmanaged,
        // The message of the registration is complete, so it is not counted again.
        Err(e) if failed.is_empty() => return Err(e),
        Err(e) => {
            let count = u32::try_from(failed.len()).unwrap_or(u32::MAX);
            let rest = failure_message(count, "Houndarr", &failed);
            return Err(TenantSafeMessage::new(format!("{e}; {rest}")));
        }
    };
    if !failed.is_empty() {
        let count = u32::try_from(failed.len()).unwrap_or(u32::MAX);
        return Err(TenantSafeMessage::new(failure_message(
            count, "Houndarr", &failed,
        )));
    }

    info!(houndarr = %houndarr_name,
        unmanaged_count = unmanaged.len(),
        "Houndarr sync complete");

    Ok(unmanaged)
}

/// True when the operator can have made an entry with this host: a Service of `namespace`.
/// Every other entry is one that a user added, and auto-remove keeps it.
pub(super) fn made_by_operator(hostname: &str, namespace: &str) -> bool {
    hostname
        .strip_suffix(&format!(".{namespace}.svc"))
        .is_some_and(|name| !name.is_empty())
}

/// True when the host of `url` is a Service of `namespace`.
pub(super) fn url_is_from_operator(url: &str, namespace: &str) -> bool {
    url.split_once("://")
        .and_then(|(_, rest)| rest.split([':', '/', '?', '#']).next())
        .is_some_and(|host| made_by_operator(host, namespace))
}

#[cfg(test)]
mod ownership_tests {
    use super::made_by_operator;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_service_of_the_namespace_is_from_the_operator(
            name in "[a-z][a-z0-9-]{0,20}",
            namespace in "[a-z][a-z0-9-]{0,20}",
        ) {
            let service = format!("{name}.{namespace}.svc");
            prop_assert!(made_by_operator(&service, &namespace));
            prop_assert!(!made_by_operator(&name, &namespace));
            let outside = format!("{service}.example.com");
            prop_assert!(!made_by_operator(&outside, &namespace));
            let other = format!("x{namespace}");
            prop_assert!(!made_by_operator(&service, &other));
        }
    }

    #[test]
    fn a_query_or_a_fragment_is_not_part_of_the_host() {
        for url in [
            "http://198.51.100.7?x.media.svc",
            "http://198.51.100.7#x.media.svc",
            "http://198.51.100.7/x.media.svc",
            "sonarr.media.svc:8989",
        ] {
            assert!(!super::url_is_from_operator(url, "media"), "{url}");
        }
        assert!(super::url_is_from_operator(
            "http://sonarr.media.svc:8989/x",
            "media"
        ));
    }

    proptest! {
        #[test]
        fn the_port_and_the_path_do_not_change_the_owner(port in 1u16.., path in "[a-z/]{0,12}") {
            let url = format!("http://sonarr.media.svc:{port}/{path}");
            prop_assert!(super::url_is_from_operator(&url, "media"));
        }
    }
}

#[cfg(test)]
#[path = "cross_app_tests.rs"]
mod tests;
