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

pub(super) async fn check_api_health(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
    transmission_access: Option<&Result<TransmissionAccess, String>>,
    servarr_access: Option<&ServarrAccess>,
) -> (Option<Condition>, Option<Condition>) {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let health_check = match app.spec.api_health_check.as_ref() {
        Some(hc) if hc.enabled => hc,
        _ => return (None, None),
    };

    let now = chrono_now();

    // `intervalSeconds` throttle (#506): while the existing APP_HEALTHY condition is still
    // inside its poll window, skip the API probe entirely. The existing health AND update
    // conditions are kept frozen, so the throttle doesn't erase the update-available signal
    // from status between polls.
    let existing_health = current_condition(app, condition_types::APP_HEALTHY);
    // Read-only probe: fail_open so a corrupt timestamp still gets re-checked rather than
    // frozen (#519's fail-closed hardening only applies to the destructive path below).
    if is_health_poll_throttled(
        existing_health,
        health_check.interval_seconds,
        &now,
        CorruptTimestampPolicy::FailOpen,
    ) {
        // A skip is intentional (rate-limit window), but it must be observable — otherwise a
        // stale health status looks indistinguishable from a healthy app that's just idle.
        debug!(
            app = %app.name_any(),
            condition = condition_types::APP_HEALTHY,
            interval_seconds = health_check
                .interval_seconds
                .unwrap_or(DEFAULT_HEALTH_CHECK_INTERVAL_SECONDS),
            "api health poll throttled inside intervalSeconds window; keeping existing condition"
        );
        return (
            existing_health.cloned(),
            current_condition(app, condition_types::UPDATE_AVAILABLE).cloned(),
        );
    }

    let base_url = match resolve_service_base_url(app, ns, base_url_override) {
        Ok(u) => u,
        Err(e) => {
            warn!(error = %e, "check_api_health: failed to load app defaults");
            let cond = Condition {
                condition_type: condition_types::APP_HEALTHY.to_string(),
                status: "Unknown".to_string(),
                reason: "DefaultsLoadError".to_string(),
                message: e,
                last_transition_time: now,
            };
            return (Some(cond), None);
        }
    };

    use servarr_api::HealthCheck;
    let (healthy, update_cond): (Result<bool, String>, Option<Condition>) = match app.spec.app {
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr => {
            let Some(app_kind) = app_type_to_kind(&app.spec.app) else {
                return (None, None);
            };
            // These arms authenticate with an API key, so apiKeySecret is still required
            // here — unlike the Transmission/Jellyfin/Plex arms below, which depend only on
            // apiHealthCheck.enabled (#509). The key comes from the per-reconcile shared
            // resolution (#525); a missing resolution falls back to a direct read so a caller
            // that did not resolve it (tests) still gets the pre-#525 behavior.
            let api_key = match health_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => return (None, None),
                Err(cond) => return (Some(cond), None),
            };
            match servarr_api::ServarrClient::new(&base_url, &api_key, app_kind) {
                Ok(c) => {
                    let h = c.is_healthy().await.map_err(|e| {
                        let summary = e.log_summary();
                        warn!(app = %app.name_any(), error = %summary, "health check failed");
                        summary
                    });
                    let uc = check_update_available(&c, &now).await;
                    (h, uc)
                }
                Err(e) => {
                    let summary = e.log_summary();
                    warn!(
                        app = %app.name_any(),
                        error = %summary,
                        "failed to construct API client for health check"
                    );
                    (Err(summary), None)
                }
            }
        }
        AppType::Sabnzbd => {
            // SABnzbd also authenticates with an API key, so apiKeySecret is required here
            // too (#509). Shared resolution as above (#525).
            let api_key = match health_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => return (None, None),
                Err(cond) => return (Some(cond), None),
            };
            match servarr_api::SabnzbdClient::new(&base_url, &api_key) {
                Ok(c) => {
                    let h = c.is_healthy().await.map_err(|e| {
                        let summary = e.log_summary();
                        warn!(app = %app.name_any(), error = %summary, "health check failed");
                        summary
                    });
                    (h, None)
                }
                Err(e) => {
                    let summary = e.log_summary();
                    warn!(
                        app = %app.name_any(),
                        error = %summary,
                        "failed to construct API client for health check"
                    );
                    (Err(summary), None)
                }
            }
        }
        AppType::Transmission => match transmission_access {
            Some(Ok(access)) => {
                let h = access.client.is_healthy().await.map_err(|e| {
                    let summary = e.log_summary();
                    warn!(app = %app.name_any(), error = %summary, "health check failed");
                    summary
                });
                (h, None)
            }
            Some(Err(e)) => {
                warn!(app = %app.name_any(), error = %e,
                    "failed to construct API client for health check");
                (Err(e.clone()), None)
            }
            None => {
                warn!(app = %app.name_any(),
                    "failed to construct API client for health check: {TRANSMISSION_CLIENT_UNRESOLVED}");
                (Err(TRANSMISSION_CLIENT_UNRESOLVED.to_string()), None)
            }
        },
        AppType::Jellyfin => match servarr_api::JellyfinClient::new(&base_url) {
            Ok(c) => {
                let h = c.is_healthy().await.map_err(|e| {
                    let summary = e.log_summary();
                    warn!(app = %app.name_any(), error = %summary, "health check failed");
                    summary
                });
                (h, None)
            }
            Err(e) => {
                let summary = e.log_summary();
                warn!(
                    app = %app.name_any(),
                    error = %summary,
                    "failed to construct API client for health check"
                );
                (Err(summary), None)
            }
        },
        AppType::Plex => match servarr_api::PlexClient::new(&base_url) {
            Ok(c) => {
                let h = c.is_healthy().await.map_err(|e| {
                    let summary = e.log_summary();
                    warn!(app = %app.name_any(), error = %summary, "health check failed");
                    summary
                });
                (h, None)
            }
            Err(e) => {
                let summary = e.log_summary();
                warn!(
                    app = %app.name_any(),
                    error = %summary,
                    "failed to construct API client for health check"
                );
                (Err(summary), None)
            }
        },
        _ => return (None, None),
    };

    let unused_credentials = match transmission_access {
        Some(Ok(access)) if app.spec.app == AppType::Transmission => {
            access.credentials_error.as_deref()
        }
        _ => None,
    };
    let mut health_cond = match healthy {
        Ok(true) => Condition::ok(
            condition_types::APP_HEALTHY,
            "Healthy",
            TenantSafeMessage::new("API responded healthy"),
            &now,
        ),
        Ok(false) => Condition::fail(
            condition_types::APP_HEALTHY,
            "Unhealthy",
            TenantSafeMessage::new("API responded unhealthy"),
            &now,
        ),
        Err(msg) => Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "Unknown".to_string(),
            reason: "ApiError".to_string(),
            message: msg,
            last_transition_time: now,
        },
    };
    if let Some(cause) = unused_credentials {
        health_cond.message = format!(
            "{}. The probe ran without the admin credentials: {cause}",
            health_cond.message
        );
    }

    (Some(health_cond), update_cond)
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
