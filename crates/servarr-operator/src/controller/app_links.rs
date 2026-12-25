//! Links from Bazarr, Maintainerr and Subgen to the apps that they use.

use super::*;

/// Sync Bazarr's Sonarr/Radarr integration via POST /api/system/settings.
///
/// Called on every reconcile when `bazarr_sync.enabled` is true.
pub(super) async fn sync_bazarr_apps(
    client: &Client,
    bazarr: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let bazarr_name = bazarr.name_any();
    let ns = bazarr.namespace().unwrap_or_else(|| "default".into());

    // Read Bazarr's operator-managed API key
    let api_key_secret = servarr_resources::common::child_name(bazarr, "api-key");
    let bazarr_key = servarr_api::read_secret_key(client, &ns, &api_key_secret, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Bazarr API key: {}",
                e.public_summary()
            ))
        })?;

    let bazarr_app_name = servarr_resources::common::service_name(bazarr);
    let defaults = servarr_crds::AppDefaults::try_for_app(&bazarr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = bazarr.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    let bazarr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{bazarr_app_name}.{ns}.svc:{port}"));

    let bazarr_client = servarr_api::BazarrClient::new(&bazarr_url, &bazarr_key).map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to create Bazarr client: {}",
            e.log_summary()
        ))
    })?;

    let auto_remove = bazarr
        .spec
        .bazarr_sync
        .as_ref()
        .map(|s| s.auto_remove)
        .unwrap_or(true);

    // Discover Sonarr and Radarr apps in the target namespace
    let Discovery {
        apps: discovered,
        unreadable,
        keyless,
    } = discover_apps(client, target_ns).await?;

    // An app with an unreadable or missing Secret still exists, so it keeps its
    // Bazarr integration.
    let exists = |kind: AppType| {
        discovered.iter().any(|a| a.app_type == kind)
            || unreadable.iter().any(|(t, ..)| *t == kind)
            || keyless.iter().any(|(t, ..)| *t == kind)
    };
    let has_sonarr = exists(AppType::Sonarr);
    let has_radarr = exists(AppType::Radarr);

    // An app that Bazarr needs and the operator cannot read is not a successful sync.
    let mut first_error: Option<TenantSafeMessage> = unreadable
        .iter()
        .find(|(t, ..)| matches!(t, AppType::Sonarr | AppType::Radarr))
        .map(|(_, name, _)| {
            TenantSafeMessage::new(format!("cannot read the API key Secret of {name}"))
        });

    for app in &discovered {
        match app.app_type {
            AppType::Sonarr => {
                info!(bazarr = %bazarr_name, sonarr = %app.name, "syncing Sonarr into Bazarr");
                if let Err(e) = bazarr_client
                    .configure_sonarr(&app.host, app.port, &app.api_key)
                    .await
                {
                    let summary = e.log_summary();
                    warn!(bazarr = %bazarr_name, sonarr = %app.name, error = %summary,
                        "failed to configure Sonarr in Bazarr");
                    first_error.get_or_insert_with(|| {
                        TenantSafeMessage::new(format!(
                            "configure_sonarr({}) failed: {summary}",
                            app.name
                        ))
                    });
                }
            }
            AppType::Radarr => {
                info!(bazarr = %bazarr_name, radarr = %app.name, "syncing Radarr into Bazarr");
                if let Err(e) = bazarr_client
                    .configure_radarr(&app.host, app.port, &app.api_key)
                    .await
                {
                    let summary = e.log_summary();
                    warn!(bazarr = %bazarr_name, radarr = %app.name, error = %summary,
                        "failed to configure Radarr in Bazarr");
                    first_error.get_or_insert_with(|| {
                        TenantSafeMessage::new(format!(
                            "configure_radarr({}) failed: {summary}",
                            app.name
                        ))
                    });
                }
            }
            _ => {}
        }
    }

    if auto_remove {
        if !has_sonarr && let Err(e) = bazarr_client.disable_sonarr().await {
            let summary = e.log_summary();
            warn!(bazarr = %bazarr_name, error = %summary, "failed to disable Sonarr in Bazarr");
            first_error.get_or_insert_with(|| {
                TenantSafeMessage::new(format!("disable_sonarr failed: {summary}"))
            });
        }
        if !has_radarr && let Err(e) = bazarr_client.disable_radarr().await {
            let summary = e.log_summary();
            warn!(bazarr = %bazarr_name, error = %summary, "failed to disable Radarr in Bazarr");
            first_error.get_or_insert_with(|| {
                TenantSafeMessage::new(format!("disable_radarr failed: {summary}"))
            });
        }
    }

    if let Some(e) = first_error {
        return Err(e);
    }

    Ok(())
}

