//! API key Secret and admin credential sync.

use super::*;
use crate::apply_error::apply_error;

/// Create the API key Secret the first time `apiKeySecret` is reconciled.
///
/// A random 32-character alphanumeric key is generated and stored as `api-key` in the Secret.
/// For Sonarr, Radarr, Lidarr and Prowlarr the deployment builder sets it as the
/// `<APP>__AUTH__APIKEY` variable, so the app uses the operator-managed key from its first start.
///
/// The Secret is owned by the ServarrApp so it is garbage-collected when the
/// ServarrApp is deleted.  An existing Secret is never touched.
pub(super) async fn ensure_api_key_secret(client: &Client, app: &ServarrApp) -> Result<(), Error> {
    let ns = servarr_resources::common::app_namespace(app);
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

    // Seerr and Maintainerr make their own keys, so a random one in the Secret cannot work.
    if matches!(app.spec.app, AppType::Seerr | AppType::Maintainerr) {
        return Ok(());
    }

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
        .map_err(apply_error(format!("Secret {secret_name}")))?;

    Ok(())
}

/// Patch a hash of the admin Secret's `resourceVersion` onto the pod template.
///
/// When the Secret changes, the pods roll, and the next pass writes the account over the API of
/// the app.
///
/// Returns the reason when the Secret read fails, so that the pods do not roll on this pass. A
/// missing Secret returns no reason, because the credential sync reports it.
pub(super) async fn patch_admin_credentials_checksum(
    client: &Client,
    app: &ServarrApp,
    secret_name: &str,
) -> Result<Option<TenantSafeMessage>, Error> {
    let ns = servarr_resources::common::app_namespace(app);
    let ns = ns.as_str();
    use sha2::{Digest, Sha256};

    // The hash is of the resourceVersion, because a hash of the credentials can be attacked
    // offline.
    let secret_api = Api::<Secret>::namespaced(client.clone(), ns);
    let secret = match secret_api.get(secret_name).await {
        Ok(s) => s,
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {
            debug!(app = %app.name_any(), secret = %secret_name,
                "admin-credentials: no Secret, so there is no checksum");
            return Ok(None);
        }
        Err(e) => {
            warn!(
                app = %app.name_any(),
                secret = %secret_name,
                error = %kube_err_summary(&e),
                "admin-credentials: failed to fetch secret for checksum"
            );
            return Ok(Some(TenantSafeMessage::new(format!(
                "Cannot read the Secret {secret_name}, so the pods do not roll on a change of \
                 it: {}",
                kube_err_public_summary(&e)
            ))));
        }
    };

    let Some(resource_version) = secret.metadata.resource_version else {
        warn!(
            app = %app.name_any(),
            secret = %secret_name,
            "admin-credentials: Secret missing resourceVersion"
        );
        return Ok(None);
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
        .map_err(apply_error(format!("Deployment {name}")))?;

    Ok(None)
}

/// Write the admin account of `app` over the API of the app.
///
/// The Servarr v3 apps and Prowlarr also get it here, and their checksum annotation only rolls
/// the pods. For Transmission this checks the account that the pod wrote at its start. An app
/// with no account API gets no condition.
///
/// This is idempotent and safe to call on every reconcile cycle. It does not limit how often the
/// Transmission check runs, because a limit hides a pod restart without authentication (#517).
pub(super) async fn sync_admin_credentials(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
    transmission_access: Option<&Result<TransmissionAccess, String>>,
    servarr_access: Option<&ServarrAccess>,
) -> Option<Condition> {
    let ns = servarr_resources::common::app_namespace(app);
    let secret_name = &app.spec.admin_credentials.as_ref()?.secret_name;
    let now = chrono_now();

    // One request, so a rotation between two reads cannot mix an old and a new value.
    let keys = ["username", "password"];
    let read = servarr_api::read_secret_keys(client, &ns, secret_name, keys).await;
    let [username, password] = match read {
        Ok(values) => values,
        Err(e) => {
            warn!(
                app = %app.name_any(), secret = %secret_name, error = %e.log_summary(),
                "admin-credentials: failed to read the account"
            );
            let message = format!(
                "Cannot read the Secret {secret_name}: {}",
                e.public_summary()
            );
            return Some(unknown("SecretReadError", message, &now));
        }
    };
    let base_url = match admin_base_url(app, &ns, base_url_override) {
        Ok(url) => url,
        Err(condition) => return Some(unknown("DefaultsLoadError", condition, &now)),
    };
    let account = Account {
        client,
        app,
        ns: &ns,
        base_url,
        username,
        password,
        now: &now,
        servarr_access,
    };
    match account.apply(transmission_access).await {
        Ok(()) => Some(Condition::ok(
            condition_types::ADMIN_CREDENTIALS_CONFIGURED,
            "Configured",
            TenantSafeMessage::new("Admin credentials applied successfully"),
            &now,
        )),
        Err(Failure::Sync(msg)) => {
            warn!(app = %app.name_any(), error = %msg, "admin-credentials: sync failed");
            Some(Condition::fail(
                condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                "SyncFailed",
                // msg is already sanitizer output (.log_summary() / .public_summary()), so it
                // is category (c) of TenantSafeMessage::new's contract.
                TenantSafeMessage::new(msg),
                &now,
            ))
        }
        Err(Failure::Report(condition)) => Some(*condition),
        Err(Failure::Silent) => None,
    }
}

fn unknown(reason: &str, message: String, now: &str) -> Condition {
    Condition {
        condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
        status: "Unknown".to_string(),
        reason: reason.to_string(),
        message,
        last_transition_time: now.to_string(),
    }
}

fn admin_base_url(app: &ServarrApp, ns: &str, over: Option<&str>) -> Result<String, String> {
    if let Some(url) = over {
        return Ok(url.to_owned());
    }
    let defaults = servarr_crds::AppDefaults::try_for_app(&app.spec.app).map_err(|e| {
        warn!(app = %app.name_any(), error = %e, "sync_admin_credentials: failed to load app defaults");
        e.to_string()
    })?;
    let service = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = service.url_port();
    let app_name = servarr_resources::common::service_name(app);
    Ok(format!("http://{app_name}.{ns}.svc:{port}"))
}

/// Why the account did not reach the app.
enum Failure {
    /// The app refused the write, or the client did not start. The text is safe for a tenant.
    Sync(String),
    /// A step before the write failed, and it names its own condition.
    Report(Box<Condition>),
    /// The condition stays as it is.
    Silent,
}

fn jellyfin_refusal(retry_at: &str) -> Failure {
    Failure::Sync(format!(
        "Jellyfin refuses the user name and the password of the admin Secret. Set the same \
         account in Jellyfin, and do not rename the user. The next attempt is at {retry_at}"
    ))
}

fn sync_failed(e: servarr_api::ApiError) -> Failure {
    Failure::Sync(e.log_summary())
}

struct Account<'a> {
    client: &'a Client,
    app: &'a ServarrApp,
    ns: &'a str,
    base_url: String,
    username: String,
    password: String,
    now: &'a str,
    servarr_access: Option<&'a ServarrAccess>,
}

