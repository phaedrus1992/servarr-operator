//! Sync Sonarr and Radarr into Bazarr.

use super::*;
use servarr_api::{ApiError, BazarrClient};

/// Sync Bazarr's Sonarr/Radarr integration via POST /api/system/settings.
///
/// Called on every reconcile when `bazarr_sync.enabled` is true.
///
/// # Errors
///
/// Returns the first failure. The other writes still run.
pub(super) async fn sync_bazarr_apps(
    client: &Client,
    bazarr: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let bazarr_client = bazarr_client(client, bazarr, base_url_override).await?;
    let found = discover_apps(client, target_ns).await?;
    let mut errors = FirstError::default();

    // An app that Bazarr needs and the operator cannot read is not a successful sync.
    if let Some(message) = unreadable_arr(&found) {
        errors.keep(message);
    }
    for app in &found.apps {
        configure(&bazarr_client, &bazarr.name_any(), app, &mut errors).await;
    }
    let auto_remove = bazarr
        .spec
        .bazarr_sync
        .as_ref()
        .is_none_or(|s| s.auto_remove);
    if auto_remove {
        disable_vanished(&bazarr_client, &bazarr.name_any(), &found, &mut errors).await;
    }
    errors.into_result()
}

fn unreadable_arr(found: &Discovery) -> Option<String> {
    found
        .unreadable
        .iter()
        .find(|(t, ..)| matches!(t, AppType::Sonarr | AppType::Radarr))
        .map(|(_, name, _)| format!("cannot read the API key Secret of {name}"))
}

#[derive(Default)]
struct FirstError(Option<TenantSafeMessage>);

impl FirstError {
    fn keep(&mut self, message: String) {
        self.0
            .get_or_insert_with(|| TenantSafeMessage::new(message));
    }

    fn into_result(self) -> Result<(), TenantSafeMessage> {
        self.0.map_or(Ok(()), Err)
    }
}

/// A client with the operator-managed API key of Bazarr.
async fn bazarr_client(
    client: &Client,
    bazarr: &ServarrApp,
    base_url_override: Option<&str>,
) -> Result<BazarrClient, TenantSafeMessage> {
    let ns = bazarr.namespace().unwrap_or_else(|| "default".into());
    let secret = servarr_resources::common::child_name(bazarr, "api-key");
    let key = servarr_api::read_secret_key(client, &ns, &secret, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Bazarr API key: {}",
                e.public_summary()
            ))
        })?;
    let url = match base_url_override {
        Some(url) => url.to_owned(),
        None => {
            let defaults = servarr_crds::AppDefaults::try_for_app(&bazarr.spec.app)
                .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
            let service = bazarr.spec.service.as_ref().unwrap_or(&defaults.service);
            let port = service.ports.first().map_or(80, |p| p.port);
            let name = servarr_resources::common::service_name(bazarr);
            format!("http://{name}.{ns}.svc:{port}")
        }
    };
    BazarrClient::new(&url, &key).map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to create Bazarr client: {}",
            e.log_summary()
        ))
    })
}

async fn configure(
    bazarr: &BazarrClient,
    bazarr_name: &str,
    app: &DiscoveredApp,
    errors: &mut FirstError,
) {
    let step = match app.app_type {
        AppType::Sonarr => "configure_sonarr",
        AppType::Radarr => "configure_radarr",
        _ => return,
    };
    info!(bazarr = %bazarr_name, app = %app.name, step, "syncing an app into Bazarr");
    let result = if app.app_type == AppType::Sonarr {
        bazarr
            .configure_sonarr(&app.host, app.port, &app.api_key)
            .await
    } else {
        bazarr
            .configure_radarr(&app.host, app.port, &app.api_key)
            .await
    };
    if let Err(e) = result {
        let summary = e.log_summary();
        warn!(bazarr = %bazarr_name, app = %app.name, step, error = %summary,
            "failed to configure an app in Bazarr");
        errors.keep(format!("{step}({}) failed: {summary}", app.name));
    }
}

/// Whether the namespace has an app of this kind, with or without a readable API key.
fn exists(found: &Discovery, kind: AppType) -> bool {
    found.apps.iter().any(|a| a.app_type == kind)
        || found.unreadable.iter().any(|(t, ..)| *t == kind)
        || found.keyless.iter().any(|(t, ..)| *t == kind)
}

/// Turn off the integration of a kind that no app in the namespace has.
///
/// An app with an unreadable or missing Secret still exists, so it keeps its integration.
async fn disable_vanished(
    bazarr: &BazarrClient,
    bazarr_name: &str,
    found: &Discovery,
    errors: &mut FirstError,
) {
    if !exists(found, AppType::Sonarr) {
        keep_failure(
            bazarr.disable_sonarr().await,
            "disable_sonarr",
            bazarr_name,
            errors,
        );
    }
    if !exists(found, AppType::Radarr) {
        keep_failure(
            bazarr.disable_radarr().await,
            "disable_radarr",
            bazarr_name,
            errors,
        );
    }
}

fn keep_failure(
    result: Result<(), ApiError>,
    step: &str,
    bazarr_name: &str,
    errors: &mut FirstError,
) {
    if let Err(e) = result {
        let summary = e.log_summary();
        warn!(bazarr = %bazarr_name, step, error = %summary, "failed to turn off an app in Bazarr");
        errors.keep(format!("{step} failed: {summary}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing() -> Discovery {
        Discovery {
            apps: Vec::new(),
            unreadable: Vec::new(),
            keyless: Vec::new(),
        }
    }

    #[test]
    fn an_app_without_a_usable_key_keeps_its_integration() {
        let mut found = nothing();
        assert!(!exists(&found, AppType::Sonarr));
        found.keyless.push((AppType::Sonarr, "a".to_string()));
        assert!(exists(&found, AppType::Sonarr));
        found
            .unreadable
            .push((AppType::Radarr, "b".to_string(), "denied".to_string()));
        assert!(exists(&found, AppType::Radarr));
    }

    #[test]
    fn an_unreadable_arr_secret_is_an_error() {
        let mut found = nothing();
        found
            .unreadable
            .push((AppType::Seerr, "s".to_string(), "denied".to_string()));
        assert_eq!(unreadable_arr(&found), None);
        found
            .unreadable
            .push((AppType::Radarr, "movies".to_string(), "denied".to_string()));
        assert_eq!(
            unreadable_arr(&found).as_deref(),
            Some("cannot read the API key Secret of movies")
        );
    }
}
