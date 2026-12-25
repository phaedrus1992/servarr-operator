//! API health and update checks of an app.

use super::*;

/// Whether `app` is a Transmission app with `apiHealthCheck.enabled` set -- the gate shared by
/// `reconcile`'s `transmission_access` resolution and `check_download_client_health`.
pub(super) fn transmission_health_check_enabled(app: &ServarrApp) -> bool {
    app.spec.app == AppType::Transmission
        && app
            .spec
            .api_health_check
            .as_ref()
            .is_some_and(|hc| hc.enabled)
}

/// Whether `reconcile` should resolve the shared Servarr-family api-key Secret (#525). True for
/// the app types whose `check_api_health` or `sync_admin_credentials` arm reads
/// `spec.apiKeySecret`, and only when at least one of those two consumers is active, so a
/// reconcile that needs no key does no Secret GET. Seerr is gated on `adminCredentials` alone:
/// its `check_api_health` has no api-key arm, so only credential sync reads its key.
pub(super) fn servarr_api_key_needed(app: &ServarrApp) -> bool {
    let health_enabled = app
        .spec
        .api_health_check
        .as_ref()
        .is_some_and(|hc| hc.enabled);
    let admin_creds = app.spec.admin_credentials.is_some();
    match app.spec.app {
        AppType::Sonarr
        | AppType::Radarr
        | AppType::Lidarr
        | AppType::Prowlarr
        | AppType::Sabnzbd => health_enabled || admin_creds,
        AppType::Seerr => admin_creds,
        _ => false,
    }
}

/// Return the app's current status condition of `condition_type`, if any.
pub(super) fn current_condition<'a>(
    app: &'a ServarrApp,
    condition_type: &str,
) -> Option<&'a Condition> {
    app.status.as_ref().and_then(|s| {
        s.conditions
            .iter()
            .find(|c| c.condition_type == condition_type)
    })
}

/// The result of one probe, and the update condition of an app that reports updates.
type Probe = (Result<bool, String>, Option<Condition>);

/// Why a probe did not run.
enum Skip {
    /// The app type has no probe, or it has no API key.
    Silent,
    /// The probe could not start, and this condition names why.
    Report(Box<Condition>),
}

/// The `AppHealthy` and `UpdateAvailable` conditions of an app with `apiHealthCheck.enabled`.
pub(super) async fn check_api_health(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
    transmission_access: Option<&Result<TransmissionAccess, String>>,
    servarr_access: Option<&ServarrAccess>,
) -> (Option<Condition>, Option<Condition>) {
    let Some(health_check) = app.spec.api_health_check.as_ref().filter(|hc| hc.enabled) else {
        return (None, None);
    };
    let now = chrono_now();
    if let Some(kept) = throttled(app, health_check.interval_seconds, &now) {
        return kept;
    }
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let base_url = match resolve_service_base_url(app, &ns, base_url_override) {
        Ok(url) => url,
        Err(e) => {
            warn!(error = %e, "check_api_health: failed to load app defaults");
            // The error names only the app type and the built-in defaults file.
            let message = TenantSafeMessage::new(e);
            return (Some(unknown("DefaultsLoadError", message, &now)), None);
        }
    };
    let target = Target {
        client,
        app,
        ns: &ns,
        base_url,
        now: &now,
        servarr_access,
    };
    match target.probe(transmission_access).await {
        Ok((healthy, update)) => {
            let health = health_condition(app, healthy, transmission_access, &now);
            (Some(health), update)
        }
        Err(Skip::Silent) => (None, None),
        Err(Skip::Report(condition)) => (Some(*condition), None),
    }
}

/// The conditions to keep while the last poll is inside `intervalSeconds` (#506).
///
/// The update condition is kept too, so a skip does not remove the update signal. A corrupt
/// timestamp is checked again, because this probe only reads (#519).
fn throttled(
    app: &ServarrApp,
    interval_seconds: Option<u32>,
    now: &str,
) -> Option<(Option<Condition>, Option<Condition>)> {
    let health = current_condition(app, condition_types::APP_HEALTHY);
    if !is_health_poll_throttled(
        health,
        interval_seconds,
        now,
        CorruptTimestampPolicy::FailOpen,
    ) {
        return None;
    }
    // Without this line a stale status looks like an idle healthy app.
    debug!(
        app = %app.name_any(),
        condition = condition_types::APP_HEALTHY,
        interval_seconds = interval_seconds.unwrap_or(DEFAULT_HEALTH_CHECK_INTERVAL_SECONDS),
        "api health poll throttled inside intervalSeconds window; keeping existing condition"
    );
    let update = current_condition(app, condition_types::UPDATE_AVAILABLE);
    Some((health.cloned(), update.cloned()))
}

fn unknown(reason: &str, message: TenantSafeMessage, now: &str) -> Condition {
    Condition::unknown(condition_types::APP_HEALTHY, reason, message, now)
}