impl Account<'_> {
    async fn apply(
        &self,
        transmission_access: Option<&Result<TransmissionAccess, String>>,
    ) -> Result<(), Failure> {
        match self.app.spec.app {
            AppType::Sabnzbd => self.sabnzbd().await,
            AppType::Transmission => rpc_auth::verify_credentials(
                transmission_access,
                &self.base_url,
                &self.username,
                &self.password,
            )
            .await
            .map_err(Failure::Sync),
            AppType::Jellyfin => self.jellyfin().await,
            AppType::Tautulli => self.tautulli().await,
            AppType::Seerr => self.seerr().await,
            AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr => {
                self.servarr().await
            }
            AppType::Bazarr => self.bazarr().await,
            // Plex uses a plex.tv account. Maintainerr, Cleanuparr and Houndarr have no
            // admin-credential API here, and Unpackerr has no live API.
            _ => Err(Failure::Silent),
        }
    }

    async fn api_key(&self) -> Result<Option<String>, Failure> {
        sync_api_key(
            self.client,
            self.ns,
            self.app,
            self.servarr_access,
            self.now,
        )
        .await
        .map_err(|condition| Failure::Report(Box::new(condition)))
    }

    async fn required_api_key(&self, kind: &str) -> Result<String, Failure> {
        self.api_key().await?.ok_or_else(|| {
            Failure::Report(Box::new(Condition::fail(
                condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                "NoApiKey",
                TenantSafeMessage::new(format!(
                    "{kind} credential sync requires apiKeySecret to be set"
                )),
                self.now,
            )))
        })
    }

    async fn sabnzbd(&self) -> Result<(), Failure> {
        let api_key = self.required_api_key("SABnzbd").await?;
        let client =
            servarr_api::SabnzbdClient::new(&self.base_url, &api_key).map_err(sync_failed)?;
        client
            .set_credentials(&self.username, &self.password)
            .await
            .map_err(sync_failed)
    }

    /// The login check of this account on this app.
    fn check_key(&self) -> String {
        login_checks::key(self.app, &self.base_url, &self.username, &self.password)
    }

    async fn jellyfin(&self) -> Result<(), Failure> {
        let key = self.check_key();
        login_checks::forget_other_accounts(&key);
        let refused = login_checks::REFUSED.held(&key);
        if refused.is_some() || login_checks::PASSED.held(&key).is_some() {
            // A new config volume opens the setup wizard again.
            if !self.jellyfin_wizard_is_open().await? {
                return refused.map_or(Ok(()), |hold| Err(jellyfin_refusal(&hold.retry_at)));
            }
        }
        self.set_jellyfin_account(&key).await?;
        applied_admin::remember_password(self.client, self.app, self.ns, &self.password)
            .await
            .map_err(|e| {
                warn!(app = %self.app.name_any(), error = %e,
                    "admin-credentials: cannot keep the applied password");
                Failure::Sync(format!(
                    "Jellyfin has the account, but the operator cannot keep it: {}",
                    e.public_summary()
                ))
            })?;
        login_checks::REFUSED.forget(&key);
        login_checks::wait(&login_checks::PASSED, &key);
        Ok(())
    }

    /// This request needs no login.
    async fn jellyfin_wizard_is_open(&self) -> Result<bool, Failure> {
        servarr_api::JellyfinClient::new(&self.base_url)
            .map_err(sync_failed)?
            .startup_pending()
            .await
            .map_err(sync_failed)
    }

    async fn set_jellyfin_account(&self, key: &str) -> Result<(), Failure> {
        // Jellyfin needs the old password to set a new one. A Secret that cannot be read stops
        // the pass before a login, so no failed login counts against the account. The setup
        // wizard needs no old password, and it must not stay open.
        let previous = match self.applied_password().await {
            Ok(previous) => previous,
            Err(_) if matches!(self.jellyfin_wizard_is_open().await, Ok(true)) => None,
            Err(failure) => return Err(failure),
        };
        let client = servarr_api::JellyfinClient::new(&self.base_url).map_err(sync_failed)?;
        let mut result = client.configure_admin(&self.username, &self.password).await;
        if let Err(servarr_api::ApiError::ApiResponse { status: 401, .. }) = result
            && let Some(old) = previous.filter(|old| *old != self.password)
        {
            result = client
                .change_password(&self.username, &old, &self.password)
                .await;
        }
        result.map_err(|e| match e {
            servarr_api::ApiError::ApiResponse { status: 401, .. } => {
                jellyfin_refusal(&login_checks::wait(&login_checks::REFUSED, key))
            }
            other => sync_failed(other),
        })
    }

    async fn applied_password(&self) -> Result<Option<String>, Failure> {
        applied_admin::applied_password(self.client, self.app, self.ns)
            .await
            .map_err(|e| {
                warn!(app = %self.app.name_any(), error = %e,
                    "admin-credentials: cannot read the applied password");
                let message = format!(
                    "Cannot read the Secret {}-applied-admin, which holds the last applied \
                     password: {}",
                    self.app.name_any(),
                    e.public_summary()
                );
                Failure::Report(Box::new(unknown("SecretReadError", message, self.now)))
            })
    }

    async fn tautulli(&self) -> Result<(), Failure> {
        let key = self.check_key();
        login_checks::forget_other_accounts(&key);
        if login_checks::PASSED.held(&key).is_some() {
            return Ok(());
        }
        let client = servarr_api::TautulliClient::new(&self.base_url).map_err(sync_failed)?;
        // The init container writes the login. This call checks that Tautulli takes it.
        client
            .login(&self.username, &self.password)
            .await
            .map_err(|e| match e {
                servarr_api::ApiError::ApiResponse { status: 401, .. } => Failure::Sync(
                    "Tautulli refuses the login of the admin Secret. The pod writes it at \
                     start, so read the tautulli-credentials lines of the pod log"
                        .into(),
                ),
                other => sync_failed(other),
            })?;
        login_checks::wait(&login_checks::PASSED, &key);
        Ok(())
    }

    async fn seerr(&self) -> Result<(), Failure> {
        // Seerr has no user before its setup, and it signs a user in by email, not by the
        // user name of the Secret.
        warn!(app = %self.app.name_any(), "admin-credentials: Seerr takes no adminCredentials");
        Err(Failure::Report(Box::new(Condition::fail(
            condition_types::ADMIN_CREDENTIALS_CONFIGURED,
            "NotSupported",
            TenantSafeMessage::new(
                "Seerr takes no adminCredentials. Finish the setup in the web page of Seerr, \
                 and remove adminCredentials from this app",
            ),
            self.now,
        ))))
    }

    /// A 401 means that authentication is on and the operator holds no valid API key, for
    /// example after a configuration outside the operator. A later pass tries again.
    async fn servarr(&self) -> Result<(), Failure> {
        // A first run takes the call with no key, so the request goes out either way.
        let key = self.api_key().await?;
        let keyless = key.is_none();
        let api_key = key.unwrap_or_default();
        let kind = app_type_to_kind(&self.app.spec.app).ok_or(Failure::Silent)?;
        let client =
            servarr_api::ServarrClient::new(&self.base_url, &api_key, kind).map_err(sync_failed)?;
        match client.configure_admin(&self.username, &self.password).await {
            Err(servarr_api::ApiError::ApiResponse { status: 401, .. }) => {
                let (reason, message) = if keyless {
                    (
                        "NoApiKey",
                        "The app has authentication on. Set spec.apiKeySecret to a Secret that \
                         holds the key of the app as api-key",
                    )
                } else {
                    (
                        "ApiKeyRejected",
                        "The app refuses the key in apiKeySecret. Set api-key to the key of \
                         the app, with no line break at its end. The app keeps a line \
                         break as part of the key",
                    )
                };
                warn!(app = %self.app.name_any(), reason,
                    "admin-credentials: configure_admin returned 401");
                Err(Failure::Report(Box::new(Condition::fail(
                    condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                    reason,
                    TenantSafeMessage::new(message),
                    self.now,
                ))))
            }
            other => other.map_err(sync_failed),
        }
    }

    /// Bazarr takes the operator-managed API key.
    async fn bazarr(&self) -> Result<(), Failure> {
        if bazarr_account::bazarr_changes(&self.username, &self.password) {
            warn!(app = %self.app.name_any(), "admin-credentials: Bazarr cannot store the admin account, not set");
            return Err(Failure::Report(Box::new(Condition::fail(
                condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                "UnusableCredentials",
                TenantSafeMessage::new(
                    "The login was not set. Bazarr changes true, false, None, null and undefined, \
                     and a user name such as 007 or 1_000. Change the value in the admin Secret",
                ),
                self.now,
            ))));
        }
        let secret = servarr_resources::common::child_name(self.app, "api-key");
        let api_key = servarr_api::read_secret_key(self.client, self.ns, &secret, "api-key")
            .await
            .map_err(|e| {
                warn!(app = %self.app.name_any(), error = %e.public_summary(),
                    "admin-credentials: cannot read the Bazarr API key");
                let condition = unknown("ApiKeyReadError", e.public_summary(), self.now);
                Failure::Report(Box::new(condition))
            })?;
        let client =
            servarr_api::BazarrClient::new(&self.base_url, &api_key).map_err(sync_failed)?;
        client
            .set_credentials(&self.username, &self.password)
            .await
            .map_err(sync_failed)?;
        // Bazarr answers a write with 204 even when the account that it stored differs (#1162).
        client
            .login(&self.username, &self.password)
            .await
            .map_err(|e| match e {
                servarr_api::ApiError::ApiResponse { status: 403, .. } => Failure::Sync(
                    "Bazarr saved the account and then refused its login. Change the user \
                         name or the password in the admin Secret"
                        .into(),
                ),
                other => Failure::Sync(format!(
                    "Bazarr saved the account, but the login check failed: {}",
                    other.log_summary()
                )),
            })
    }
}