/// Sync Sonarr, Radarr, Seerr, Tautulli, and Plex into Maintainerr.
///
/// Called on every reconcile when `maintainerr_sync.enabled` is true. Discovers
/// Sonarr, Radarr, Seerr, and Tautulli instances in the target namespace and
/// registers them with Maintainerr. split4k Sonarr/Radarr instances are discovered
/// as separate `ServarrApp`s, so each is registered independently. Plex is looked up
/// separately (it has no `api_key_secret` so `discover_namespace_apps` excludes it)
/// and synced using the plex.tv auth token from `plexTokenSecret`.
///
/// Registration is idempotent: existing Sonarr/Radarr servers are listed first and
/// already-registered names are skipped, so repeated reconciles do not accumulate
/// duplicate entries.
///
/// Per-app failures are logged and do not abort the loop, but the function returns
/// `Err` if any registration failed so the `MaintainerrSyncReady` status condition
/// reflects the partial failure. The caller converts this into a condition rather
/// than propagating it, so a sync failure never blocks the rest of reconciliation.
pub(super) async fn sync_maintainerr_servers(
    client: &Client,
    maintainerr: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let maintainerr_name = maintainerr.name_any();
    let ns = maintainerr.namespace().unwrap_or_else(|| "default".into());

    // Read Maintainerr's operator-managed API key
    let api_key_secret = servarr_resources::common::child_name(maintainerr, "api-key");
    let maintainerr_key = servarr_api::read_secret_key(client, &ns, &api_key_secret, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Maintainerr API key: {}",
                e.public_summary()
            ))
        })?;

    let maintainerr_app_name = servarr_resources::common::service_name(maintainerr);
    let defaults = servarr_crds::AppDefaults::try_for_app(&maintainerr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = maintainerr
        .spec
        .service
        .as_ref()
        .unwrap_or(&defaults.service);
    // A Maintainerr service with no port is a malformed spec/defaults — surface it
    // rather than silently constructing a URL against the wrong port.
    let port = svc_spec.ports.first().map(|p| p.port).ok_or_else(|| {
        TenantSafeMessage::new(
            "Maintainerr service spec has no ports; check spec.service or app defaults",
        )
    })?;
    let maintainerr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{maintainerr_app_name}.{ns}.svc:{port}"));

    let maintainerr_client =
        servarr_api::MaintainerrClient::new(&maintainerr_url, &maintainerr_key).map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to create Maintainerr client: {}",
                e.log_summary()
            ))
        })?;

    // One entry per failure, so the condition names each of them.
    let mut failed_apps: Vec<String> = Vec::new();

    // Read Plex token if configured
    let mut plex_token = None;
    if let Some(sync_spec) = &maintainerr.spec.maintainerr_sync
        && let Some(secret_name) = &sync_spec.plex_token_secret
    {
        match servarr_api::read_secret_key(client, &ns, secret_name, "plex-token").await {
            Ok(token) => plex_token = Some(token),
            // 404 = secret not found, intentional-skip case when Plex is optional
            Err(servarr_api::SecretError::Kube(ref e))
                if servarr_api::k8s::is_kube_not_found(e) =>
            {
                debug!(
                    maintainerr = %maintainerr_name,
                    secret = %secret_name,
                    namespace = %ns,
                    "Plex token secret not found; Plex will not be configured"
                );
            }
            // Any other Kube error (permission denied, timeout, connection failure, etc.)
            // is an infrastructure failure and should trigger backoff.
            Err(servarr_api::SecretError::Kube(e)) => {
                warn!(
                    maintainerr = %maintainerr_name,
                    secret = %secret_name,
                    namespace = %ns,
                    error = %kube_err_summary(&e),
                    "failed to read Plex token secret due to Kubernetes API error"
                );
                failed_apps.push("plex token: cannot read the Secret".to_string());
            }
            // Non-Kube errors (missing key in secret, invalid UTF-8) are a data/config
            // problem, not an infra failure — retrying won't fix a missing key.
            Err(e) => {
                warn!(
                    maintainerr = %maintainerr_name,
                    secret = %secret_name,
                    namespace = %ns,
                    error = %e,
                    "failed to read Plex token secret; Plex will not be configured"
                );
            }
        }
    }

    // Discover apps in the target namespace (excludes Plex since it uses plex.tv auth, not api_key_secret)
    let Discovery {
        apps: discovered,
        unreadable,
        keyless: _,
    } = discover_apps(client, target_ns).await?;
    failed_apps.extend(
        unreadable
            .iter()
            .filter(|(kind, ..)| !matches!(kind, AppType::Lidarr))
            .map(|(kind, name, cause)| {
                format!("{kind} {name}: cannot read the API key Secret: {cause}")
            }),
    );

    let mut sonarr_count = 0;
    let mut radarr_count = 0;
    let mut seerr_configured = false;
    let mut tautulli_configured = false;
    let mut plex_configured = false;

    // Lookup Plex separately (discover_namespace_apps filters it out due to missing api_key_secret)
    let plex_app = if plex_token.is_some() {
        let all_apps = Api::<ServarrApp>::namespaced(client.clone(), target_ns);
        match all_apps.list(&kube::api::ListParams::default()).await {
            Ok(list) => list
                .items
                .into_iter()
                .find(|app| app.spec.app == AppType::Plex),
            Err(e) => {
                warn!(maintainerr = %maintainerr_name, error = %kube_err_summary(&e),
                    "failed to list apps in target namespace; Plex will not be configured");
                failed_apps.push("plex: cannot list the apps of the target namespace".to_string());
                None
            }
        }
    } else {
        None
    };

    // List already-registered servers so re-registration is idempotent (#132).
    // On API error, propagate immediately to trigger controller retry with backoff (#199).
    // Do not fall back to empty set: that causes duplicate registrations on every transient
    // failure, with no reconcile error to trigger backoff.
    let existing_sonarr: std::collections::HashSet<String> = maintainerr_client
        .list_sonarr()
        .await
        .map_err(|e| {
            let summary = e.log_summary();
            error!(maintainerr = %maintainerr_name, error = %summary,
                "failed to list existing Sonarr servers from Maintainerr; aborting sync to prevent duplicates");
            TenantSafeMessage::new(format!("list_sonarr failed: {summary}"))
        })?
        .into_iter()
        .map(|s| s.name)
        .collect();
    let existing_radarr: std::collections::HashSet<String> = maintainerr_client
        .list_radarr()
        .await
        .map_err(|e| {
            let summary = e.log_summary();
            error!(maintainerr = %maintainerr_name, error = %summary,
                "failed to list existing Radarr servers from Maintainerr; aborting sync to prevent duplicates");
            TenantSafeMessage::new(format!("list_radarr failed: {summary}"))
        })?
        .into_iter()
        .map(|s| s.name)
        .collect();

    // Register all discovered apps. split4k instances appear as separate apps in discovery.
    for app in &discovered {
        match app.app_type {
            AppType::Sonarr => {
                if existing_sonarr.contains(&app.name) {
                    continue;
                }
                info!(maintainerr = %maintainerr_name, sonarr = %app.name, "syncing Sonarr into Maintainerr");
                if let Err(e) = maintainerr_client
                    .add_sonarr(&app.name, &app.base_url(), &app.api_key)
                    .await
                {
                    let error_summary = e.log_summary();
                    warn!(maintainerr = %maintainerr_name, sonarr = %app.name, error = %error_summary,
                        "failed to sync Sonarr to Maintainerr");
                    failed_apps.push(format!("sonarr {}: {error_summary}", app.name));
                } else {
                    sonarr_count += 1;
                }
            }
            AppType::Radarr => {
                if existing_radarr.contains(&app.name) {
                    continue;
                }
                info!(maintainerr = %maintainerr_name, radarr = %app.name, "syncing Radarr into Maintainerr");
                if let Err(e) = maintainerr_client
                    .add_radarr(&app.name, &app.base_url(), &app.api_key)
                    .await
                {
                    let error_summary = e.log_summary();
                    warn!(maintainerr = %maintainerr_name, radarr = %app.name, error = %error_summary,
                        "failed to sync Radarr to Maintainerr");
                    failed_apps.push(format!("radarr {}: {error_summary}", app.name));
                } else {
                    radarr_count += 1;
                }
            }
            AppType::Seerr if !seerr_configured => {
                info!(maintainerr = %maintainerr_name, seerr = %app.name, "syncing Seerr into Maintainerr");
                match maintainerr_client
                    .set_seerr(&app.base_url(), &app.api_key)
                    .await
                {
                    Ok(()) => seerr_configured = true,
                    Err(e) => {
                        let error_summary = e.log_summary();
                        warn!(maintainerr = %maintainerr_name, seerr = %app.name, error = %error_summary,
                            "failed to sync Seerr to Maintainerr");
                        failed_apps.push(format!("seerr {}: {error_summary}", app.name));
                    }
                }
            }
            AppType::Tautulli if !tautulli_configured => {
                info!(maintainerr = %maintainerr_name, tautulli = %app.name, "syncing Tautulli into Maintainerr");
                match maintainerr_client
                    .set_tautulli(&app.base_url(), &app.api_key)
                    .await
                {
                    Ok(()) => tautulli_configured = true,
                    Err(e) => {
                        let error_summary = e.log_summary();
                        warn!(maintainerr = %maintainerr_name, tautulli = %app.name, error = %error_summary,
                            "failed to sync Tautulli to Maintainerr");
                        failed_apps.push(format!("tautulli {}: {error_summary}", app.name));
                    }
                }
            }
            _ => {
                // Unhandled app type: duplicate Seerr/Tautulli, future variants, or unsupported types.
                // Log at debug level so the operator can see what was skipped (important for troubleshooting
                // missing Seerr/Tautulli instances beyond the first).
                debug!(maintainerr = %maintainerr_name, app = %app.name, app_type = ?app.app_type,
                    "skipping app type in Maintainerr sync");
            }
        }
    }

    // Sync Plex if discovered and token is available (Plex lookup done separately above).
    // No `plex_configured` guard needed: this is the only place Plex is configured.
    if let (Some(plex), Some(token)) = (&plex_app, &plex_token) {
        let plex_name = plex.name_any();
        let plex_ns = plex.namespace().unwrap_or_else(|| "default".into());
        let (plex_defaults, plex_defaults_failed) =
            match servarr_crds::AppDefaults::try_for_app(&plex.spec.app) {
                Ok(defaults) => (defaults.service, false),
                Err(e) => {
                    warn!(maintainerr = %maintainerr_name, plex = %plex_name, error = %e,
                        "failed to load app defaults for Plex");
                    failed_apps.push(format!("plex {plex_name}: cannot load the app defaults"));
                    (servarr_crds::ServiceSpec::default(), true)
                }
            };
        let plex_svc_spec = plex.spec.service.as_ref().unwrap_or(&plex_defaults);
        if let Some(plex_port) = plex_svc_spec.ports.first().map(|p| p.port as u16) {
            let plex_svc_name = servarr_resources::common::service_name(plex);
            let plex_host = format!("{plex_svc_name}.{plex_ns}.svc");

            info!(maintainerr = %maintainerr_name, plex = %plex_name, "syncing Plex into Maintainerr");
            // Token must be set before hostname/port: Maintainerr rejects Plex server
            // settings until an auth token is present (#156).
            if let Err(e) = maintainerr_client.set_plex_token(token).await {
                let error_summary = e.log_summary();
                warn!(maintainerr = %maintainerr_name, plex = %plex_name, error = %error_summary,
                    "failed to set Plex token in Maintainerr");
                failed_apps.push(format!("plex {plex_name} token: {error_summary}"));
            } else if let Err(e) = maintainerr_client.set_plex(&plex_host, plex_port).await {
                warn!(maintainerr = %maintainerr_name, plex = %plex_name, error = %e.log_summary(),
                    "failed to set Plex hostname/port in Maintainerr");
                failed_apps.push(format!("plex {plex_name} address: {}", e.log_summary()));
            } else {
                plex_configured = true;
            }
        } else {
            warn!(maintainerr = %maintainerr_name, plex = %plex_name,
                "Plex service spec has no ports; cannot sync to Maintainerr");
            // Don't double-count: a defaults-load failure already incremented `failures`
            // and is the root cause of these empty ports.
            if !plex_defaults_failed {
                failed_apps.push(format!("plex {plex_name}: the Service has no ports"));
            }
        }
    }

    let failures = u32::try_from(failed_apps.len()).unwrap_or(u32::MAX);
    info!(maintainerr = %maintainerr_name, sonarr_count, radarr_count,
        seerr_configured, tautulli_configured, plex_configured, failures,
        "Maintainerr sync complete");

    if failures > 0 {
        let message = cross_app::failure_message(failures, "Maintainerr", &failed_apps);
        return Err(TenantSafeMessage::new(message));
    }

    Ok(())
}

