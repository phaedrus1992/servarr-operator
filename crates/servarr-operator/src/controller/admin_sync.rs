//! API key Secret and admin credential sync.

use super::*;

/// Create the API key Secret the first time `apiKeySecret` is reconciled.
///
/// A random 32-byte (64-char hex) key is generated and stored as `api-key`
/// in the Secret.  For .NET-based apps (Sonarr, Radarr, Lidarr, Prowlarr)
/// the deployment builder injects the value as the `APP__AUTH__APIKEY` env
/// var so the app uses the operator-managed key from first startup.
///
/// The Secret is owned by the ServarrApp so it is garbage-collected when the
/// ServarrApp is deleted.  An existing Secret is never touched.
pub(super) async fn ensure_api_key_secret(client: &Client, app: &ServarrApp) -> Result<(), Error> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    // Cleanuparr generates its own key, so a random key made here never works. With
    // adminCredentials, the bootstrap writes the key Secret after Cleanuparr returns its key (#785).
    if matches!(app.spec.app, AppType::Cleanuparr) && app.spec.admin_credentials.is_some() {
        return Ok(());
    }
    // For Bazarr, the operator always manages the API key secret using a
    // deterministic name (<app-name>-api-key), regardless of apiKeySecret spec.
    let (secret_name, is_bazarr) = if matches!(app.spec.app, AppType::Bazarr) {
        (servarr_resources::common::child_name(app, "api-key"), true)
    } else {
        match app.spec.api_key_secret.as_deref() {
            Some(s) => (s.to_string(), false),
            None => return Ok(()),
        }
    };

    let secret_api = Api::<Secret>::namespaced(client.clone(), ns);

    // Only create if the Secret does not already exist.
    match secret_api.get(&secret_name).await {
        Ok(_) => return Ok(()),
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {}
        Err(e) => return Err(Error::Kube(e)),
    }

    use rand::distr::SampleString as _;
    let key = rand::distr::Alphanumeric.sample_string(&mut rand::rng(), 32);

    let secret = if is_bazarr {
        // Build the secret directly — child_name-based, not tied to api_key_secret field.
        Secret {
            metadata: servarr_resources::common::metadata(app, "api-key"),
            string_data: Some(std::collections::BTreeMap::from([("api-key".into(), key)])),
            type_: Some("Opaque".into()),
            ..Default::default()
        }
    } else if let Some(s) = servarr_resources::secret::build_api_key(app, &key) {
        s
    } else {
        return Ok(());
    };

    info!(name = %app.name_any(), secret = %secret_name, "creating api-key secret");
    secret_api
        .create(&PostParams::default(), &secret)
        .await
        .map_err(Error::Kube)?;

    Ok(())
}

/// Patch a SHA-256 checksum of the admin credentials onto the pod template annotation.
///
/// When the referenced Secret rotates, the annotation changes, which causes
/// Kubernetes to perform a rolling update of the Deployment so pods restart
/// with the new `secretKeyRef` env var values.
pub(super) async fn patch_admin_credentials_checksum(
    client: &Client,
    app: &ServarrApp,
    secret_name: &str,
) -> Result<(), Error> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    use sha2::{Digest, Sha256};

    // Fetch Secret metadata to get resourceVersion (changes on every update).
    // Hash the resourceVersion instead of credentials to avoid leaking
    // a crackable, offline-attackable fingerprint of the secret value.
    let secret_api = Api::<Secret>::namespaced(client.clone(), ns);
    let secret = match secret_api.get(secret_name).await {
        Ok(s) => s,
        Err(e) => {
            warn!(
                app = %app.name_any(),
                secret = %secret_name,
                error = %kube_err_summary(&e),
                "admin-credentials: failed to fetch secret for checksum"
            );
            return Ok(());
        }
    };

    let resource_version = match secret.metadata.resource_version {
        Some(rv) => rv,
        None => {
            warn!(
                app = %app.name_any(),
                secret = %secret_name,
                "admin-credentials: Secret missing resourceVersion"
            );
            return Ok(());
        }
    };

    let mut hasher = Sha256::new();
    hasher.update(resource_version.as_bytes());
    let checksum = hex::encode(hasher.finalize());

    let name = app.name_any();
    let deploy_api = Api::<Deployment>::namespaced(client.clone(), ns);
    // Use a separate field manager so this annotation does not conflict with
    // the main SSA apply (FIELD_MANAGER), which would strip it on the next cycle.
    let pp = PatchParams::apply("servarr-operator/admin-credentials").force();
    let patch = serde_json::json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": name },
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "servarr.dev/admin-credentials-checksum": checksum
                    }
                }
            }
        }
    });
    deploy_api
        .patch(&name, &pp, &Patch::Apply(patch))
        .await
        .map_err(Error::Kube)?;

    Ok(())
}

