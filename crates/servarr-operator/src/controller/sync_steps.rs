//! Cross-app sync steps extracted from `reconcile` (#977).
//!
//! Each function checks whether the app type and sync spec match, runs the
//! sync, and converts the result into a status condition. Returns `None` when
//! the sync does not apply.

use super::houndarr_login::Reach;
use kube::runtime::events::Recorder;
use kube::{Client, ResourceExt};
use servarr_api::TenantSafeMessage;
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};

use super::cleanuparr_bootstrap;
use super::cross_app::{sync_cleanuparr_apps, sync_houndarr_apps};
use super::discovery::with_skipped_suffix;
use super::houndarr_bootstrap;
use super::prowlarr_sync::sync_prowlarr_apps;
use super::seerr_sync::sync_seerr_servers;
use super::sync_consent;
use super::{
    ConditionSpec, chrono_now, result_to_condition, sync_bazarr_apps, sync_maintainerr_servers,
    sync_subgen_jellyfin,
};

/// Run the Prowlarr cross-app sync when the app is a Prowlarr with sync enabled.
pub(super) async fn maybe_sync_prowlarr(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Option<Condition> {
    if app.spec.app != AppType::Prowlarr {
        return None;
    }
    let sync_spec = app.spec.prowlarr_sync.as_ref()?;
    if !sync_spec.enabled {
        return None;
    }
    let target_ns = sync_spec.namespace_scope.as_deref().unwrap_or(ns);
    if let Some(refused) =
        sync_consent::refused(client, ns, target_ns, condition_types::PROWLARR_SYNC_READY).await
    {
        return Some(refused);
    }
    let now = chrono_now();
    let result =
        sync_prowlarr_apps(client, app, target_ns, recorder, obj_ref, base_url_override).await;
    Some(result_to_condition(
        result,
        ConditionSpec {
            condition_type: condition_types::PROWLARR_SYNC_READY,
            ok_reason: "SyncComplete",
            ok_message: TenantSafeMessage::new("Sonarr, Radarr, and Lidarr synced from Prowlarr"),
            fail_reason: "SyncFailed",
            fail_log: "Prowlarr sync failed",
        },
        &app.name_any(),
        &now,
    ))
}

/// Run the Seerr cross-app sync when the app is a Seerr with sync enabled.
pub(super) async fn maybe_sync_seerr(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Option<Condition> {
    if app.spec.app != AppType::Seerr {
        return None;
    }
    let sync_spec = app.spec.seerr_sync.as_ref()?;
    if !sync_spec.enabled {
        return None;
    }
    let target_ns = sync_spec.namespace_scope.as_deref().unwrap_or(ns);
    if let Some(refused) =
        sync_consent::refused(client, ns, target_ns, condition_types::SEERR_SYNC_READY).await
    {
        return Some(refused);
    }
    let now = chrono_now();
    let result =
        sync_seerr_servers(client, app, target_ns, recorder, obj_ref, base_url_override).await;
    let ok_message = seerr_synced(result.as_deref().unwrap_or_default());
    Some(result_to_condition(
        result.map(|_| ()),
        ConditionSpec {
            condition_type: condition_types::SEERR_SYNC_READY,
            ok_reason: "SyncComplete",
            ok_message,
            fail_reason: "SyncFailed",
            fail_log: "Seerr sync failed",
        },
        &app.name_any(),
        &now,
    ))
}

/// Run the Bazarr cross-app sync when the app is a Bazarr with sync enabled.
pub(super) async fn maybe_sync_bazarr(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    base_url_override: Option<&str>,
) -> Option<Condition> {
    if app.spec.app != AppType::Bazarr {
        return None;
    }
    let sync_spec = app.spec.bazarr_sync.as_ref()?;
    if !sync_spec.enabled {
        return None;
    }
    let target_ns = sync_spec.namespace_scope.as_deref().unwrap_or(ns);
    if let Some(refused) =
        sync_consent::refused(client, ns, target_ns, condition_types::BAZARR_SYNC_READY).await
    {
        return Some(refused);
    }
    let now = chrono_now();
    let result = sync_bazarr_apps(client, app, target_ns, base_url_override).await;
    let ok_message = with_skipped(
        "Bazarr sync complete",
        result.as_deref().unwrap_or_default(),
    );
    Some(result_to_condition(
        result.map(|_| ()),
        ConditionSpec {
            condition_type: condition_types::BAZARR_SYNC_READY,
            ok_reason: "SyncComplete",
            ok_message,
            fail_reason: "SyncFailed",
            fail_log: "Bazarr sync failed",
        },
        &app.name_any(),
        &now,
    ))
}

/// Run the Subgen-Jellyfin sync when the app is a Subgen with sync enabled.
pub(super) async fn maybe_sync_subgen(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    base_url_override: Option<&str>,
) -> Option<Condition> {
    if app.spec.app != AppType::Subgen {
        return None;
    }
    let sync_spec = app.spec.subgen_sync.as_ref()?;
    if !sync_spec.enabled {
        return None;
    }
    let target_ns = sync_spec.namespace_scope.as_deref().unwrap_or(ns);
    let now = chrono_now();
    let result = sync_subgen_jellyfin(client, app, target_ns, base_url_override).await;
    let ok_message = with_skipped(
        "Jellyfin env vars injected into Subgen Deployment",
        result.as_deref().unwrap_or_default(),
    );
    Some(result_to_condition(
        result.map(|_| ()),
        ConditionSpec {
            condition_type: condition_types::SUBGEN_SYNC_READY,
            ok_reason: "SyncComplete",
            ok_message,
            fail_reason: "SyncFailed",
            fail_log: "Subgen Jellyfin sync failed",
        },
        &app.name_any(),
        &now,
    ))
}

/// Run the Maintainerr cross-app sync when the app is a Maintainerr with sync enabled.
pub(super) async fn maybe_sync_maintainerr(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    base_url_override: Option<&str>,
) -> Option<Condition> {
    if app.spec.app != AppType::Maintainerr {
        return None;
    }
    let sync_spec = app.spec.maintainerr_sync.as_ref()?;
    if !sync_spec.enabled {
        return None;
    }
    let target_ns = sync_spec.namespace_scope.as_deref().unwrap_or(ns);
    if let Some(refused) = sync_consent::refused(
        client,
        ns,
        target_ns,
        condition_types::MAINTAINERR_SYNC_READY,
    )
    .await
    {
        return Some(refused);
    }
    let now = chrono_now();
    let result = sync_maintainerr_servers(client, app, target_ns, base_url_override).await;
    let ok_message = maintainerr_synced(result.as_deref().unwrap_or_default());
    Some(result_to_condition(
        result.map(|_| ()),
        ConditionSpec {
            condition_type: condition_types::MAINTAINERR_SYNC_READY,
            ok_reason: "SyncComplete",
            ok_message,
            fail_reason: "SyncFailed",
            fail_log: "Maintainerr sync failed",
        },
        &app.name_any(),
        &now,
    ))
}

/// The message of a successful Seerr sync, which names each server that cannot take a request.
fn seerr_synced(unready: &[String]) -> TenantSafeMessage {
    let done = "Sonarr and Radarr servers synced into Seerr";
    if unready.is_empty() {
        return TenantSafeMessage::new(done);
    }
    TenantSafeMessage::new(format!(
        "{done}. No profile or folder yet: {}. Set them in appConfig.seerr or in Seerr",
        unready.join(", ")
    ))
}

/// The message of a successful sync, which names each app that the sync skipped.
fn maintainerr_synced(skipped: &[String]) -> TenantSafeMessage {
    with_skipped(
        "The apps of the namespace are synced into Maintainerr",
        skipped,
    )
}

/// The message of a sync that worked, with each app that it skipped.
fn with_skipped(synced: &str, skipped: &[String]) -> TenantSafeMessage {
    TenantSafeMessage::new(with_skipped_suffix(synced.to_string(), skipped))
}

/// Run the Cleanuparr cross-app sync when the app is a Cleanuparr with sync enabled.
/// The bootstrap wait condition takes precedence: sync does not run until the
/// first-run account setup finishes (#785).
pub(super) async fn maybe_sync_cleanuparr(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    bootstrap: &cleanuparr_bootstrap::Outcome,
    base_url_override: Option<&str>,
) -> Option<Condition> {
    if let Some(wait) = cleanuparr_bootstrap::sync_wait_condition(app, bootstrap) {
        return Some(wait);
    }
    if app.spec.app != AppType::Cleanuparr {
        return None;
    }
    let sync_spec = app.spec.cleanuparr_sync.as_ref()?;
    if !sync_spec.enabled {
        return None;
    }
    let target_ns = sync_spec.namespace_scope.as_deref().unwrap_or(ns);
    if let Some(refused) = sync_consent::refused(
        client,
        ns,
        target_ns,
        condition_types::CLEANUPARR_SYNC_READY,
    )
    .await
    {
        return Some(refused);
    }
    let now = chrono_now();
    let result = sync_cleanuparr_apps(client, app, target_ns, base_url_override).await;
    Some(result_to_condition(
        result,
        ConditionSpec {
            condition_type: condition_types::CLEANUPARR_SYNC_READY,
            ok_reason: "SyncComplete",
            ok_message: TenantSafeMessage::new("Cleanuparr sync complete"),
            fail_reason: "SyncFailed",
            fail_log: "Cleanuparr sync failed",
        },
        &app.name_any(),
        &now,
    ))
}

/// Run the Houndarr cross-app sync when the app is a Houndarr with sync enabled.
///
/// Returns the sync condition plus the adoption report (#924): an
/// `ExistingRegistrationUnmanaged` condition that names the instances the
/// operator does not manage. The bootstrap wait condition takes precedence:
/// sync does not run until the first-run account setup finishes (#786).
pub(super) async fn maybe_sync_houndarr(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    bootstrap: &houndarr_bootstrap::Outcome,
    reach: Reach<'_>,
) -> Vec<Condition> {
    if let Some(wait) = houndarr_bootstrap::sync_wait_condition(app, bootstrap) {
        return vec![wait];
    }
    if app.spec.app != AppType::Houndarr {
        return Vec::new();
    }
    let Some(sync_spec) = app.spec.houndarr_sync.as_ref() else {
        return Vec::new();
    };
    if !sync_spec.enabled {
        return Vec::new();
    }
    let target_ns = sync_spec.namespace_scope.as_deref().unwrap_or(ns);
    if let Some(refused) =
        sync_consent::refused(client, ns, target_ns, condition_types::HOUNDARR_SYNC_READY).await
    {
        return vec![refused];
    }
    let now = chrono_now();
    let sync_result = sync_houndarr_apps(client, app, target_ns, &reach).await;
    let sync_condition = result_to_condition(
        sync_result.as_ref().map(|_| ()).map_err(|e| e.clone()),
        ConditionSpec {
            condition_type: condition_types::HOUNDARR_SYNC_READY,
            ok_reason: "SyncComplete",
            ok_message: TenantSafeMessage::new("Sonarr and Radarr synced into Houndarr"),
            fail_reason: "SyncFailed",
            fail_log: "Houndarr sync failed",
        },
        &app.name_any(),
        &now,
    );
    let adoption_condition = match sync_result {
        Ok(unmanaged) if unmanaged.is_empty() => Condition::fail(
            condition_types::EXISTING_REGISTRATION_UNMANAGED,
            "AllManaged",
            TenantSafeMessage::new("Every discovered instance is managed"),
            &now,
        ),
        Ok(unmanaged) => Condition::ok(
            condition_types::EXISTING_REGISTRATION_UNMANAGED,
            "InstancesUnmanaged",
            TenantSafeMessage::new(format!("Check in Houndarr: {}", unmanaged.join(", "))),
            &now,
        ),
        Err(_) => Condition::unknown(
            condition_types::EXISTING_REGISTRATION_UNMANAGED,
            "SyncFailed",
            TenantSafeMessage::new(
                "The Houndarr sync failed, so the unmanaged instances are not known",
            ),
            &now,
        ),
    };
    vec![sync_condition, adoption_condition]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::login_hold::LoginHolds;
    use crate::testutils::build_mock_client;
    use kube::runtime::events::Recorder;
    use servarr_crds::v1alpha1::{
        BazarrSyncSpec, CleanuparrSyncSpec, HoundarrSyncSpec, MaintainerrSyncSpec,
        ProwlarrSyncSpec, SeerrSyncSpec, SubgenSyncSpec,
    };

    fn dummy_obj_ref() -> k8s_openapi::api::core::v1::ObjectReference {
        k8s_openapi::api::core::v1::ObjectReference {
            api_version: Some("servarr.raccoonfink.com/v1alpha1".into()),
            kind: Some("ServarrApp".into()),
            name: Some("test-app".into()),
            namespace: Some("test".into()),
            uid: Some("test-uid".into()),
            ..Default::default()
        }
    }

    fn no_bootstrap() -> cleanuparr_bootstrap::Outcome {
        cleanuparr_bootstrap::Outcome {
            condition: None,
            ready: false,
            retry: None,
        }
    }

    fn unheld(holds: &LoginHolds) -> Reach<'_> {
        Reach { url: None, holds }
    }

    fn no_houndarr_bootstrap() -> houndarr_bootstrap::Outcome {
        houndarr_bootstrap::Outcome {
            condition: None,
            ready: false,
            retry: None,
        }
    }

    // ---- Prowlarr sync (#977) ----

    #[test]
    fn the_maintainerr_message_names_each_skipped_instance() {
        let skipped = ["seerr b".to_string(), "tautulli c".to_string()];

        let message = maintainerr_synced(&skipped);

        assert!(message.as_ref().ends_with("Skipped: seerr b, tautulli c"));
        assert!(!maintainerr_synced(&[]).as_ref().contains("Skipped"));
    }

    #[tokio::test]
    async fn prowlarr_sync_returns_none_for_wrong_app_type() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        );
        app.spec.prowlarr_sync = Some(ProwlarrSyncSpec::default());
        let result = maybe_sync_prowlarr(&client, &app, "test", &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn prowlarr_sync_returns_none_when_spec_missing() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Prowlarr,
                ..Default::default()
            },
        );
        let result = maybe_sync_prowlarr(&client, &app, "test", &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn prowlarr_sync_returns_none_when_disabled() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Prowlarr,
                ..Default::default()
            },
        );
        app.spec.prowlarr_sync = Some(ProwlarrSyncSpec {
            enabled: false,
            ..Default::default()
        });
        let result = maybe_sync_prowlarr(&client, &app, "test", &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    // ---- Seerr sync (#977) ----

    #[tokio::test]
    async fn seerr_sync_returns_none_for_wrong_app_type() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        );
        app.spec.seerr_sync = Some(SeerrSyncSpec::default());
        let result = maybe_sync_seerr(&client, &app, "test", &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn seerr_sync_returns_none_when_spec_missing() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Seerr,
                ..Default::default()
            },
        );
        let result = maybe_sync_seerr(&client, &app, "test", &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn seerr_sync_returns_none_when_disabled() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Seerr,
                ..Default::default()
            },
        );
        app.spec.seerr_sync = Some(SeerrSyncSpec {
            enabled: false,
            ..Default::default()
        });
        let result = maybe_sync_seerr(&client, &app, "test", &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    // ---- Bazarr sync (#977) ----

    #[tokio::test]
    async fn bazarr_sync_returns_none_for_wrong_app_type() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        );
        app.spec.bazarr_sync = Some(BazarrSyncSpec::default());
        let result = maybe_sync_bazarr(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn bazarr_sync_returns_none_when_spec_missing() {
        let client = build_mock_client("http://localhost:1").await;
        let app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Bazarr,
                ..Default::default()
            },
        );
        let result = maybe_sync_bazarr(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn bazarr_sync_returns_none_when_disabled() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Bazarr,
                ..Default::default()
            },
        );
        app.spec.bazarr_sync = Some(BazarrSyncSpec {
            enabled: false,
            ..Default::default()
        });
        let result = maybe_sync_bazarr(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    // ---- Subgen sync (#977) ----

    #[tokio::test]
    async fn subgen_sync_returns_none_for_wrong_app_type() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        );
        app.spec.subgen_sync = Some(SubgenSyncSpec::default());
        let result = maybe_sync_subgen(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn subgen_sync_returns_none_when_spec_missing() {
        let client = build_mock_client("http://localhost:1").await;
        let app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Subgen,
                ..Default::default()
            },
        );
        let result = maybe_sync_subgen(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn subgen_sync_returns_none_when_disabled() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Subgen,
                ..Default::default()
            },
        );
        app.spec.subgen_sync = Some(SubgenSyncSpec {
            enabled: false,
            ..Default::default()
        });
        let result = maybe_sync_subgen(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    // ---- Maintainerr sync (#977) ----

    #[tokio::test]
    async fn maintainerr_sync_returns_none_for_wrong_app_type() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        );
        app.spec.maintainerr_sync = Some(MaintainerrSyncSpec::default());
        let result = maybe_sync_maintainerr(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn maintainerr_sync_returns_none_when_spec_missing() {
        let client = build_mock_client("http://localhost:1").await;
        let app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Maintainerr,
                ..Default::default()
            },
        );
        let result = maybe_sync_maintainerr(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn maintainerr_sync_returns_none_when_disabled() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Maintainerr,
                ..Default::default()
            },
        );
        app.spec.maintainerr_sync = Some(MaintainerrSyncSpec {
            enabled: false,
            ..Default::default()
        });
        let result = maybe_sync_maintainerr(&client, &app, "test", None).await;
        assert!(result.is_none());
    }

    // ---- Cleanuparr sync (#977) ----

    #[tokio::test]
    async fn cleanuparr_sync_returns_none_for_wrong_app_type() {
        let client = build_mock_client("http://localhost:1").await;
        let bootstrap = no_bootstrap();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        );
        app.spec.cleanuparr_sync = Some(CleanuparrSyncSpec::default());
        let result = maybe_sync_cleanuparr(&client, &app, "test", &bootstrap, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn cleanuparr_sync_returns_none_when_spec_missing() {
        let client = build_mock_client("http://localhost:1").await;
        let bootstrap = no_bootstrap();
        let app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Cleanuparr,
                ..Default::default()
            },
        );
        let result = maybe_sync_cleanuparr(&client, &app, "test", &bootstrap, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn cleanuparr_sync_returns_none_when_disabled() {
        let client = build_mock_client("http://localhost:1").await;
        let bootstrap = no_bootstrap();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Cleanuparr,
                ..Default::default()
            },
        );
        app.spec.cleanuparr_sync = Some(CleanuparrSyncSpec {
            enabled: false,
            ..Default::default()
        });
        let result = maybe_sync_cleanuparr(&client, &app, "test", &bootstrap, None).await;
        assert!(result.is_none());
    }

    // ---- Houndarr sync (#977) ----

    #[tokio::test]
    async fn houndarr_sync_returns_none_for_wrong_app_type() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        );
        app.spec.houndarr_sync = Some(HoundarrSyncSpec::default());
        let result = maybe_sync_houndarr(
            &client,
            &app,
            "test",
            &no_houndarr_bootstrap(),
            unheld(&LoginHolds::default()),
        )
        .await;
        assert!(result.is_empty());
    }

    #[tokio::test]
    async fn houndarr_sync_returns_none_when_spec_missing() {
        let client = build_mock_client("http://localhost:1").await;
        let app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Houndarr,
                ..Default::default()
            },
        );
        let result = maybe_sync_houndarr(
            &client,
            &app,
            "test",
            &no_houndarr_bootstrap(),
            unheld(&LoginHolds::default()),
        )
        .await;
        assert!(result.is_empty());
    }

    #[tokio::test]
    async fn houndarr_sync_returns_none_when_disabled() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Houndarr,
                ..Default::default()
            },
        );
        app.spec.houndarr_sync = Some(HoundarrSyncSpec {
            enabled: false,
            ..Default::default()
        });
        let result = maybe_sync_houndarr(
            &client,
            &app,
            "test",
            &no_houndarr_bootstrap(),
            unheld(&LoginHolds::default()),
        )
        .await;
        assert!(result.is_empty());
    }

    // ---- Run paths (#977): the sync runs and reports a failed condition ----
    //
    // Each app has no credentials to read, so the sync fails at its first step and the
    // step still returns a condition. The mock client points at a closed port, so a sync
    // that reaches the network fails the same way.

    /// The failed condition every sync run path builds: the spec's fail reason and a
    /// False status.
    fn assert_sync_failed(condition: Condition, condition_type: &str) {
        assert_eq!(condition.condition_type, condition_type);
        assert_eq!(condition.status, "False");
        assert_eq!(condition.reason, "SyncFailed");
    }

    #[tokio::test]
    async fn prowlarr_sync_runs_and_reports_a_failed_condition() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Prowlarr,
                ..Default::default()
            },
        );
        app.spec.prowlarr_sync = Some(ProwlarrSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let result = maybe_sync_prowlarr(&client, &app, "test", &recorder, &obj_ref, None).await;
        let condition = result.expect("the sync ran");
        assert_sync_failed(condition, condition_types::PROWLARR_SYNC_READY);
    }

    #[tokio::test]
    async fn seerr_sync_runs_and_reports_a_failed_condition() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Seerr,
                ..Default::default()
            },
        );
        app.spec.seerr_sync = Some(SeerrSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let result = maybe_sync_seerr(&client, &app, "test", &recorder, &obj_ref, None).await;
        let condition = result.expect("the sync ran");
        assert_sync_failed(condition, condition_types::SEERR_SYNC_READY);
    }

    #[tokio::test]
    async fn bazarr_sync_runs_and_reports_a_failed_condition() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Bazarr,
                ..Default::default()
            },
        );
        app.spec.bazarr_sync = Some(BazarrSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let result = maybe_sync_bazarr(&client, &app, "test", None).await;
        let condition = result.expect("the sync ran");
        assert_sync_failed(condition, condition_types::BAZARR_SYNC_READY);
    }

    #[tokio::test]
    async fn subgen_sync_runs_and_reports_a_failed_condition() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Subgen,
                ..Default::default()
            },
        );
        app.spec.subgen_sync = Some(SubgenSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let result = maybe_sync_subgen(&client, &app, "test", None).await;
        let condition = result.expect("the sync ran");
        assert_sync_failed(condition, condition_types::SUBGEN_SYNC_READY);
    }

    #[tokio::test]
    async fn maintainerr_sync_runs_and_reports_a_failed_condition() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Maintainerr,
                ..Default::default()
            },
        );
        app.spec.maintainerr_sync = Some(MaintainerrSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let result = maybe_sync_maintainerr(&client, &app, "test", None).await;
        let condition = result.expect("the sync ran");
        assert_sync_failed(condition, condition_types::MAINTAINERR_SYNC_READY);
    }

    #[tokio::test]
    async fn cleanuparr_sync_runs_and_reports_a_failed_condition() {
        let client = build_mock_client("http://localhost:1").await;
        let bootstrap = no_bootstrap();
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Cleanuparr,
                ..Default::default()
            },
        );
        app.spec.cleanuparr_sync = Some(CleanuparrSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let result = maybe_sync_cleanuparr(&client, &app, "test", &bootstrap, None).await;
        let condition = result.expect("the sync ran");
        assert_sync_failed(condition, condition_types::CLEANUPARR_SYNC_READY);
    }

    #[tokio::test]
    async fn cleanuparr_sync_waits_while_the_bootstrap_is_not_finished() {
        let client = build_mock_client("http://localhost:1").await;
        let blocking = cleanuparr_bootstrap::Outcome {
            condition: Some(Condition::default()),
            ready: false,
            retry: None,
        };
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Cleanuparr,
                ..Default::default()
            },
        );
        app.spec.cleanuparr_sync = Some(CleanuparrSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let result = maybe_sync_cleanuparr(&client, &app, "test", &blocking, None).await;
        let condition = result.expect("the wait condition");
        assert_eq!(
            condition.condition_type,
            condition_types::CLEANUPARR_SYNC_READY
        );
        assert_eq!(condition.status, "False");
        assert_eq!(condition.reason, "WaitingForBootstrap");
    }

    #[tokio::test]
    async fn houndarr_sync_runs_and_reports_a_failed_condition() {
        let client = build_mock_client("http://localhost:1").await;
        let mut app = ServarrApp::new(
            "test-app",
            servarr_crds::ServarrAppSpec {
                app: AppType::Houndarr,
                ..Default::default()
            },
        );
        app.spec.houndarr_sync = Some(HoundarrSyncSpec {
            enabled: true,
            ..Default::default()
        });
        let conditions = maybe_sync_houndarr(
            &client,
            &app,
            "test",
            &no_houndarr_bootstrap(),
            unheld(&LoginHolds::default()),
        )
        .await;
        assert!(!conditions.is_empty(), "the sync ran");
        let condition = conditions[0].clone();
        assert_sync_failed(condition, condition_types::HOUNDARR_SYNC_READY);
    }

    #[tokio::test]
    async fn each_sync_refuses_a_namespace_that_did_not_consent() {
        let client = build_mock_client("http://localhost:1").await;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = dummy_obj_ref();
        let holds = LoginHolds::default();
        let spec = |value: serde_json::Value| {
            ServarrApp::new("test-app", serde_json::from_value(value).expect("spec"))
        };
        let app = |kind: &str, field: &str| {
            let sync = serde_json::json!({ "enabled": true, "namespaceScope": "other" });
            spec(serde_json::json!({ "app": kind, field: sync }))
        };
        let reason = |condition: Option<Condition>| condition.map(|c| c.reason);
        let prowlarr = app("Prowlarr", "prowlarrSync");
        let seerr = app("Seerr", "seerrSync");
        let bazarr = app("Bazarr", "bazarrSync");
        let maintainerr = app("Maintainerr", "maintainerrSync");
        let cleanuparr = app("Cleanuparr", "cleanuparrSync");
        let houndarr = app("Houndarr", "houndarrSync");

        let reasons = [
            reason(
                maybe_sync_prowlarr(&client, &prowlarr, "test", &recorder, &obj_ref, None).await,
            ),
            reason(maybe_sync_seerr(&client, &seerr, "test", &recorder, &obj_ref, None).await),
            reason(maybe_sync_bazarr(&client, &bazarr, "test", None).await),
            reason(maybe_sync_maintainerr(&client, &maintainerr, "test", None).await),
            reason(
                maybe_sync_cleanuparr(&client, &cleanuparr, "test", &no_bootstrap(), None).await,
            ),
            reason(
                maybe_sync_houndarr(
                    &client,
                    &houndarr,
                    "test",
                    &no_houndarr_bootstrap(),
                    unheld(&holds),
                )
                .await
                .into_iter()
                .next(),
            ),
        ];

        for reason in reasons {
            assert_eq!(reason.as_deref(), Some("NamespaceCheckFailed"));
        }
    }

    #[test]
    fn the_seerr_message_names_each_server_with_no_profile() {
        let done = super::seerr_synced(&[]).to_string();
        assert!(!done.contains("No profile"), "{done}");
        let unready = super::seerr_synced(&["sonarr".into(), "radarr".into()]).to_string();
        assert!(
            unready.contains("No profile or folder yet: sonarr, radarr."),
            "{unready}"
        );
    }
}
