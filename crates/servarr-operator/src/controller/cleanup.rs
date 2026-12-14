use kube::api::Api;
use kube::runtime::events::{EventType, Recorder};
use kube::{Client, ResourceExt};
use servarr_api::TenantSafeMessage;
use servarr_api::k8s::kube_err_summary;
use servarr_crds::{AppType, ServarrApp};
use tracing::{info, warn};

use super::cleanup_classify::{CleanupFailure, CleanupMapErr, CleanupSeverity, cleanup_err_new};

/// Remove this app's registration from Prowlarr when the CR is deleted.
///
/// See [`finish_cleanup`] for how the `Terminal`/`Transient` outcome of the cleanup body maps to
/// this function's return value and Event publication.
pub(crate) async fn cleanup_prowlarr_registration(
    client: &Client,
    app: &ServarrApp,
    namespace: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), anyhow::Error> {
    let outcome = cleanup_prowlarr_registration_body(
        client,
        app,
        namespace,
        recorder,
        obj_ref,
        base_url_override,
    )
    .await;
    finish_cleanup(outcome, "Prowlarr", app, recorder, obj_ref).await
}

/// Inner cleanup body shared by [`cleanup_prowlarr_registration`] and the success-path tests.
///
/// `base_url_override` lets tests point the Prowlarr client at a MockServer instead of the
/// in-cluster `{name}.{ns}.svc` URL (which cannot resolve in tests); production passes `None`.
///
/// On failure returns a [`CleanupFailure`].
pub(super) async fn cleanup_prowlarr_registration_body(
    client: &Client,
    app: &ServarrApp,
    namespace: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), CleanupFailure> {
    use kube::api::ListParams;

    let app_name_str = servarr_resources::common::service_name(app);
    let defaults = servarr_crds::AppDefaults::try_for_app(&app.spec.app)
        .map_err(|e| cleanup_err_new(e, "failed to load app defaults"))?;
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    let app_url = format!("http://{app_name_str}.{namespace}.svc:{port}");

    // Find the Prowlarr instance
    let sa_api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    let apps = sa_api
        .list(&ListParams::default())
        .await
        .cleanup_map_err_transient("failed to list ServarrApps", kube_err_summary)?;
    let prowlarr = apps.iter().find(|a| {
        a.spec.app == AppType::Prowlarr && a.spec.prowlarr_sync.as_ref().is_some_and(|s| s.enabled)
    });

    let Some(prowlarr) = prowlarr else {
        return Ok(()); // No Prowlarr with sync, nothing to clean up
    };

    let Some(secret_name) = prowlarr.spec.api_key_secret.as_deref() else {
        return Ok(());
    };

    let prowlarr_key = servarr_api::read_secret_key(client, namespace, secret_name, "api-key")
        .await
        .cleanup_map_err("failed to read Prowlarr API key", |e| e.log_summary())?;

    let prowlarr_app_name = servarr_resources::common::service_name(prowlarr);
    let prowlarr_defaults = servarr_crds::AppDefaults::try_for_app(&prowlarr.spec.app)
        .map_err(|e| cleanup_err_new(e, "failed to load app defaults"))?;
    let prowlarr_svc = prowlarr
        .spec
        .service
        .as_ref()
        .unwrap_or(&prowlarr_defaults.service);
    let prowlarr_port = prowlarr_svc.ports.first().map(|p| p.port).unwrap_or(80);
    let prowlarr_ns = prowlarr.namespace().unwrap_or_else(|| namespace.into());
    let prowlarr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{prowlarr_app_name}.{prowlarr_ns}.svc:{prowlarr_port}"));

    let prowlarr_client = servarr_api::ProwlarrClient::new(&prowlarr_url, &prowlarr_key)
        .cleanup_map_err("failed to create Prowlarr client", |e| e.log_summary())?;

    let existing = prowlarr_client
        .list_applications()
        .await
        .cleanup_map_err_transient("failed to list Prowlarr applications", |e| e.log_summary())?;
    if let Some(registered) = existing.iter().find(|a| {
        a.fields
            .iter()
            .any(|f| f.name == "baseUrl" && f.value.as_str() == Some(&app_url))
    }) {
        let Some(id) = registered.id else {
            // Deleting id 0 would address the wrong application, and the 404 that
            // follows classifies as Terminal, which would release the finalizer and
            // leave the real registration behind. Fail Transient instead.
            return Err(cleanup_err_new(
                format!("the Prowlarr application for {app_url} has no id",),
                "failed to remove the Prowlarr registration",
            ));
        };
        info!(
            app = %app.name_any(),
            prowlarr_app_id = id,
            "removing app from Prowlarr on deletion"
        );
        prowlarr_client
            .delete_application(id)
            .await
            .cleanup_map_err(
                &format!("failed to delete Prowlarr application {id}"),
                |e| e.log_summary(),
            )?;

        publish_cleanup_normal(
            recorder,
            obj_ref,
            "ProwlarrCleanup",
            TenantSafeMessage::new(format!("Removed {} from Prowlarr", app.name_any())),
        )
        .await;
    }

    Ok(())
}

