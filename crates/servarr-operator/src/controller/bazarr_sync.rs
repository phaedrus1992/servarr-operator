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
    let unreadable = found
        .unreadable
        .iter()
        .find(|(t, ..)| matches!(t, AppType::Sonarr | AppType::Radarr));
    if let Some((_, name, _)) = unreadable {
        errors.keep(format!("cannot read the API key Secret of {name}"));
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
    let (step, result): (&str, Result<(), ApiError>) = match app.app_type {
        AppType::Sonarr => (
            "configure_sonarr",
            bazarr
                .configure_sonarr(&app.host, app.port, &app.api_key)
                .await,
        ),
        AppType::Radarr => (
            "configure_radarr",
            bazarr
                .configure_radarr(&app.host, app.port, &app.api_key)
                .await,
        ),
        _ => return,
    };
    if let Err(e) = result {
        let summary = e.log_summary();
        warn!(bazarr = %bazarr_name, app = %app.name, step, error = %summary,
            "failed to configure an app in Bazarr");
        errors.keep(format!("{step}({}) failed: {summary}", app.name));
    }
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
    let exists = |kind: AppType| {
        found.apps.iter().any(|a| a.app_type == kind)
            || found.unreadable.iter().any(|(t, ..)| *t == kind)
            || found.keyless.iter().any(|(t, ..)| *t == kind)
    };
    if !exists(AppType::Sonarr) {
        keep_failure(
            bazarr.disable_sonarr().await,
            "disable_sonarr",
            bazarr_name,
            errors,
        );
    }
    if !exists(AppType::Radarr) {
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
