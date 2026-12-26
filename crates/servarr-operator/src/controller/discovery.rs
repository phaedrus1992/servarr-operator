//! Discovery of the apps in a namespace.

use super::*;

/// A discovered *arr app in the namespace with its service URL and API key.
#[derive(Debug)]
pub(crate) struct DiscoveredApp {
    pub(super) name: String,
    /// The Kubernetes UID of the app. The Houndarr adoption path keys its
    /// registration mapping on this UID, so it stays stable across a rename (#924).
    pub(super) uid: String,
    pub(super) app_type: AppType,
    /// Hostname component (e.g. `"sonarr.default.svc"`).
    pub(super) host: String,
    /// Port component, matching the `i32` type used by `ServicePort.port`.
    pub(super) port: i32,
    pub(super) api_key: String,
    pub(super) instance: Option<String>,
}

impl DiscoveredApp {
    /// Compute the base URL from host and port components.
    /// Issue #14: Compute on demand instead of storing redundantly.
    pub(super) fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }
}

/// The Sonarr, Radarr, and Lidarr apps whose API key the operator could not read.
pub(super) fn unreadable_arr_apps(unreadable: &[(AppType, String, String)]) -> Vec<String> {
    unreadable
        .iter()
        .filter(|(kind, ..)| matches!(kind, AppType::Sonarr | AppType::Radarr | AppType::Lidarr))
        .map(|(kind, name, cause)| {
            format!("{kind} {name}: cannot read the API key Secret: {cause}")
        })
        .collect()
}

/// The order in which a sync picks from the instances of a kind, when its target holds one.
///
/// An app with no `spec.instance` is first, and the rest are in the order of their names.
pub(super) fn primary_first(a: &ServarrApp) -> (bool, String) {
    (a.spec.instance.is_some(), a.name_any())
}

/// The primary app of a kind, and the names of the others.
pub(super) fn pick_primary(
    apps: Vec<ServarrApp>,
    kind: AppType,
) -> (Option<ServarrApp>, Vec<String>) {
    // An app in deletion still has its finalizer, and it must not take new settings.
    let mut found: Vec<ServarrApp> = apps
        .into_iter()
        .filter(|a| a.spec.app == kind && a.metadata.deletion_timestamp.is_none())
        .collect();
    found.sort_by_key(primary_first);
    let mut found = found.into_iter();
    let primary = found.next();
    (primary, found.map(|a| a.name_any()).collect())
}

/// Add the skipped apps to the message of a failed sync.
pub(super) fn with_skipped_suffix(message: String, skipped: &[String]) -> String {
    if skipped.is_empty() {
        return message;
    }
    format!("{message}. Skipped: {}", skipped.join(", "))
}

/// Result of a namespace discovery pass.
#[derive(Debug, Default)]
pub(super) struct Discovery {
    pub(super) apps: Vec<DiscoveredApp>,
    /// Apps that have an `apiKeySecret` which the operator could not read.
    pub(super) unreadable: Vec<(AppType, String, String)>,
    /// Names of sync-eligible apps that carry no `apiKeySecret`.
    /// A keyless app cannot be synced, so a sync that auto-removes stale
    /// registrations must not treat it as a vanished app.
    pub(super) keyless: Vec<(AppType, String)>,
    /// The primary app of each kind, by `primary_first`, with or without a readable key.
    pub(super) primaries: Vec<(AppType, String)>,
}

