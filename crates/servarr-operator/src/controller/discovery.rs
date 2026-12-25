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
    for app in &apps {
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
        let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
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
    })
}