/// Sync admin credentials to apps that support live credential updates.
///
/// Servarr v3 apps (Sonarr/Radarr/Lidarr/Prowlarr) receive credentials via env
/// vars at startup — handled by the deployment builder and checksum annotation.
/// This function handles the remaining apps via their respective APIs.
///
/// This is idempotent and safe to call on every reconcile cycle.
pub(super) async fn sync_admin_credentials(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
    transmission_access: Option<&Result<TransmissionAccess, String>>,
    servarr_access: Option<&ServarrAccess>,
) -> Option<Condition> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let ac = app.spec.admin_credentials.as_ref()?;
    let now = chrono_now();

    // #517: the Transmission check runs on each reconcile. A time limit on it would hide a
    // pod restart that brought the daemon back without authentication.

    // One request, so a rotation between two reads cannot mix an old and a new value.
    let keys = ["username", "password"];
    let read = servarr_api::read_secret_keys(client, ns, &ac.secret_name, keys).await;
    let [username, password] = match read {
        Ok(values) => values,
        Err(e) => {
            warn!(
                app = %app.name_any(), secret = %ac.secret_name, error = %e.log_summary(),
                "admin-credentials: failed to read the account"
            );
            return Some(Condition {
                condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                status: "Unknown".to_string(),
                reason: "SecretReadError".to_string(),
                message: e.public_summary(),
                last_transition_time: now,
            });
        }
    };

    let app_name = servarr_resources::common::service_name(app);
    let defaults = match servarr_crds::AppDefaults::try_for_app(&app.spec.app) {
        Ok(d) => d,
        Err(e) => {
            warn!(app = %app.name_any(), error = %e, "sync_admin_credentials: failed to load app defaults");
            return Some(Condition {
                condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                status: "Unknown".to_string(),
                reason: "DefaultsLoadError".to_string(),
                message: e.to_string(),
                last_transition_time: now,
            });
        }
    };
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    let base_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{app_name}.{ns}.svc:{port}"));

    let result: Result<(), String> = match app.spec.app {
        AppType::Sabnzbd => {
            let api_key = match sync_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => {
                    return Some(Condition::fail(
                        condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                        "NoApiKey",
                        TenantSafeMessage::new(
                            "SABnzbd credential sync requires apiKeySecret to be set",
                        ),
                        &now,
                    ));
                }
                Err(cond) => return Some(cond),
            };
            match servarr_api::SabnzbdClient::new(&base_url, &api_key) {
                Ok(c) => c
                    .set_credentials(&username, &password)
                    .await
                    .map_err(|e| e.log_summary()),
                Err(e) => Err(e.log_summary()),
            }
        }
        AppType::Transmission => {
            rpc_auth::verify_credentials(transmission_access, &base_url, &username, &password).await
        }
        AppType::Jellyfin => match servarr_api::JellyfinClient::new(&base_url) {
            Ok(c) => c
                .configure_admin(&username, &password)
                .await
                .map_err(|e| e.log_summary()),
            Err(e) => Err(e.log_summary()),
        },
        AppType::Tautulli => match servarr_api::TautulliClient::new(&base_url) {
            Ok(c) => c
                .set_credentials(&username, &password)
                .await
                .map_err(|e| e.log_summary()),
            Err(e) => Err(e.log_summary()),
        },
        AppType::Seerr => {
            let api_key = match sync_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => {
                    return Some(Condition::fail(
                        condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                        "NoApiKey",
                        TenantSafeMessage::new(
                            "Seerr credential sync requires apiKeySecret to be set",
                        ),
                        &now,
                    ));
                }
                Err(cond) => return Some(cond),
            };
            let c = servarr_api::SeerrClient::new(&base_url, &api_key);
            c.setup_local_auth(&username, &password)
                .await
                .map_err(|e| e.log_summary())
        }
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr => {
            let api_key = match sync_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => String::new(),
                Err(cond) => return Some(cond),
            };
            let app_kind = app_type_to_kind(&app.spec.app)?;
            match servarr_api::ServarrClient::new(&base_url, &api_key, app_kind) {
                Ok(c) => match c.configure_admin(&username, &password).await {
                    Ok(()) => Ok(()),
                    Err(servarr_api::ApiError::ApiResponse { status: 401, .. }) => {
                        // Auth is already enabled and we have no valid API key to reach it.
                        // This can happen if the pod started with stale auth env vars or was
                        // configured out-of-band.  Leave the condition unchanged; the operator
                        // will retry on the next reconcile (triggered by pod/Deployment events).
                        warn!(app = %app.name_any(), "admin-credentials: configure_admin returned 401 — auth already active, no api key");
                        return None;
                    }
                    Err(e) => Err(e.log_summary()),
                },
                Err(e) => Err(e.log_summary()),
            }
        }
        AppType::Bazarr => {
            // Read the operator-managed API key for Bazarr
            let api_key_secret = servarr_resources::common::child_name(app, "api-key");
            let api_key = match servarr_api::read_secret_key(client, ns, &api_key_secret, "api-key")
                .await
            {
                Ok(k) => k,
                Err(e) => {
                    return Some(Condition {
                        condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                        status: "Unknown".to_string(),
                        reason: "ApiKeyReadError".to_string(),
                        message: e.public_summary(),
                        last_transition_time: now,
                    });
                }
            };
            match servarr_api::BazarrClient::new(&base_url, &api_key) {
                Ok(c) => {
                    let password_md5 = format!("{:x}", md5::compute(password.as_bytes()));
                    c.set_credentials(&username, &password_md5)
                        .await
                        .map_err(|e| e.log_summary())
                }
                Err(e) => Err(e.log_summary()),
            }
        }
        // Plex: uses plex.tv account auth, not configurable via operator
        // Maintainerr, Cleanuparr, Houndarr: no admin-credential API exposed (Cleanuparr/
        // Houndarr sync *arr instances, not admin logins; Houndarr logs in with its own
        // separate houndarrSync.adminCredentialsSecret, not this generic mechanism)
        // Unpackerr: config-file driven, no live API at all
        _ => return None,
    };

    Some(match result {
        Ok(()) => Condition::ok(
            condition_types::ADMIN_CREDENTIALS_CONFIGURED,
            "Configured",
            TenantSafeMessage::new("Admin credentials applied successfully"),
            &now,
        ),
        Err(ref msg) => {
            warn!(app = %app.name_any(), error = %msg, "admin-credentials: sync failed");
            Condition::fail(
                condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                "SyncFailed",
                // msg is already sanitizer output (.log_summary() / .public_summary()) from
                // the match arms above, not a raw untrusted string -- category (c) of
                // TenantSafeMessage::new's contract.
                TenantSafeMessage::new(msg.as_str()),
                &now,
            )
        }
    })
}