/// Remove this app's registration from Seerr when the CR is deleted.
///
/// See [`finish_cleanup`] for how the `Terminal`/`Transient` outcome of the cleanup body maps to
/// this function's return value and Event publication.
pub(crate) async fn cleanup_seerr_registration(
    client: &Client,
    app: &ServarrApp,
    namespace: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), anyhow::Error> {
    let outcome = cleanup_seerr_registration_body(
        client,
        app,
        namespace,
        recorder,
        obj_ref,
        base_url_override,
    )
    .await;
    finish_cleanup(outcome, "Seerr", app, recorder, obj_ref).await
}

/// Uniform view of the Seerr registered-server settings the cleanup path needs, so the
/// Sonarr/Radarr arms share one implementation.
///
/// Stays `pub(super)` against `hawk::unnecessary_restricted_visibility`, which reports it as
/// private-capable (#728). It bounds `SeerrAppKind::Server`, and that trait is `pub(super)`, so
/// making this one private raises rustc's `private_bounds` warning instead. The two visibilities
/// must match.
pub(super) trait SeerrServerSettings {
    fn hostname(&self) -> &str;
    fn port(&self) -> f64;
    /// `None` when the Seerr entry carries no id. A missing id must never become 0,
    /// because a delete of id 0 addresses the wrong server (#review).
    fn id(&self) -> Option<i32>;
}

impl SeerrServerSettings for overseerr::models::SonarrSettings {
    fn hostname(&self) -> &str {
        &self.hostname
    }
    fn port(&self) -> f64 {
        self.port
    }
    fn id(&self) -> Option<i32> {
        self.id.map(|id| id as i32)
    }
}

impl SeerrServerSettings for overseerr::models::RadarrSettings {
    fn hostname(&self) -> &str {
        &self.hostname
    }
    fn port(&self) -> f64 {
        self.port
    }
    fn id(&self) -> Option<i32> {
        self.id.map(|id| id as i32)
    }
}

/// Per-app Seerr operations (Sonarr/Radarr) so the cleanup helper is generic over the
/// registered-server settings type.
pub(super) trait SeerrAppKind {
    type Server: SeerrServerSettings;
    fn name(&self) -> &'static str;
    fn list<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
    ) -> futures::future::BoxFuture<'a, Result<Vec<Self::Server>, servarr_api::ApiError>>;
    fn delete<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
        id: i32,
    ) -> futures::future::BoxFuture<'a, Result<(), servarr_api::ApiError>>;
}

pub(super) struct SonarrSeerr;

impl SeerrAppKind for SonarrSeerr {
    type Server = overseerr::models::SonarrSettings;

    fn name(&self) -> &'static str {
        "Sonarr"
    }

    fn list<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
    ) -> futures::future::BoxFuture<'a, Result<Vec<Self::Server>, servarr_api::ApiError>> {
        Box::pin(client.list_sonarr())
    }

    fn delete<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
        id: i32,
    ) -> futures::future::BoxFuture<'a, Result<(), servarr_api::ApiError>> {
        Box::pin(client.delete_sonarr(id))
    }
}

struct RadarrSeerr;

impl SeerrAppKind for RadarrSeerr {
    type Server = overseerr::models::RadarrSettings;