/// Patch Jellyfin env vars onto the Subgen Deployment.
///
/// Called on every reconcile when `subgen_sync.enabled` is true.
pub(super) async fn sync_subgen_jellyfin(
    client: &Client,
    subgen: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let subgen_name = subgen.name_any();
    let ns = subgen.namespace().unwrap_or_else(|| "default".into());

    // Find Jellyfin in target namespace
    let all_apps = Api::<ServarrApp>::namespaced(client.clone(), target_ns);
    let app_list = all_apps
        .list(&kube::api::ListParams::default())
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to list ServarrApps: {}",
                kube_err_public_summary(&e)
            ))
        })?;

    let jellyfin = match app_list
        .items
        .iter()
        .find(|a| a.spec.app == AppType::Jellyfin)
    {
        Some(j) => j,
        None => {
            warn!(subgen = %subgen_name,
                "subgen-sync: no Jellyfin CR found in namespace {target_ns}, skipping");
            return Err(TenantSafeMessage::new(format!(
                "no Jellyfin CR found in namespace {target_ns}"
            )));
        }
    };

    // Verify Jellyfin's API key secret is accessible (fail fast before patching Deployment).
    let jf_secret_name = match jellyfin.spec.api_key_secret.as_deref() {
        Some(s) => s.to_string(),
        None => {
            warn!(subgen = %subgen_name,
                "subgen-sync: Jellyfin CR has no apiKeySecret, skipping");
            return Err(TenantSafeMessage::new(
                "Jellyfin CR has no apiKeySecret configured",
            ));
        }
    };
    // Verify the secret is readable; the Deployment will reference it via secretKeyRef.
    servarr_api::read_secret_key(client, target_ns, &jf_secret_name, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "Jellyfin API key secret {jf_secret_name} unreadable: {}",
                e.public_summary()
            ))
        })?;

    let jf_app_name = servarr_resources::common::service_name(jellyfin);
    let jf_defaults = servarr_crds::AppDefaults::try_for_app(&jellyfin.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let jf_svc_spec = jellyfin
        .spec
        .service
        .as_ref()
        .unwrap_or(&jf_defaults.service);
    let jf_port = jf_svc_spec.ports.first().map(|p| p.port).unwrap_or(8096);
    let jf_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{jf_app_name}.{target_ns}.svc:{jf_port}"));

    // Patch the env vars onto the Subgen Deployment via SSA.
    // JELLYFIN_TOKEN uses secretKeyRef so the token is never stored plaintext in the Deployment.
    let deploy_api = Api::<Deployment>::namespaced(client.clone(), &ns);
    let pp = PatchParams::apply(FIELD_MANAGER).force();
    let patch = serde_json::json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": &subgen_name },
        "spec": {
            "template": {
                "spec": {
                    "containers": [{
                        "name": subgen.spec.app.as_str(),
                        "env": [
                            { "name": "JELLYFIN_SERVER", "value": jf_url },
                            {
                                "name": "JELLYFIN_TOKEN",
                                "valueFrom": {
                                    "secretKeyRef": {
                                        "name": &jf_secret_name,
                                        "key": "api-key"
                                    }
                                }
                            },
                        ]
                    }]
                }
            }
        }
    });

    deploy_api
        .patch(&subgen_name, &pp, &Patch::Apply(patch))
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to patch Subgen Deployment: {}",
                kube_err_public_summary(&e)
            ))
        })?;

    info!(subgen = %subgen_name, jellyfin = %jf_app_name, "subgen-sync: injected Jellyfin env vars");
    Ok(())
}
