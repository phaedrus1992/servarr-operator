//! Sync the *arr apps, Seerr, Tautulli and Plex into Maintainerr.

use super::*;
use std::collections::HashSet;

use servarr_api::{ApiError, MaintainerrClient, SecretError};

/// Sync Sonarr, Radarr, Seerr, Tautulli, and Plex into Maintainerr.
///
/// Called on every reconcile when `maintainerr_sync.enabled` is true. Maintainerr holds any number
/// of Sonarr and Radarr servers, and one Seerr and one Tautulli. Plex has no `apiKeySecret`, so it
/// is looked up apart from the other apps and uses the token of `plexTokenSecret`.
///
/// The Sonarr and Radarr servers that Maintainerr already holds are skipped, so repeated
/// reconciles add no duplicates.
///
/// Returns one note for each app that the sync skipped, with the cause.
///
/// # Errors
///
/// Returns a message that names the first failed steps, counts the rest, and then names the
/// skipped instances. A failure of one app does not stop the others, but a failed list of the
/// registered servers stops the sync, to prevent duplicates (#199).
pub(super) async fn sync_maintainerr_servers(
    client: &Client,
    maintainerr: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<Vec<String>, TenantSafeMessage> {
    let name = maintainerr.name_any();
    let target = Target {
        api: maintainerr_client(client, maintainerr, base_url_override).await?,
        name: &name,
    };
    // One entry per failure, so the condition names each of them.
    let mut failed: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let token = plex_token(client, maintainerr, &mut failed, &mut skipped).await;
    let found = discover_apps(client, target_ns)
        .await
        .map_err(|e| with_notes(e, &failed, &skipped))?;
    skipped.extend(
        found
            .keyless
            .iter()
            .filter(|(kind, _)| !matches!(kind, AppType::Lidarr))
            .map(|(kind, app)| format!("{kind} {app} (no apiKeySecret)")),
    );
    failed.extend(
        found
            .unreadable
            .iter()
            .filter(|(kind, ..)| !matches!(kind, AppType::Lidarr))
            .map(|(kind, app, cause)| {
                format!("{kind} {app}: cannot read the API key Secret: {cause}")
            }),
    );
    let plex = match token {
        Some(token) => find_plex(client, target_ns, &name, &mut failed, &mut skipped)
            .await
            .map(|plex| (plex, token)),
        None => None,
    };

    let sync = maintainerr.spec.maintainerr_sync.as_ref();
    if sync.and_then(|s| s.auto_remove).unwrap_or(true) {
        target
            .remove_left_over(&found, target_ns, &mut failed)
            .await;
    }

    let registered = target
        .registered()
        .await
        .map_err(|e| with_notes(e, &failed, &skipped))?;
    let counts = target.register(&found.apps, &registered, &mut failed).await;
    skipped.extend(counts.skipped);
    let plex_configured = match plex {
        Some((plex, token)) => target.set_plex(&plex, &token, &mut failed).await,
        None => false,
    };

    let failures = u32::try_from(failed.len()).unwrap_or(u32::MAX);
    info!(maintainerr = %name, failures, sonarr = counts.sonarr, radarr = counts.radarr,
        plex_configured, ?skipped, "Maintainerr sync complete");
    if failures > 0 {
        let message = failure_text(failures, &failed, &skipped, &counts.in_use);
        return Err(TenantSafeMessage::new(message));
    }
    Ok(skipped)
}

/// Add the failures and the notes that a sync collected to the error that ends it.
fn with_notes(
    error: TenantSafeMessage,
    failed: &[String],
    skipped: &[String],
) -> TenantSafeMessage {
    let mut message = error.to_string();
    if !failed.is_empty() {
        let count = u32::try_from(failed.len()).unwrap_or(u32::MAX);
        let list = cross_app::failure_message(count, "Maintainerr", failed);
        message = format!("{message}. {list}");
    }
    TenantSafeMessage::new(with_skipped_suffix(message, skipped))
}

/// The failed steps, the apps that were skipped, then the Seerr and Tautulli in use.
fn failure_text(failures: u32, failed: &[String], skipped: &[String], in_use: &[String]) -> String {
    let message = cross_app::failure_message(failures, "Maintainerr", failed);
    let message = with_skipped_suffix(message, skipped);
    if in_use.is_empty() {
        return message;
    }
    format!("{message}. In use: {}", in_use.join(", "))
}

/// A client that sends the key of `apiKeySecret` when one is set, for Maintainerr.
async fn maintainerr_client(
    client: &Client,
    maintainerr: &ServarrApp,
    base_url_override: Option<&str>,
) -> Result<MaintainerrClient, TenantSafeMessage> {
    let ns = maintainerr.namespace().unwrap_or_else(|| "default".into());
    // Maintainerr takes its calls with no key, so none is needed (#1184).
    let key = match maintainerr.spec.api_key_secret.as_deref() {
        Some(secret) => servarr_api::read_secret_key(client, &ns, secret, "api-key")
            .await
            .map_err(|e| {
                TenantSafeMessage::new(format!(
                    "failed to read Maintainerr API key: {}. Create the Secret {secret}, or remove \
                     apiKeySecret, because Maintainerr needs no key",
                    e.public_summary()
                ))
            })?,
        None => String::new(),
    };
    let defaults = servarr_crds::AppDefaults::try_for_app(&maintainerr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let service = maintainerr
        .spec
        .service
        .as_ref()
        .unwrap_or(&defaults.service);
    // A service with no port must not give a URL with the wrong port.
    let port = service.ports.first().map(|p| p.port).ok_or_else(|| {
        TenantSafeMessage::new(
            "Maintainerr service spec has no ports; check spec.service or app defaults",
        )
    })?;
    let url = base_url_override.map(str::to_owned).unwrap_or_else(|| {
        let name = servarr_resources::common::service_name(maintainerr);
        format!("http://{name}.{ns}.svc:{port}")
    });
    MaintainerrClient::new(&url, &key).map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to create Maintainerr client: {}",
            e.log_summary()
        ))
    })
}