    fn name(&self) -> &'static str {
        "Radarr"
    }

    fn list<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
    ) -> futures::future::BoxFuture<'a, Result<Vec<Self::Server>, servarr_api::ApiError>> {
        Box::pin(client.list_radarr())
    }

    fn delete<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
        id: i32,
    ) -> futures::future::BoxFuture<'a, Result<(), servarr_api::ApiError>> {
        Box::pin(client.delete_radarr(id))
    }
}

/// Turn a cleanup body's outcome into the wrapper's `Result<(), anyhow::Error>`, shared by
/// [`cleanup_prowlarr_registration`] and [`cleanup_seerr_registration`] (which differ only in
/// `cleanup_target` and which `_body` function produced `outcome`).
///
/// A [`CleanupSeverity::Terminal`] failure (downstream target provably absent) is treated as
/// idempotent success: logged, no `CleanupFailed` Event, `Ok(())` returned. A
/// [`CleanupSeverity::Transient`] failure publishes the `CleanupFailed` Event and returns the
/// full error so `reconcile()` keeps the finalizer and retries.
async fn finish_cleanup(
    outcome: Result<(), CleanupFailure>,
    cleanup_target: &str,
    app: &ServarrApp,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
) -> Result<(), anyhow::Error> {
    match outcome {
        Ok(()) => Ok(()),
        Err(CleanupFailure {
            error,
            severity: CleanupSeverity::Terminal,
            ..
        }) => {
            info!(
                app = %app.name_any(),
                cleanup_target = %cleanup_target,
                error = %error,
                "cleanup target already absent, treating as complete"
            );
            Ok(())
        }
        Err(CleanupFailure {
            error,
            tenant_msg,
            severity: CleanupSeverity::Transient,
            retry_outlook,
        }) => {
            // #669 review (security-audit): retry_outlook stays operator-log-only, not on the
            // tenant-visible Event. kube_err_public_summary deliberately collapses every non-Api
            // kube::Error variant to one fixed string, because several of them (Auth,
            // Service/HyperError, InferConfig/InferKubeconfig, SerdeError) can carry sensitive
            // detail in their full Display -- Auth a bearer token, Service/HyperError an
            // internal endpoint, InferConfig/InferKubeconfig a kubeconfig path. Surfacing
            // NeedsManualFix vs MaySelfResolve on the Event would let a tenant with
            // get/list on events distinguish *which* collapsed variant fired (an operator
            // credential/config problem vs. a network blip) -- exactly the operator
            // control-plane detail that collapse exists to withhold. The full error (safe for
            // logs via `kube_err_summary`, already what `error` carries) plus the outlook are
            // fine on the operator-only log line below.
            warn!(
                app = %app.name_any(),
                cleanup_target = %cleanup_target,
                error = %error,
                retry_outlook = ?retry_outlook,
                "cleanup failed"
            );
            publish_cleanup_failed(recorder, obj_ref, &tenant_msg).await;
            Err(error)
        }
    }
}

/// Publish the Normal event for a successful finalizer cleanup (shared by the Prowlarr and
/// Seerr cleanup bodies).
async fn publish_cleanup_normal(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    reason: &'static str,
    note: TenantSafeMessage,
) {
    super::publish_event(
        recorder,
        obj_ref,
        super::TenantEvent {
            type_: EventType::Normal,
            reason,
            note,
            action: "Finalize",
        },
    )
    .await;
}

/// Publish the Warning event (reason `CleanupFailed`) for a failed finalizer cleanup, shared
/// by the Prowlarr and Seerr cleanup wrappers. The note carries the tenant-safe message
/// from the propagated cleanup error. Deliberately doesn't vary by `RetryOutlook` -- see the
/// comment at the `finish_cleanup` call site for why that distinction stays operator-log-only.
async fn publish_cleanup_failed(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    msg: &TenantSafeMessage,
) {
    // A failure to publish means the tenant never learns cleanup failed. publish_event warns
    // and counts the failure metric, so the loss is visible in the operator log and in
    // metrics rather than swallowed. (#708)
    super::publish_event(
        recorder,
        obj_ref,
        super::TenantEvent {
            type_: EventType::Warning,
            reason: "CleanupFailed",
            note: msg.clone(),
            action: "Finalize",
        },
    )
    .await;
}

