//! Sync Sonarr and Radarr into Bazarr.

use super::*;
use servarr_api::{ApiError, BazarrClient};

/// Sync Bazarr's Sonarr/Radarr integration via POST /api/system/settings.
///
/// Called on every reconcile when `bazarr_sync.enabled` is true. Bazarr holds one Sonarr and one
/// Radarr, so the primary app of each kind is written.
///
/// Returns one note for each app that the sync skipped, with the cause.
///
/// # Errors
///
/// Returns a message that names the first failures, counts the rest, and then names the
/// skipped apps. The other writes still run.
pub(super) async fn sync_bazarr_apps(
    client: &Client,
    bazarr: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<Vec<String>, TenantSafeMessage> {
    let bazarr_client = bazarr_client(client, bazarr, base_url_override).await?;
    let found = discover_apps(client, target_ns).await?;
    // An app that Bazarr needs and the operator cannot read is not a successful sync.
    let mut failed = unreadable_arr(&found);
    let (primaries, skipped) = split_primaries(&found);
    for app in primaries {
        configure(&bazarr_client, &bazarr.name_any(), app, &mut failed).await;
    }
    let auto_remove = bazarr
        .spec
        .bazarr_sync
        .as_ref()
        .is_none_or(|s| s.auto_remove);
    if auto_remove {
        let name = bazarr.name_any();
        disable_vanished(&bazarr_client, &name, &found, target_ns, &mut failed).await;
    }
    if failed.is_empty() {
        return Ok(skipped);
    }
    let failures = u32::try_from(failed.len()).unwrap_or(u32::MAX);
    let message = cross_app::failure_message(failures, "Bazarr", &failed);
    Err(TenantSafeMessage::new(with_skipped_suffix(
        message, &skipped,
    )))
}

/// The primary Sonarr and Radarr that have a usable key, and a note for each other app.
///
/// A primary with no usable key is not replaced, because Bazarr would then point at another
/// instance.
fn split_primaries(found: &Discovery) -> (Vec<&DiscoveredApp>, Vec<String>) {
    let mut primaries: Vec<&DiscoveredApp> = Vec::new();
    let mut skipped: Vec<String> = found
        .keyless
        .iter()
        .filter(|(kind, _)| matches!(kind, AppType::Sonarr | AppType::Radarr))
        .map(|(kind, app)| format!("{kind} {app} (no apiKeySecret)"))
        .collect();
    skipped.extend(
        found
            .unreadable
            .iter()
            .filter(|(kind, name, _)| {
                matches!(kind, AppType::Sonarr | AppType::Radarr) && !is_primary(found, kind, name)
            })
            .map(|(kind, app, _)| format!("{kind} {app} (not the primary)")),
    );
    for app in &found.apps {
        if !matches!(app.app_type, AppType::Sonarr | AppType::Radarr) {
            continue;
        }
        if is_primary(found, &app.app_type, &app.name) {
            primaries.push(app);
        } else {
            skipped.push(format!("{} {} (not the primary)", app.app_type, app.name));
        }
    }
    (primaries, skipped)
}

/// Why each unusable primary Sonarr or Radarr is not written. Bazarr uses no other one.
fn unreadable_arr(found: &Discovery) -> Vec<String> {
    let mut unreadable = found.unreadable.clone();
    unreadable.retain(|(kind, name, _)| {
        matches!(kind, AppType::Sonarr | AppType::Radarr) && is_primary(found, kind, name)
    });
    let mut unusable = unreadable_arr_apps(&unreadable);
    unusable.extend(
        found
            .keyless
            .iter()
            .filter(|(kind, name)| {
                matches!(kind, AppType::Sonarr | AppType::Radarr) && is_primary(found, kind, name)
            })
            .map(|(kind, name)| format!("{kind} {name}: the primary app has no apiKeySecret")),
    );
    unusable
}

fn is_primary(found: &Discovery, kind: &AppType, name: &str) -> bool {
    found.primaries.iter().any(|(k, n)| k == kind && n == name)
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
    let url = resolve_service_base_url(bazarr, &ns, base_url_override)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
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
    failed: &mut Vec<String>,
) {
    if !matches!(app.app_type, AppType::Sonarr | AppType::Radarr) {
        return;
    }
    let (host, port, key) = (&app.host, app.port, &app.api_key);
    info!(bazarr = %bazarr_name, app = %app.name, app_type = %app.app_type,
        "syncing an app into Bazarr");
    let (step, result) = match app.app_type {
        AppType::Sonarr => (
            "configure_sonarr",
            bazarr.configure_sonarr(host, port, key).await,
        ),
        AppType::Radarr => (
            "configure_radarr",
            bazarr.configure_radarr(host, port, key).await,
        ),
        _ => return,
    };
    let step = format!("{step}({})", app.name);
    keep_failure(result, &step, bazarr_name, failed);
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
    namespace: &str,
    failed: &mut Vec<String>,
) {
    if exists(found, AppType::Sonarr) && exists(found, AppType::Radarr) {
        return;
    }
    let (sonarr, radarr) = match bazarr.arr_hosts().await {
        Ok(hosts) => hosts,
        Err(e) => return keep_failure(Err(e), "read the settings", bazarr_name, failed),
    };
    // A link to a host that is no Service of the namespace is one that a user set.
    let ours = |host: &str| cross_app::made_by_operator(host, namespace);
    if !exists(found, AppType::Sonarr) && ours(&sonarr) {
        keep_failure(
            bazarr.disable_sonarr().await,
            "disable_sonarr",
            bazarr_name,
            failed,
        );
    }
    if !exists(found, AppType::Radarr) && ours(&radarr) {
        keep_failure(
            bazarr.disable_radarr().await,
            "disable_radarr",
            bazarr_name,
            failed,
        );
    }
}

fn keep_failure(
    result: Result<(), ApiError>,
    step: &str,
    bazarr_name: &str,
    failed: &mut Vec<String>,
) {
    if let Err(e) = result {
        let summary = e.log_summary();
        warn!(bazarr = %bazarr_name, step, error = %summary, "failed to write an app to Bazarr");
        failed.push(format!("{step} failed: {summary}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn each_app_is_written_as_its_own_kind() {
        assert_written_as(AppType::Radarr, "radarr", "sonarr").await;
        assert_written_as(AppType::Sonarr, "sonarr", "radarr").await;
    }

    async fn assert_written_as(kind: AppType, expected: &str, other: &str) {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(204))
            .mount(&server)
            .await;
        let client = BazarrClient::new(&server.uri(), "key").expect("client");
        let app = DiscoveredApp {
            name: "movies".to_string(),
            uid: "u".to_string(),
            app_type: kind,
            host: "movies.test.svc".to_string(),
            port: 7878,
            api_key: "k".to_string(),
            instance: None,
        };
        let mut errors = Vec::new();

        configure(&client, "bazarr", &app, &mut errors).await;

        assert!(errors.is_empty(), "{errors:?}");
        let requests = server.received_requests().await.expect("requests");
        let body = String::from_utf8_lossy(&requests[0].body);
        assert!(body.contains(expected) && !body.contains(other), "{body}");
    }

    #[tokio::test]
    async fn a_refused_write_names_the_step_and_the_app() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let client = BazarrClient::new(&server.uri(), "key").expect("client");
        let app = DiscoveredApp {
            name: "movies".to_string(),
            uid: "u".to_string(),
            app_type: AppType::Sonarr,
            host: "movies.test.svc".to_string(),
            port: 8989,
            api_key: "k".to_string(),
            instance: None,
        };
        let mut errors = Vec::new();

        configure(&client, "bazarr", &app, &mut errors).await;

        let error = errors.join(", ");
        assert!(
            format!("{error:?}").contains("configure_sonarr(movies)"),
            "{error:?}"
        );
    }

    #[test]
    fn an_app_without_a_usable_key_keeps_its_integration() {
        let mut found = Discovery::default();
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
        let mut found = Discovery::default();
        found
            .unreadable
            .push((AppType::Seerr, "s".to_string(), "denied".to_string()));
        assert!(unreadable_arr(&found).is_empty());
        found
            .unreadable
            .push((AppType::Radarr, "movies".to_string(), "denied".to_string()));
        assert!(unreadable_arr(&found).is_empty(), "not the primary");
        found
            .primaries
            .push((AppType::Radarr, "movies".to_string()));
        assert_eq!(
            unreadable_arr(&found),
            [format!(
                "{} movies: cannot read the API key Secret: denied",
                AppType::Radarr
            )]
        );
        found.keyless.push((AppType::Sonarr, "tv".to_string()));
        found.primaries.push((AppType::Sonarr, "tv".to_string()));
        assert!(
            unreadable_arr(&found)
                .iter()
                .any(|m| m.ends_with("tv: the primary app has no apiKeySecret"))
        );
    }

    proptest::proptest! {
        #[test]
        fn each_readable_arr_is_written_or_named(
            kinds in proptest::collection::vec(proptest::bool::ANY, 0..6)
        ) {
            let apps: Vec<DiscoveredApp> = kinds
                .iter()
                .enumerate()
                .map(|(i, sonarr)| DiscoveredApp {
                    name: format!("a{i}"),
                    uid: format!("a{i}"),
                    app_type: if *sonarr { AppType::Sonarr } else { AppType::Radarr },
                    host: "h".to_string(),
                    port: 80,
                    api_key: "k".to_string(),
                    instance: None,
                })
                .collect();
            let mut found = Discovery::default();
            for app in &apps {
                if !found.primaries.iter().any(|(kind, _)| *kind == app.app_type) {
                    found.primaries.push((app.app_type.clone(), app.name.clone()));
                }
            }
            let total = apps.len();
            found.apps = apps;

            let (primaries, skipped) = split_primaries(&found);

            proptest::prop_assert_eq!(primaries.len(), found.primaries.len());
            proptest::prop_assert_eq!(primaries.len() + skipped.len(), total);
        }
    }

    #[test]
    fn bazarr_gets_one_app_of_each_kind_and_names_the_others() {
        let app = |name: &str, kind: AppType| DiscoveredApp {
            name: name.to_string(),
            uid: name.to_string(),
            app_type: kind,
            host: format!("{name}.test.svc"),
            port: 80,
            api_key: "k".to_string(),
            instance: None,
        };
        let mut found = Discovery {
            apps: vec![
                app("tv", AppType::Sonarr),
                app("tv-4k", AppType::Sonarr),
                app("movies", AppType::Radarr),
            ],
            // The primary Radarr has no key, so the other one does not take its place.
            primaries: vec![
                (AppType::Sonarr, "tv".to_string()),
                (AppType::Radarr, "old".to_string()),
            ],
            ..Default::default()
        };
        found.keyless.push((AppType::Radarr, "old".to_string()));

        let (primaries, skipped) = split_primaries(&found);

        let names: Vec<&str> = primaries.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["tv"]);
        assert_eq!(
            skipped,
            [
                format!("{} old (no apiKeySecret)", AppType::Radarr),
                format!("{} tv-4k (not the primary)", AppType::Sonarr),
                format!("{} movies (not the primary)", AppType::Radarr),
            ]
        );
    }
}