fn health_condition(
    app: &ServarrApp,
    healthy: Result<bool, String>,
    transmission_access: Option<&Result<TransmissionAccess, String>>,
    now: &str,
) -> Condition {
    let mut condition = match healthy {
        Ok(true) => Condition::ok(
            condition_types::APP_HEALTHY,
            "Healthy",
            TenantSafeMessage::new("API responded healthy"),
            now,
        ),
        Ok(false) => Condition::fail(
            condition_types::APP_HEALTHY,
            "Unhealthy",
            TenantSafeMessage::new("API responded unhealthy"),
            now,
        ),
        // Each probe error is a `log_summary` or a fixed text.
        Err(message) => unknown("ApiError", TenantSafeMessage::new(message), now),
    };
    let unused = match transmission_access {
        Some(Ok(access)) if app.spec.app == AppType::Transmission => {
            access.credentials_error.as_deref()
        }
        _ => None,
    };
    if let Some(cause) = unused {
        condition.message = format!(
            "{}. The probe ran without the admin credentials: {cause}",
            condition.message
        );
    }
    condition
}

struct Target<'a> {
    client: &'a Client,
    app: &'a ServarrApp,
    ns: &'a str,
    base_url: String,
    now: &'a str,
    servarr_access: Option<&'a ServarrAccess>,
}

impl Target<'_> {
    /// The Transmission, Jellyfin and Plex probes need no API key (#509).
    async fn probe(
        &self,
        transmission_access: Option<&Result<TransmissionAccess, String>>,
    ) -> Result<Probe, Skip> {
        let healthy = match self.app.spec.app {
            AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr => {
                return self.servarr().await;
            }
            AppType::Sabnzbd => {
                let api_key = self.api_key().await?;
                self.answer(servarr_api::SabnzbdClient::new(&self.base_url, &api_key))
                    .await
            }
            AppType::Transmission => self.transmission(transmission_access).await,
            AppType::Jellyfin => {
                self.answer(servarr_api::JellyfinClient::new(&self.base_url))
                    .await
            }
            AppType::Plex => {
                self.answer(servarr_api::PlexClient::new(&self.base_url))
                    .await
            }
            _ => return Err(Skip::Silent),
        };
        Ok((healthy, None))
    }

    async fn api_key(&self) -> Result<String, Skip> {
        let key = health_api_key(
            self.client,
            self.ns,
            self.app,
            self.servarr_access,
            self.now,
        )
        .await
        .map_err(|condition| Skip::Report(Box::new(condition)))?;
        key.ok_or(Skip::Silent)
    }

    async fn servarr(&self) -> Result<Probe, Skip> {
        let kind = app_type_to_kind(&self.app.spec.app).ok_or(Skip::Silent)?;
        let api_key = self.api_key().await?;
        match servarr_api::ServarrClient::new(&self.base_url, &api_key, kind) {
            Ok(client) => {
                let healthy = self.ask(&client).await;
                Ok((healthy, check_update_available(&client, self.now).await))
            }
            Err(e) => Ok((Err(self.no_client(&e)), None)),
        }
    }

    async fn transmission(
        &self,
        access: Option<&Result<TransmissionAccess, String>>,
    ) -> Result<bool, String> {
        match access {
            Some(Ok(access)) => self.ask(&access.client).await,
            Some(Err(e)) => {
                warn!(app = %self.app.name_any(), error = %e,
                    "failed to construct API client for health check");
                Err(e.clone())
            }
            None => {
                warn!(app = %self.app.name_any(),
                    "failed to construct API client for health check: {TRANSMISSION_CLIENT_UNRESOLVED}");
                Err(TRANSMISSION_CLIENT_UNRESOLVED.to_string())
            }
        }
    }

    fn no_client(&self, e: &servarr_api::ApiError) -> String {
        let summary = e.log_summary();
        warn!(app = %self.app.name_any(), error = %summary,
            "failed to construct API client for health check");
        summary
    }

    async fn ask<C: servarr_api::HealthCheck>(&self, client: &C) -> Result<bool, String> {
        client.is_healthy().await.map_err(|e| {
            let summary = e.log_summary();
            warn!(app = %self.app.name_any(), error = %summary, "health check failed");
            summary
        })
    }

    async fn answer<C: servarr_api::HealthCheck>(
        &self,
        client: Result<C, servarr_api::ApiError>,
    ) -> Result<bool, String> {
        match client {
            Ok(client) => self.ask(&client).await,
            Err(e) => Err(self.no_client(&e)),
        }
    }
}