/// The token of `plexTokenSecret`. A missing Secret means that the user does not use Plex.
///
/// A Kubernetes error, an empty token or a token that is not UTF-8 fails the sync. A missing
/// Secret or key only adds a note to `skipped`, because a retry does not add it.
async fn plex_token(
    client: &Client,
    maintainerr: &ServarrApp,
    failed: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> Option<String> {
    let secret = maintainerr
        .spec
        .maintainerr_sync
        .as_ref()?
        .plex_token_secret
        .as_ref()?;
    let ns = maintainerr.namespace().unwrap_or_else(|| "default".into());
    let name = maintainerr.name_any();
    match servarr_api::read_secret_key(client, &ns, secret, "plex-token").await {
        Ok(token) => return Some(token),
        Err(SecretError::Kube(e)) if servarr_api::k8s::is_kube_not_found(&e) => {
            debug!(maintainerr = %name, %secret, namespace = %ns,
                "Plex token secret not found; Plex will not be configured");
            skipped.push(format!("Plex (the Secret {secret} is not found)"));
        }
        Err(e) => {
            warn!(maintainerr = %name, %secret, namespace = %ns, error = %e.log_summary(),
                "failed to read Plex token secret; Plex will not be configured");
            match e {
                SecretError::Kube(_) => failed.push(format!(
                    "plex token: cannot read the Secret {secret}: {}",
                    e.public_summary()
                )),
                SecretError::EmptyValue { .. } | SecretError::InvalidUtf8 { .. } => {
                    failed.push(format!("plex token: {}", e.public_summary()));
                }
                SecretError::NoData { .. } | SecretError::KeyNotFound { .. } => {
                    skipped.push(format!("Plex (the Secret {secret} has no plex-token key)"));
                }
            }
        }
    }
    None
}

async fn find_plex(
    client: &Client,
    target_ns: &str,
    maintainerr_name: &str,
    failed: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> Option<ServarrApp> {
    let apps = Api::<ServarrApp>::namespaced(client.clone(), target_ns);
    match apps.list(&kube::api::ListParams::default()).await {
        Ok(list) => {
            let (plex, others) = pick_primary(list.items, AppType::Plex);
            if plex.is_none() {
                info!(maintainerr = %maintainerr_name, namespace = %target_ns,
                    "a Plex token is set, but the namespace has no Plex app");
                skipped.push("Plex (the namespace has no Plex app)".to_string());
            }
            skipped.extend(
                others
                    .iter()
                    .map(|app| format!("plex {app} (Maintainerr holds one)")),
            );
            plex
        }
        Err(e) => {
            warn!(maintainerr = %maintainerr_name, error = %kube_err_summary(&e),
                "failed to list apps in target namespace; Plex will not be configured");
            failed.push("plex: cannot list the apps of the target namespace".to_string());
            None
        }
    }
}

/// What one registration pass did.
#[derive(Default)]
struct Registration {
    sonarr: u32,
    radarr: u32,
    /// The instances that Maintainerr cannot hold.
    skipped: Vec<String>,
    /// The Seerr and Tautulli that Maintainerr accepted.
    in_use: Vec<String>,
}

/// The names of the servers that Maintainerr already holds.
struct Registered {
    sonarr: HashSet<String>,
    radarr: HashSet<String>,
}

fn list_failed(step: &str, maintainerr: &str, e: &ApiError) -> TenantSafeMessage {
    let summary = e.log_summary();
    error!(%maintainerr, step, error = %summary,
        "failed to list existing servers from Maintainerr; aborting sync to prevent duplicates");
    let hint = match e {
        ApiError::ApiResponse {
            status: 401 | 403, ..
        } => ". Put the API key of Maintainerr into a Secret and name it in apiKeySecret",
        _ => "",
    };
    TenantSafeMessage::new(format!("{step} failed: {summary}{hint}"))
}

struct Target<'a> {
    api: MaintainerrClient,
    name: &'a str,
}

impl Target<'_> {
    async fn registered(&self) -> Result<Registered, TenantSafeMessage> {
        let sonarr = self
            .api
            .list_sonarr()
            .await
            .map_err(|e| list_failed("list_sonarr", self.name, &e))?;
        let radarr = self
            .api
            .list_radarr()
            .await
            .map_err(|e| list_failed("list_radarr", self.name, &e))?;
        Ok(Registered {
            sonarr: sonarr.into_iter().map(|s| s.name).collect(),
            radarr: radarr.into_iter().map(|s| s.name).collect(),
        })
    }

    /// Remove the Sonarr, Radarr, Seerr and Tautulli whose app is gone.
    async fn remove_left_over(&self, found: &Discovery, namespace: &str, failed: &mut Vec<String>) {
        const KINDS: cross_app::Kinds = &[(AppType::Sonarr, "sonarr"), (AppType::Radarr, "radarr")];
        failed.extend(
            cross_app::remove_left_over(&self.api, self.name, KINDS, found, namespace).await,
        );
        if !found.unreadable.is_empty() || !found.keyless.is_empty() {
            return;
        }
        let (seerr, tautulli) = match self.api.single_urls().await {
            Ok(urls) => urls,
            Err(e) => {
                failed.push(format!("read the settings: {}", e.log_summary()));
                return;
            }
        };
        for (url, app_type, kind) in [
            (seerr, AppType::Seerr, "seerr"),
            (tautulli, AppType::Tautulli, "tautulli"),
        ] {
            let apps = found.apps.iter().filter(|a| a.app_type == app_type);
            if url.is_some_and(|url| cross_app::is_left_over(&url, namespace, apps))
                && let Err(e) = self.api.delete_setting(kind).await
            {
                failed.push(format!("remove {kind}: {}", e.log_summary()));
            }
        }
    }

    /// Register the discovered apps.
    async fn register(
        &self,
        apps: &[DiscoveredApp],
        registered: &Registered,
        failed: &mut Vec<String>,
    ) -> Registration {
        let mut single: Vec<AppType> = Vec::new();
        let mut done = Registration::default();
        for app in apps {
            let result = match app.app_type {
                AppType::Sonarr if !registered.sonarr.contains(&app.name) => self
                    .api
                    .add_sonarr(&app.name, &app.base_url(), &app.api_key)
                    .await
                    .map(|_| ()),
                AppType::Radarr if !registered.radarr.contains(&app.name) => self
                    .api
                    .add_radarr(&app.name, &app.base_url(), &app.api_key)
                    .await
                    .map(|_| ()),
                AppType::Seerr | AppType::Tautulli if single.contains(&app.app_type) => {
                    info!(maintainerr = %self.name, app = %app.name, app_type = %app.app_type,
                        "Maintainerr holds one instance of this type; skipping the app");
                    let prefix = format!("{} ", app.app_type);
                    let holder = done.in_use.iter().find(|used| used.starts_with(&prefix));
                    done.skipped.push(format!(
                        "{} {} (Maintainerr holds {})",
                        app.app_type,
                        app.name,
                        holder.map_or("one", String::as_str)
                    ));
                    continue;
                }
                AppType::Seerr => self.api.set_seerr(&app.base_url(), &app.api_key).await,
                AppType::Tautulli => self.api.set_tautulli(&app.base_url(), &app.api_key).await,
                _ => continue,
            };
            match result {
                Ok(()) => {
                    info!(maintainerr = %self.name, app = %app.name, app_type = %app.app_type,
                        "synced an app into Maintainerr");
                    match app.app_type {
                        AppType::Sonarr => done.sonarr += 1,
                        AppType::Radarr => done.radarr += 1,
                        _ => {
                            single.push(app.app_type.clone());
                            done.in_use.push(format!("{} {}", app.app_type, app.name));
                        }
                    }
                }
                Err(e) => {
                    let summary = e.log_summary();
                    warn!(maintainerr = %self.name, app = %app.name, app_type = %app.app_type,
                        error = %summary, "failed to sync an app to Maintainerr");
                    failed.push(format!("{} {}: {summary}", app.app_type, app.name));
                }
            }
        }
        done
    }

    /// Set the Plex server. Maintainerr refuses the server settings until it holds a token (#156).
    async fn set_plex(&self, plex: &ServarrApp, token: &str, failed: &mut Vec<String>) -> bool {
        let name = plex.name_any();
        let service = match plex_service(plex) {
            Ok(service) => service,
            Err(e) => {
                warn!(maintainerr = %self.name, plex = %name, error = %e,
                    "failed to load app defaults for Plex");
                failed.push(format!("plex {name}: cannot load the app defaults"));
                return false;
            }
        };
        let Some(port) = service.ports.first().map(|p| p.port as u16) else {
            warn!(maintainerr = %self.name, plex = %name,
                "Plex service spec has no ports; cannot sync to Maintainerr");
            failed.push(format!("plex {name}: the Service has no ports"));
            return false;
        };
        let ns = plex.namespace().unwrap_or_else(|| "default".into());
        let host = format!("{}.{ns}.svc", servarr_resources::common::service_name(plex));
        info!(maintainerr = %self.name, plex = %name, "syncing Plex into Maintainerr");
        if let Err(e) = self.api.set_plex_token(token).await {
            let summary = e.log_summary();
            warn!(maintainerr = %self.name, plex = %name, error = %summary,
                "failed to set Plex token in Maintainerr");
            failed.push(format!("plex {name} token: {summary}"));
            return false;
        }
        if let Err(e) = self.api.set_plex(&host, port).await {
            let summary = e.log_summary();
            warn!(maintainerr = %self.name, plex = %name, error = %summary,
                "failed to set Plex hostname/port in Maintainerr");
            failed.push(format!("plex {name} address: {summary}"));
            return false;
        }
        true
    }
}