/// Resolve the API key for a `sync_admin_credentials` arm that authenticates with one
/// (Sabnzbd, Seerr, the *arr family). Prefers the per-reconcile shared resolution (#525);
/// falls back to a direct Secret read when none was passed, so a caller that did not resolve
/// it still gets the pre-#525 behavior. Returns `Ok(Some(key))` on success, `Ok(None)` when
/// `apiKeySecret` is unset — the caller applies its own unset policy (an empty key for the *arr
/// family, a `NoApiKey` failure for SABnzbd/Seerr) — or `Err(cond)` with the shared
/// `ApiKeyReadError` Condition when the Secret read failed.
pub(super) async fn sync_api_key(
    client: &Client,
    ns: &str,
    app: &ServarrApp,
    servarr_access: Option<&ServarrAccess>,
    now: &str,
) -> Result<Option<String>, Condition> {
    if let Some(access) = servarr_access {
        if let Some((public, _log)) = access.secret_read_error() {
            return Err(Condition {
                condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                status: "Unknown".to_string(),
                reason: "ApiKeyReadError".to_string(),
                message: public.to_string(),
                last_transition_time: now.to_string(),
            });
        }
        return Ok(access.api_key().map(str::to_string));
    }
    // No shared resolution: fall back to a direct read (pre-#525 behavior).
    let Some(secret_name) = app.spec.api_key_secret.as_deref() else {
        return Ok(None);
    };
    match servarr_api::read_secret_key(client, ns, secret_name, "api-key").await {
        Ok(k) => Ok(Some(k)),
        Err(e) => Err(Condition {
            condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
            status: "Unknown".to_string(),
            reason: "ApiKeyReadError".to_string(),
            message: e.public_summary(),
            last_transition_time: now.to_string(),
        }),
    }
}