/// Remove one registered server (Sonarr or Radarr) matching `app_hostname:port` from Seerr.
/// Returns `true` when a server was removed so the caller publishes the Normal event.
pub(super) async fn seerr_remove_server<K>(
    seerr_client: &servarr_api::SeerrClient,
    app: &ServarrApp,
    app_hostname: &str,
    port: i32,
    kind: K,
) -> Result<bool, CleanupFailure>
where
    K: SeerrAppKind,
{
    let existing = kind.list(seerr_client).await.cleanup_map_err_transient(
        &format!("failed to list Seerr {} servers", kind.name()),
        |e| e.log_summary(),
    )?;
    if let Some(registered) = existing
        .iter()
        .find(|s| s.hostname() == app_hostname && s.port() == f64::from(port))
    {
        let Some(id) = registered.id() else {
            // Deleting id 0 would address the wrong server, and the 404 that follows
            // classifies as Terminal, which would release the finalizer and leave the
            // real registration behind. Fail Transient instead.
            return Err(cleanup_err_new(
                format!(
                    "the Seerr {} server for {app_hostname}:{port} has no id",
                    kind.name()
                ),
                "failed to remove the Seerr server registration",
            ));
        };
        info!(
            app = %app.name_any(),
            seerr_server_id = id,
            "removing {} from Seerr on deletion",
            kind.name()
        );
        kind.delete(seerr_client, id).await.cleanup_map_err(
            &format!("failed to delete Seerr {} server {id}", kind.name()),
            |e| e.log_summary(),
        )?;
        return Ok(true);
    }
    Ok(false)
}