/// Resolve the API key for the health-check arms that authenticate with one (Sonarr/Radarr/
/// Lidarr/Prowlarr/Sabnzbd). Prefers the per-reconcile shared resolution (#525); falls back to
/// a direct Secret read when no shared resolution was passed, so a caller that did not resolve
/// it still gets the pre-#525 behavior. Returns `Ok(Some(key))` on success, `Ok(None)` when no
/// apiKeySecret is configured (caller reports no health condition, preserving the pre-#509
/// behavior for these app types), or `Err(cond)` when the Secret read failed (caller reports
/// an Unknown APP_HEALTHY condition).
pub(super) async fn health_api_key(
    client: &Client,
    ns: &str,
    app: &ServarrApp,
    servarr_access: Option<&ServarrAccess>,
    now: &str,
) -> Result<Option<String>, Condition> {
    if let Some(access) = servarr_access {
        if let Some((public, log)) = access.secret_read_error() {
            warn!(error = %log, "failed to read API key secret");
            return Err(Condition {
                condition_type: condition_types::APP_HEALTHY.to_string(),
                status: "Unknown".to_string(),
                reason: "SecretReadError".to_string(),
                message: public.to_string(),
                last_transition_time: now.to_string(),
            });
        }
        return match access.api_key() {
            Some(k) => Ok(Some(k.to_string())),
            None => {
                // Reachable only when apiHealthCheck.enabled is set (check_api_health gates on
                // it), so the probe is silently skipped due to a config gap. Surface it: an
                // enabled health check that can never authenticate is a misconfiguration, not
                // an idle app.
                warn!(
                    app = %app.name_any(),
                    "apiHealthCheck is enabled but apiKeySecret is unset; skipping the API health probe"
                );
                Ok(None)
            }
        };
    }
    // No shared resolution: fall back to a direct read (pre-#525 behavior).
    let Some(secret_name) = app.spec.api_key_secret.as_deref() else {
        warn!(
            app = %app.name_any(),
            "apiHealthCheck is enabled but apiKeySecret is unset; skipping the API health probe"
        );
        return Ok(None);
    };
    match servarr_api::read_secret_key(client, ns, secret_name, "api-key").await {
        Ok(k) => Ok(Some(k)),
        Err(e) => {
            warn!(error = %e.log_summary(), "failed to read API key secret");
            Err(Condition {
                condition_type: condition_types::APP_HEALTHY.to_string(),
                status: "Unknown".to_string(),
                reason: "SecretReadError".to_string(),
                message: e.public_summary(),
                last_transition_time: now.to_string(),
            })
        }
    }
}

pub(super) async fn check_update_available(
    client: &servarr_api::ServarrClient,
    now: &str,
) -> Option<Condition> {
    let updates = match client.updates().await {
        Ok(u) => u,
        Err(e) => {
            tracing::debug!(error = %e.log_summary(), "failed to fetch updates, skipping update condition");
            return None;
        }
    };

    let available = updates.iter().find(|u| !u.installed && u.installable);
    Some(match available {
        Some(update) => Condition::ok(
            condition_types::UPDATE_AVAILABLE,
            "UpdateAvailable",
            // `update.version` is a field of the app's /api/v3/update response body, so it is
            // external input, not operator text and not tenant-owned. It reaches this
            // tenant-visible Condition only as sanitizer output -- category (c) of the
            // TenantSafeMessage::new contract. An oversized or unusable value drops the
            // version number rather than the whole condition. (#744)
            TenantSafeMessage::new(
                match servarr_api::servarr_v3::version_public_summary(&update.version) {
                    Some(version) => format!("Version {version} is available"),
                    None => "A new version is available".to_string(),
                },
            ),
            now,
        ),
        None => Condition::fail(
            condition_types::UPDATE_AVAILABLE,
            "UpToDate",
            TenantSafeMessage::new("Running latest version"),
            now,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unused_transmission_account_is_named() {
        let app: ServarrApp = serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": "app", "namespace": "test" },
            "spec": { "app": "Transmission" }
        }))
        .expect("app");
        let access = Ok(TransmissionAccess {
            client: servarr_api::TransmissionClient::new("http://localhost:1", None)
                .expect("client"),
            credentials_incomplete: true,
            credentials_error: Some("Key password not found".to_string()),
        });

        let condition = health_condition(&app, Ok(true), Some(&access), "2026-01-01T00:00:00Z");

        assert!(
            condition
                .message
                .ends_with("without the admin credentials: Key password not found"),
            "{}",
            condition.message
        );
    }

    #[test]
    fn each_probe_result_has_its_status() {
        let app: ServarrApp = serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": "app", "namespace": "test" },
            "spec": { "app": "Sonarr" }
        }))
        .expect("app");
        for (healthy, status, reason) in [
            (Ok(true), "True", "Healthy"),
            (Ok(false), "False", "Unhealthy"),
            (Err("refused".to_string()), "Unknown", "ApiError"),
        ] {
            let condition = health_condition(&app, healthy, None, "2026-01-01T00:00:00Z");
            assert_eq!(
                (condition.status.as_str(), condition.reason.as_str()),
                (status, reason)
            );
        }
    }
}