pub(super) async fn discover_apps(
    client: &Client,
    namespace: &str,
) -> Result<Discovery, TenantSafeMessage> {
    use kube::api::ListParams;

    let api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    let apps = api.list(&ListParams::default()).await.map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to list ServarrApps: {}",
            kube_err_public_summary(&e)
        ))
    })?;

    let mut discovered = Vec::new();
    let mut unreadable = Vec::new();
    let mut keyless = Vec::new();
    let mut primaries: Vec<(AppType, String)> = Vec::new();
    let mut apps = apps.items;
    apps.sort_by_key(primary_first);
    for app in &apps {
        // A deleted app must not be registered again while its cleanup retries.
        if app.metadata.deletion_timestamp.is_some() {
            continue;
        }
        if !primaries.iter().any(|(kind, _)| *kind == app.spec.app) {
            primaries.push((app.spec.app.clone(), app.name_any()));
        }

        // Discover Servarr apps and request coordinators that expose an
        // operator-managed API key. Plex is excluded: it uses plex.tv account
        // auth, so it has no api_key_secret and would always be skipped below.
        if !matches!(
            app.spec.app,
            AppType::Sonarr
                | AppType::Radarr
                | AppType::Lidarr
                | AppType::Seerr
                | AppType::Tautulli
        ) {
            continue;
        }

        let secret_name = match app.spec.api_key_secret.as_deref() {
            Some(s) => s,
            None => {
                keyless.push((app.spec.app.clone(), app.name_any()));
                continue;
            }
        };

        let api_key = match servarr_api::read_secret_key(client, namespace, secret_name, "api-key")
            .await
        {
            Ok(k) => k,
            Err(e) => {
                warn!(app = %app.name_any(), error = %e.log_summary(), "skipping app: failed to read API key");
                unreadable.push((app.spec.app.clone(), app.name_any(), e.public_summary()));
                continue;
            }
        };

        let app_name = servarr_resources::common::service_name(app);
        let defaults = servarr_crds::AppDefaults::try_for_app(&app.spec.app)
            .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
        let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
        let port = svc_spec.url_port();
        let host = format!("{app_name}.{namespace}.svc");

        discovered.push(DiscoveredApp {
            name: app.name_any(),
            uid: app.uid().map(|u| u.to_string()).unwrap_or_default(),
            app_type: app.spec.app.clone(),
            host,
            port,
            api_key,
            instance: app.spec.instance.clone(),
        });
    }

    Ok(Discovery {
        apps: discovered,
        unreadable,
        keyless,
        primaries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, kind: &str, instance: Option<&str>) -> ServarrApp {
        serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": name },
            "spec": { "app": kind, "instance": instance }
        }))
        .expect("app")
    }

    #[test]
    fn the_primary_app_has_no_instance_then_the_first_name() {
        let apps = vec![
            app("a-4k", "Jellyfin", Some("4k")),
            app("c", "Jellyfin", None),
            app("b", "Jellyfin", None),
            app("a", "Plex", None),
        ];

        let (primary, others) = pick_primary(apps, AppType::Jellyfin);

        assert_eq!(primary.map(|a| a.name_any()).as_deref(), Some("b"));
        assert_eq!(others, ["c", "a-4k"]);
    }

    proptest::proptest! {
        #[test]
        fn the_primary_is_the_smallest_and_no_app_is_lost(
            instances in proptest::collection::vec(proptest::bool::ANY, 0..6)
        ) {
            let apps: Vec<ServarrApp> = instances
                .iter()
                .enumerate()
                .map(|(i, named)| app(&format!("a{i}"), "Jellyfin", named.then_some("x")))
                .collect();

            let (primary, others) = pick_primary(apps.clone(), AppType::Jellyfin);

            proptest::prop_assert_eq!(primary.is_none(), apps.is_empty());
            if let Some(primary) = primary {
                let smallest = apps.iter().map(primary_first).min();
                proptest::prop_assert_eq!(Some(primary_first(&primary)), smallest);
                proptest::prop_assert_eq!(others.len() + 1, apps.len());
                proptest::prop_assert!(!others.contains(&primary.name_any()));
            }
        }
    }

    #[test]
    fn an_app_in_deletion_is_not_the_primary() {
        let mut deleted = app("a", "Sonarr", None);
        deleted.metadata.deletion_timestamp =
            serde_json::from_value(serde_json::json!("2026-01-01T00:00:00Z")).expect("time");

        let (primary, skipped) =
            pick_primary(vec![deleted, app("b", "Sonarr", None)], AppType::Sonarr);

        assert_eq!(primary.map(|a| a.name_any()).as_deref(), Some("b"));
        assert!(skipped.is_empty());
    }

    #[tokio::test]
    async fn discovery_takes_the_next_app_when_the_first_is_in_deletion() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
        let server = MockServer::start().await;
        let mut deleted = app("a", "Sonarr", None);
        deleted.metadata.deletion_timestamp =
            serde_json::from_value(serde_json::json!("2026-01-01T00:00:00Z")).expect("time");
        let list = serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrAppList",
            "metadata": {}, "items": [deleted, app("b", "Sonarr", None)]
        });
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(list))
            .mount(&server)
            .await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;

        let found = discover_apps(&client, "test").await.expect("discovery");

        assert_eq!(found.primaries, [(AppType::Sonarr, "b".to_owned())]);
        assert_eq!(found.keyless, [(AppType::Sonarr, "b".to_owned())]);
    }
}