/// Inner cleanup body shared by [`cleanup_seerr_registration`] and the success-path tests.
///
/// `base_url_override` lets tests point the Seerr client at a MockServer instead of the
/// in-cluster `{name}.{ns}.svc` URL (which cannot resolve in tests); production passes `None`.
///
/// On failure returns a [`CleanupFailure`].
pub(super) async fn cleanup_seerr_registration_body(
    client: &Client,
    app: &ServarrApp,
    namespace: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), CleanupFailure> {
    use kube::api::ListParams;

    let app_name_str = servarr_resources::common::service_name(app);
    let defaults_for_app = servarr_crds::AppDefaults::try_for_app(&app.spec.app)
        .map_err(|e| cleanup_err_new(e, "failed to load app defaults"))?;
    let svc_spec = app
        .spec
        .service
        .as_ref()
        .unwrap_or(&defaults_for_app.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    let app_hostname = format!("{app_name_str}.{namespace}.svc");

    // Find the Seerr instance
    let sa_api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    let apps = sa_api
        .list(&ListParams::default())
        .await
        .cleanup_map_err_transient("failed to list ServarrApps", kube_err_summary)?;
    let seerr = apps.iter().find(|a| {
        a.spec.app == AppType::Seerr && a.spec.seerr_sync.as_ref().is_some_and(|s| s.enabled)
    });

    let Some(seerr) = seerr else {
        return Ok(());
    };

    let Some(secret_name) = seerr.spec.api_key_secret.as_deref() else {
        return Ok(());
    };

    let seerr_ns = seerr.namespace().unwrap_or_else(|| namespace.into());
    let seerr_key = servarr_api::read_secret_key(client, &seerr_ns, secret_name, "api-key")
        .await
        .cleanup_map_err("failed to read Seerr API key", |e| e.log_summary())?;

    let seerr_app_name = servarr_resources::common::service_name(seerr);
    let seerr_defaults = servarr_crds::AppDefaults::try_for_app(&seerr.spec.app)
        .map_err(|e| cleanup_err_new(e, "failed to load app defaults"))?;
    let seerr_svc = seerr
        .spec
        .service
        .as_ref()
        .unwrap_or(&seerr_defaults.service);
    let seerr_port = seerr_svc.ports.first().map(|p| p.port).unwrap_or(80);
    let seerr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{seerr_app_name}.{seerr_ns}.svc:{seerr_port}"));

    let seerr_client = servarr_api::SeerrClient::new(&seerr_url, &seerr_key);

    // Remove matching Sonarr or Radarr server by hostname + port
    let removed = match app.spec.app {
        AppType::Sonarr => {
            seerr_remove_server(&seerr_client, app, &app_hostname, port, SonarrSeerr).await?
        }
        AppType::Radarr => {
            seerr_remove_server(&seerr_client, app, &app_hostname, port, RadarrSeerr).await?
        }
        _ => false,
    };
    if removed {
        publish_cleanup_normal(
            recorder,
            obj_ref,
            "SeerrCleanup",
            TenantSafeMessage::new(format!("Removed {} from Seerr", app.name_any())),
        )
        .await;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::MockServer;

    fn make_recorder(client: &Client) -> Recorder {
        Recorder::new(
            client.clone(),
            kube::runtime::events::Reporter {
                controller: "servarr-operator".into(),
                instance: None,
            },
        )
    }

    fn make_obj_ref() -> k8s_openapi::api::core::v1::ObjectReference {
        k8s_openapi::api::core::v1::ObjectReference {
            kind: Some("ServarrApp".into()),
            name: Some("my-app".into()),
            namespace: Some("test".into()),
            uid: Some("app-uid-1".into()),
            ..Default::default()
        }
    }

    // ---- #708: both cleanup publish sites route through the shared publish_event helper,
    // so an Events-API failure counts the same metric the controller.rs sites already count.

    #[tokio::test]
    async fn publish_cleanup_normal_increments_failure_metric_on_publish_failure() {
        // No Mock is mounted for the events endpoint, so wiremock answers 404 and the
        // publish fails.
        let mock_server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let before = crate::metrics::EVENT_PUBLISH_FAILURES_TOTAL
            .with_label_values(&["CleanupNormalMetricTest"])
            .get();

        publish_cleanup_normal(
            &recorder,
            &make_obj_ref(),
            "CleanupNormalMetricTest",
            TenantSafeMessage::new("test note"),
        )
        .await;

        let after = crate::metrics::EVENT_PUBLISH_FAILURES_TOTAL
            .with_label_values(&["CleanupNormalMetricTest"])
            .get();
        assert_eq!(after, before + 1);
    }

    #[tokio::test]
    async fn publish_cleanup_failed_increments_failure_metric_on_publish_failure() {
        let mock_server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let before = crate::metrics::EVENT_PUBLISH_FAILURES_TOTAL
            .with_label_values(&["CleanupFailed"])
            .get();

        publish_cleanup_failed(
            &recorder,
            &make_obj_ref(),
            &TenantSafeMessage::new("cleanup went wrong"),
        )
        .await;

        let after = crate::metrics::EVENT_PUBLISH_FAILURES_TOTAL
            .with_label_values(&["CleanupFailed"])
            .get();
        assert_eq!(after, before + 1);
    }

    /// A Seerr server entry with no id must fail Transient, never delete by id 0.
    /// A delete of id 0 that 404s would classify as Terminal and release the
    /// finalizer, leaving the real registration in Seerr.
    #[tokio::test]
    async fn seerr_remove_server_without_id_is_transient() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "name": "my-sonarr",
                    "hostname": "my-sonarr.test.svc",
                    "port": 8989,
                    "apiKey": "test-key",
                    "useSsl": false,
                    "activeProfileId": 1,
                    "activeProfileName": "standard",
                    "activeDirectory": "/downloads",
                    "is4k": false,
                    "enableSeasonFolders": false,
                    "isDefault": false
                }])),
            )
            .mount(&mock_server)
            .await;
        // No DELETE mock is mounted. If the code deletes by id 0, wiremock answers
        // 404, which classifies as Terminal, and the assertion below fails.

        let seerr_client = servarr_api::SeerrClient::new(&mock_server.uri(), "test-key");
        let mut app = ServarrApp::new(
            "my-sonarr",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        );
        app.metadata.namespace = Some("test".into());

        let err = seerr_remove_server(&seerr_client, &app, "my-sonarr.test.svc", 8989, SonarrSeerr)
            .await
            .expect_err("a server entry with no id must not be deleted by id 0");

        assert_eq!(
            err.severity,
            CleanupSeverity::Transient,
            "a missing id must keep the finalizer, not release it"
        );
    }
}