/// Resolve the API key for a `sync_admin_credentials` arm that authenticates with one
/// (Sabnzbd, the *arr family). Prefers the per-reconcile shared resolution (#525);
/// falls back to a direct Secret read when none was passed, so a caller that did not resolve
/// it still gets the pre-#525 behavior. Returns `Ok(Some(key))` on success, `Ok(None)` when
/// `apiKeySecret` is unset — the caller applies its own unset policy (an empty key for the *arr
/// family, a `NoApiKey` failure for SABnzbd) — or `Err(cond)` with the shared
/// `ApiKeyReadError` Condition when the Secret read failed.
async fn sync_api_key(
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

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::ByteString;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const SECRETS: &str = "/api/v1/namespaces/test/secrets";

    async fn mount_secret(server: &MockServer, name: &str, data: &[(&str, &str)]) {
        let secret = Secret {
            data: Some(
                data.iter()
                    .map(|(k, v)| (k.to_string(), ByteString(v.as_bytes().to_vec())))
                    .collect(),
            ),
            ..Default::default()
        };
        Mock::given(method("GET"))
            .and(path(format!("{SECRETS}/{name}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(secret))
            .mount(server)
            .await;
    }

    /// Run the sync of one app against a server that answers every other request with `status`.
    async fn sync(app_type: &str, account: bool, status: u16) -> Option<Condition> {
        let server = MockServer::start().await;
        if account {
            mount_secret(&server, "admin", &[("username", "u"), ("password", "p")]).await;
        }
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(status))
            .with_priority(10)
            .mount(&server)
            .await;
        let app: ServarrApp = serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": "app", "namespace": "test" },
            "spec": { "app": app_type, "adminCredentials": { "secretName": "admin" } }
        }))
        .expect("app");
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        let client = Client::try_from(config).expect("client");
        sync_admin_credentials(&client, &app, Some(&server.uri()), None, None).await
    }

    fn reason(condition: Option<Condition>) -> (String, String) {
        let condition = condition.expect("a condition");
        (condition.status, condition.reason)
    }

    #[tokio::test]
    async fn each_failed_step_names_its_reason() {
        // Jellyfin reads the applied password before it logs in.
        for (app_type, account, expected) in [
            ("Jellyfin", false, ("Unknown", "SecretReadError")),
            ("Sabnzbd", true, ("False", "NoApiKey")),
            ("Seerr", true, ("False", "NotSupported")),
            ("Bazarr", true, ("Unknown", "ApiKeyReadError")),
            ("Jellyfin", true, ("Unknown", "SecretReadError")),
            ("Tautulli", true, ("False", "SyncFailed")),
            ("Sonarr", true, ("False", "SyncFailed")),
            ("Transmission", true, ("False", "SyncFailed")),
        ] {
            let (status, why) = reason(sync(app_type, account, 500).await);
            assert_eq!((status.as_str(), why.as_str()), expected, "{app_type}");
        }
    }

    /// The annotation patches that one checksum call makes.
    async fn checksum_patches(resource_version: Option<&str>) -> Vec<serde_json::Value> {
        let server = MockServer::start().await;
        let mut secret = serde_json::json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": { "name": "admin", "namespace": "test" }
        });
        if let Some(version) = resource_version {
            secret["metadata"]["resourceVersion"] = version.into();
        }
        Mock::given(method("GET"))
            .and(path(format!("{SECRETS}/admin")))
            .respond_with(ResponseTemplate::new(200).set_body_json(secret))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "apps/v1", "kind": "Deployment", "metadata": { "name": "app" }
            })))
            .mount(&server)
            .await;
        let app: ServarrApp = serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": "app", "namespace": "test" },
            "spec": { "app": "Sonarr" }
        }))
        .expect("app");
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        let client = Client::try_from(config).expect("client");
        patch_admin_credentials_checksum(&client, &app, "admin")
            .await
            .expect("checksum");
        server
            .received_requests()
            .await
            .expect("requests")
            .iter()
            .filter(|r| r.method.as_str() == "PATCH")
            .map(|r| serde_json::from_slice(&r.body).expect("patch body"))
            .collect()
    }

    #[tokio::test]
    async fn the_checksum_follows_the_resource_version_of_the_secret() {
        let annotation = |patches: Vec<serde_json::Value>| {
            patches[0]["spec"]["template"]["metadata"]["annotations"]
                ["servarr.dev/admin-credentials-checksum"]
                .clone()
        };
        let first = annotation(checksum_patches(Some("1")).await);
        assert_ne!(first, annotation(checksum_patches(Some("2")).await));
        assert!(checksum_patches(None).await.is_empty());
    }

    #[tokio::test]
    async fn a_refused_secret_read_is_reported_and_nothing_is_patched() {
        for (status, reported) in [(403, true), (404, false)] {
            let server = MockServer::start().await;
            Mock::given(wiremock::matchers::any())
                .respond_with(
                    ResponseTemplate::new(status).set_body_json(serde_json::json!({
                        "apiVersion": "v1", "kind": "Status", "code": status, "status": "Failure"
                    })),
                )
                .mount(&server)
                .await;
            let app: ServarrApp = serde_json::from_value(serde_json::json!({
                "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
                "metadata": { "name": "app", "namespace": "test" },
                "spec": { "app": "Sonarr" }
            }))
            .expect("app");
            let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
            let client = Client::try_from(config).expect("client");

            let reason = patch_admin_credentials_checksum(&client, &app, "admin")
                .await
                .expect("checksum");

            assert_eq!(reason.is_some(), reported, "{status}");
            let requests = server.received_requests().await.expect("requests");
            assert!(requests.iter().all(|r| r.method.as_str() != "PATCH"));
        }
    }

    #[tokio::test]
    async fn an_app_without_an_admin_api_gets_no_condition() {
        assert!(sync("Plex", true, 500).await.is_none());
    }

    fn status(code: u16) -> ResponseTemplate {
        ResponseTemplate::new(code).set_body_json(serde_json::json!({
            "apiVersion": "v1", "kind": "Status", "code": code, "status": "Failure",
            "reason": if code == 404 { "NotFound" } else { "Forbidden" }
        }))
    }

    /// A Jellyfin that is past its setup wizard, with the applied-password Secret.
    async fn jellyfin(login_status: u16, applied: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("{SECRETS}/app-applied-admin")))
            .respond_with(applied)
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(format!("{SECRETS}/app-applied-admin")))
            .respond_with(ResponseTemplate::new(200).set_body_json(Secret::default()))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/Users/AuthenticateByName"))
            .respond_with(
                ResponseTemplate::new(login_status).set_body_json(serde_json::json!({
                    "AccessToken": "token", "User": { "Id": "user" }
                })),
            )
            .mount(&server)
            .await;
        server
    }

    /// The admin Secret holds `password` for the next read.
    async fn password_for_one_pass(server: &MockServer, password: &str) {
        let secret = Secret {
            data: Some(
                [("username", "u"), ("password", password)]
                    .map(|(k, v)| (k.to_string(), ByteString(v.as_bytes().to_vec())))
                    .into(),
            ),
            ..Default::default()
        };
        Mock::given(method("GET"))
            .and(path(format!("{SECRETS}/admin")))
            .respond_with(ResponseTemplate::new(200).set_body_json(secret))
            .up_to_n_times(1)
            .mount(server)
            .await;
    }

    /// One reconcile. The holds are global and a mock server can get the address of an earlier
    /// one, so each test has its own `uid`.
    async fn jellyfin_pass(server: &MockServer, uid: &str) -> Option<Condition> {
        let app: ServarrApp = serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": "app", "namespace": "test", "uid": uid },
            "spec": { "app": "Jellyfin", "adminCredentials": { "secretName": "admin" } }
        }))
        .expect("app");
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        let client = Client::try_from(config).expect("client");
        sync_admin_credentials(&client, &app, Some(&server.uri()), None, None).await
    }

    async fn requests_to(server: &MockServer, wanted: &str) -> usize {
        let requests = server.received_requests().await.expect("requests");
        requests.iter().filter(|r| r.url.path() == wanted).count()
    }

    async fn wizard_writes(server: &MockServer) -> usize {
        let requests = server.received_requests().await.expect("requests");
        requests
            .iter()
            .filter(|r| r.method.as_str() == "POST" && r.url.path() == "/Startup/Configuration")
            .count()
    }

    async fn open_the_wizard(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/Startup/Configuration"))
            .respond_with(ResponseTemplate::new(200))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn a_password_that_returns_to_an_earlier_one_is_checked_again() {
        let server = jellyfin(200, status(404)).await;
        for password in ["first", "second", "first", "first"] {
            password_for_one_pass(&server, password).await;
            let condition = jellyfin_pass(
                &server,
                "a_password_that_returns_to_an_earlier_one_is_checked_again",
            )
            .await;
            assert_eq!(reason(condition).0, "True", "{password}");
        }
        // The last pass is inside the hour of the same password.
        assert_eq!(requests_to(&server, "/Users/AuthenticateByName").await, 3);
    }

    #[tokio::test]
    async fn an_open_setup_wizard_ends_each_hold() {
        for (login_status, first_pass) in [(200, "True"), (401, "False")] {
            let server = jellyfin(login_status, status(404)).await;
            password_for_one_pass(&server, "first").await;
            assert_eq!(
                reason(
                    jellyfin_pass(
                        &server,
                        &format!("an_open_setup_wizard_ends_each_hold-{login_status}")
                    )
                    .await
                )
                .0,
                first_pass
            );
            assert_eq!(wizard_writes(&server).await, 0);

            open_the_wizard(&server).await;
            password_for_one_pass(&server, "first").await;
            jellyfin_pass(
                &server,
                &format!("an_open_setup_wizard_ends_each_hold-{login_status}"),
            )
            .await;
            assert_eq!(wizard_writes(&server).await, 1, "{login_status}");
        }
    }

    /// The wizard answers each request, and `login` answers the first login only.
    #[tokio::test]
    async fn a_setup_that_works_ends_the_refusal_of_the_account() {
        let uid = "a_setup_that_works_ends_the_refusal";
        let server = jellyfin(200, status(404)).await;
        Mock::given(method("POST"))
            .and(path("/Users/AuthenticateByName"))
            .respond_with(ResponseTemplate::new(401))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        password_for_one_pass(&server, "first").await;
        assert_eq!(reason(jellyfin_pass(&server, uid).await).0, "False");

        // A new config volume: the wizard is open for one pass, and then it is done.
        Mock::given(method("GET"))
            .and(path("/Startup/Configuration"))
            .respond_with(ResponseTemplate::new(200))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        for route in [
            "/Startup/Configuration",
            "/Startup/User",
            "/Startup/RemoteAccess",
            "/Startup/Complete",
        ] {
            Mock::given(method("POST"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;
        }
        for _ in 0..2 {
            password_for_one_pass(&server, "first").await;
            assert_eq!(reason(jellyfin_pass(&server, uid).await).0, "True");
        }
    }

    #[tokio::test]
    async fn a_damaged_applied_password_does_not_leave_the_wizard_open() {
        let server = jellyfin(200, status(403)).await;
        open_the_wizard(&server).await;
        password_for_one_pass(&server, "first").await;
        jellyfin_pass(&server, "a_damaged_applied_password").await;
        assert_eq!(wizard_writes(&server).await, 1);
    }

    #[tokio::test]
    async fn a_server_that_starts_keeps_the_hold_and_gets_no_login() {
        let uid = "a_server_that_starts";
        let server = jellyfin(200, status(404)).await;
        password_for_one_pass(&server, "first").await;
        assert_eq!(reason(jellyfin_pass(&server, uid).await).0, "True");

        Mock::given(method("GET"))
            .and(path("/Startup/Configuration"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        password_for_one_pass(&server, "first").await;
        assert_eq!(reason(jellyfin_pass(&server, uid).await).1, "SyncFailed");
        assert_eq!(requests_to(&server, "/Users/AuthenticateByName").await, 1);
        assert_eq!(wizard_writes(&server).await, 0);
    }

    #[tokio::test]
    async fn a_refused_login_is_held_for_the_same_account() {
        let server = jellyfin(401, status(404)).await;
        for _ in 0..2 {
            password_for_one_pass(&server, "first").await;
            assert_eq!(
                reason(
                    jellyfin_pass(&server, "a_refused_login_is_held_for_the_same_account").await
                )
                .1,
                "SyncFailed"
            );
        }
        assert_eq!(requests_to(&server, "/Users/AuthenticateByName").await, 1);
    }

    #[tokio::test]
    async fn an_applied_password_that_cannot_be_read_sends_no_login() {
        let server = jellyfin(401, status(403)).await;
        for _ in 0..2 {
            password_for_one_pass(&server, "first").await;
            assert_eq!(
                reason(
                    jellyfin_pass(
                        &server,
                        "an_applied_password_that_cannot_be_read_sends_no_login"
                    )
                    .await
                )
                .1,
                "SecretReadError"
            );
        }
        assert_eq!(requests_to(&server, "/Users/AuthenticateByName").await, 0);
    }
}