fn plex_service(plex: &ServarrApp) -> Result<servarr_crds::ServiceSpec, String> {
    if let Some(service) = plex.spec.service.as_ref() {
        return Ok(service.clone());
    }
    servarr_crds::AppDefaults::try_for_app(&plex.spec.app)
        .map(|defaults| defaults.service)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn found(name: &str, app_type: AppType) -> DiscoveredApp {
        DiscoveredApp {
            name: name.to_string(),
            uid: name.to_string(),
            app_type,
            host: format!("{name}.test.svc"),
            port: 80,
            api_key: "k".to_string(),
            instance: None,
        }
    }

    #[test]
    fn a_failure_still_names_the_skipped_instances() {
        let failed = ["radarr movies: refused".to_string()];
        let skipped = ["seerr seerr-b (Maintainerr holds seerr seerr-a)".to_string()];

        assert!(
            failure_text(1, &failed, &skipped, &[])
                .ends_with(". Skipped: seerr seerr-b (Maintainerr holds seerr seerr-a)")
        );
        let in_use = failure_text(1, &failed, &[], &["seerr main".to_string()]);
        assert!(in_use.ends_with(". In use: seerr main"), "{in_use}");
        assert!(!in_use.contains("Skipped"), "{in_use}");
    }

    #[tokio::test]
    async fn a_refused_app_is_named_and_the_next_instance_is_tried() {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let target = Target {
            api: MaintainerrClient::new(&server.uri(), "key").expect("client"),
            name: "maintainerr",
        };
        let apps = [
            found("sonarr", AppType::Sonarr),
            found("held", AppType::Radarr),
            found("seerr-a", AppType::Seerr),
            found("seerr-b", AppType::Seerr),
        ];
        let registered = Registered {
            sonarr: HashSet::new(),
            radarr: HashSet::from(["held".to_string()]),
        };
        let mut failed = Vec::new();

        let done = target.register(&apps, &registered, &mut failed).await;

        assert_eq!((done.sonarr, done.radarr, done.skipped.len()), (0, 0, 0));
        let named: Vec<_> = failed.iter().filter_map(|f| f.split(':').next()).collect();
        assert_eq!(named, ["sonarr sonarr", "seerr seerr-a", "seerr seerr-b"]);
    }

    #[tokio::test]
    async fn a_second_seerr_and_tautulli_are_reported_as_skipped() {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": "OK", "code": 1, "message": ""
            })))
            .mount(&server)
            .await;
        let target = Target {
            api: MaintainerrClient::new(&server.uri(), "key").expect("client"),
            name: "maintainerr",
        };
        let apps = [
            found("seerr-a", AppType::Seerr),
            found("seerr-b", AppType::Seerr),
            found("tautulli-a", AppType::Tautulli),
            found("tautulli-b", AppType::Tautulli),
        ];
        let registered = Registered {
            sonarr: HashSet::new(),
            radarr: HashSet::new(),
        };
        let mut failed = Vec::new();

        let skipped = target
            .register(&apps, &registered, &mut failed)
            .await
            .skipped;

        assert_eq!(failed, Vec::<String>::new());
        assert_eq!(
            skipped,
            [
                "seerr seerr-b (Maintainerr holds seerr seerr-a)",
                "tautulli tautulli-b (Maintainerr holds tautulli tautulli-a)"
            ]
        );
    }
}
