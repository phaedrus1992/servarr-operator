//! Registration of *arr apps into the companion apps Cleanuparr and Houndarr (#776, #789).

use kube::{Client, ResourceExt};
use servarr_api::{HoundarrSearchModes, TenantSafeMessage};
use servarr_crds::HoundarrSonarrSearchMode;
use servarr_crds::{AppType, ServarrApp};
use tracing::{error, info, warn};

use super::cleanuparr_downloads::sync_download_clients;
use super::{DiscoveredApp, discover_apps};

/// The *arr kinds a companion app accepts, paired with the `AppType` discovery filter.
type Kinds = &'static [(AppType, &'static str)];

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
    pub(super) failed: Vec<String>,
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
    let unreadable = unreadable_names(CLEANUPARR_KINDS, &discovery.unreadable);
    let failures = counts.failures + u32::try_from(unreadable.len()).unwrap_or(u32::MAX);
    let failed: Vec<String> = counts.failed.iter().cloned().chain(unreadable).collect();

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
    base_url_override: Option<&str>,
) -> Result<Vec<String>, TenantSafeMessage> {
    let houndarr_name = houndarr.name_any();
    let ns = houndarr.namespace().unwrap_or_else(|| "default".into());

    let creds_secret = houndarr.spec.houndarr_admin_secret().ok_or_else(|| {
        TenantSafeMessage::new(
            "houndarrSync is enabled but no admin credentials Secret is set; \
             set spec.adminCredentials.secretName",
        )
    })?;
    let username = servarr_api::read_secret_key(client, &ns, creds_secret, "username")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Houndarr admin username: {}",
                e.public_summary()
            ))
        })?;
    let password = servarr_api::read_secret_key(client, &ns, creds_secret, "password")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Houndarr admin password: {}",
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
    let houndarr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{houndarr_app_name}.{ns}.svc:{port}"));

    let houndarr_client = servarr_api::HoundarrClient::new(&houndarr_url, &username, &password)
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!("failed to log in to Houndarr: {}", e.log_summary()))
        })?
        .with_search_modes(search_modes(houndarr));

    let discovery = discover_apps(client, target_ns).await?;
    let unmanaged =
        super::houndarr_adopt::adopt_existing(client, houndarr, &houndarr_client, &discovery.apps)
            .await?;

    info!(houndarr = %houndarr_name,
        unmanaged_count = unmanaged.len(),
        "Houndarr sync complete");

    Ok(unmanaged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use servarr_api::{CleanuparrClient, CrossAppSync};
    use wiremock::matchers::{body_partial_json, method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn discovered(name: &str, app_type: AppType) -> DiscoveredApp {
        DiscoveredApp {
            name: name.into(),
            uid: format!("uid-{name}"),
            app_type,
            host: format!("{name}.media.svc"),
            port: 8686,
            api_key: "key".into(),
            instance: None,
        }
    }

    async fn cleanuparr_with_empty_lists(server: &MockServer) -> CleanuparrClient {
        Mock::given(method("GET"))
            .and(path_regex("^/api/configuration/[a-z]+$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
            .mount(server)
            .await;
        CleanuparrClient::new(&server.uri(), "key").expect("client")
    }

    #[tokio::test]
    async fn cleanuparr_registers_each_lidarr_instance() {
        let server = MockServer::start().await;
        let client = cleanuparr_with_empty_lists(&server).await;
        Mock::given(method("POST"))
            .and(path("/api/configuration/lidarr/instances"))
            .and(body_partial_json(
                json!({ "type": "lidarr", "version": 1.0 }),
            ))
            .respond_with(ResponseTemplate::new(201))
            .expect(2)
            .mount(&server)
            .await;

        let apps = [
            discovered("lidarr", AppType::Lidarr),
            discovered("lidarr-flac", AppType::Lidarr),
        ];
        let counts = sync_cross_app(&client, "cleanuparr", CLEANUPARR_KINDS, &apps).await;

        assert_eq!(counts.registered.get("lidarr"), Some(&2));
        assert_eq!(counts.failures, 0);
    }

    #[tokio::test]
    async fn houndarr_kinds_never_send_lidarr() {
        let server = MockServer::start().await;
        let client = cleanuparr_with_empty_lists(&server).await;

        let apps = [discovered("lidarr", AppType::Lidarr)];
        sync_cross_app(&client, "houndarr", HOUNDARR_KINDS, &apps).await;

        let requests = server.received_requests().await.expect("requests");
        assert!(requests.iter().all(|r| !r.url.path().contains("lidarr")));
    }

    /// A caller list must not drift past what its client accepts.
    #[tokio::test]
    async fn cleanuparr_accepts_every_kind_in_its_list() {
        let server = MockServer::start().await;
        let client = cleanuparr_with_empty_lists(&server).await;
        for (_, kind) in CLEANUPARR_KINDS {
            client.list_registered(kind).await.expect("accepted kind");
        }
    }

    #[test]
    fn a_failure_message_names_the_instances_and_counts_the_rest() {
        let failed: Vec<String> = (1..=7).map(|i| format!("sonarr s{i}: timeout")).collect();
        let message = failure_message(7, "Houndarr", &failed);
        assert!(message.starts_with("7 app(s) failed to sync into Houndarr: sonarr s1: timeout"));
        assert!(
            message.ends_with("sonarr s5: timeout and 2 more"),
            "{message}"
        );
        assert!(failure_message(1, "Houndarr", &[]).ends_with("see the operator log"));
    }

    #[test]
    fn unreadable_names_include_only_the_kinds_of_the_caller() {
        let unreadable = [
            (AppType::Lidarr, "lidarr".to_string(), "403".to_string()),
            (AppType::Seerr, "seerr".to_string(), "403".to_string()),
        ];
        assert_eq!(unreadable_names(CLEANUPARR_KINDS, &unreadable).len(), 1);
        assert!(unreadable_names(HOUNDARR_KINDS, &unreadable).is_empty());
    }

    fn companion(name: &str, app_type: AppType) -> ServarrApp {
        let mut app = ServarrApp::new(
            name,
            servarr_crds::ServarrAppSpec {
                app: app_type,
                ..Default::default()
            },
        );
        app.metadata.namespace = Some("media".into());
        app.metadata.uid = Some(format!("uid-{name}"));
        app
    }

    async fn mount(server: &MockServer, verb: &str, route: &str, body: serde_json::Value) {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    async fn mount_secret(server: &MockServer, name: &str) {
        // "dmFsdWU=" is "value" in base64.
        mount(
            server,
            "GET",
            &format!("/api/v1/namespaces/media/secrets/{name}"),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": name },
                "data": { "api-key": "dmFsdWU=", "username": "dmFsdWU=", "password": "dmFsdWU=" },
            }),
        )
        .await;
    }

    /// Mount one Sonarr app with a readable key, and one Lidarr app whose Secret is absent.
    async fn mount_apps(server: &MockServer) {
        let mut sonarr = companion("sonarr", AppType::Sonarr);
        sonarr.spec.api_key_secret = Some("sonarr-key".into());
        let mut lidarr = companion("lidarr", AppType::Lidarr);
        lidarr.spec.api_key_secret = Some("absent".into());
        mount(
            server,
            "GET",
            "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps",
            json!({
                "apiVersion": "v1", "kind": "List", "metadata": {}, "items": [sonarr, lidarr],
            }),
        )
        .await;
        mount_secret(server, "sonarr-key").await;
    }

    #[tokio::test]
    async fn cleanuparr_sync_registers_what_it_can_and_reports_the_rest() {
        let server = MockServer::start().await;
        cleanuparr_with_empty_lists(&server).await;
        mount_apps(&server).await;
        mount_secret(&server, "cleanuparr-key").await;
        Mock::given(method("POST"))
            .and(path("/api/configuration/sonarr/instances"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&server)
            .await;
        let mut cleanuparr = companion("cleanuparr", AppType::Cleanuparr);
        cleanuparr.spec.api_key_secret = Some("cleanuparr-key".into());
        let client = crate::testutils::build_mock_client(&server.uri()).await;

        let error = sync_cleanuparr_apps(&client, &cleanuparr, "media", Some(&server.uri()))
            .await
            .expect_err("the Lidarr Secret is unreadable");

        assert!(error.as_ref().starts_with("1 app(s) failed"), "{error:?}");
    }

    /// A Houndarr app with sync enabled and a legacy admin-credentials Secret.
    fn houndarr_app() -> ServarrApp {
        let mut app = companion("houndarr", AppType::Houndarr);
        app.spec.houndarr_sync = Some(servarr_crds::HoundarrSyncSpec {
            enabled: true,
            admin_credentials_secret: Some("houndarr-admin".into()),
            ..Default::default()
        });
        app
    }

    async fn mount_houndarr_login(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/login"))
            .respond_with(
                ResponseTemplate::new(303)
                    .insert_header("Location", "/")
                    .append_header("Set-Cookie", "houndarr_session=sess; Path=/; HttpOnly")
                    .append_header("Set-Cookie", "houndarr_csrf=csrf; Path=/"),
            )
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn houndarr_sync_logs_in_and_reports_no_unmanaged_apps() {
        let server = MockServer::start().await;
        mount_secret(&server, "houndarr-admin").await;
        // Discovery finds no *arr apps, so adoption has nothing to register.
        mount(
            &server,
            "GET",
            "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps",
            json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": [] }),
        )
        .await;
        // The registration ConfigMap is absent, so the mapping starts empty.
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/media/configmaps"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "kind": "Status", "apiVersion": "v1", "status": "Failure",
                "reason": "NotFound", "code": 404,
            })))
            .mount(&server)
            .await;
        mount_houndarr_login(&server).await;
        // Houndarr reports no instances, so there is nothing to adopt or update.
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "instances": [] })))
            .mount(&server)
            .await;

        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let unmanaged = sync_houndarr_apps(&client, &houndarr_app(), "media", Some(&server.uri()))
            .await
            .expect("sync ok");
        assert!(unmanaged.is_empty());
    }

    #[tokio::test]
    async fn houndarr_sync_reports_missing_admin_credentials() {
        let server = MockServer::start().await;
        let mut app = companion("houndarr", AppType::Houndarr);
        app.spec.houndarr_sync = Some(servarr_crds::HoundarrSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let client = crate::testutils::build_mock_client(&server.uri()).await;

        let error = sync_houndarr_apps(&client, &app, "media", Some(&server.uri()))
            .await
            .expect_err("no admin credentials Secret is set");
        assert!(
            error.as_ref().contains("admin credentials Secret"),
            "{error:?}"
        );
    }
}
