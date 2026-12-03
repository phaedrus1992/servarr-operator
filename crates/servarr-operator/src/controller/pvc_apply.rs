//! Create the PVC claims for one app and report config-storage health (#820).
//!
//! A protected config volume (Cleanuparr, Houndarr, Unpackerr `/config`) must never land on
//! the cluster's default StorageClass by accident: an NFS-backed default breaks SQLite
//! locking. The resolution itself lives in `servarr_resources::pvc`; this module validates the
//! chosen class against the cluster, creates the claims, and reports a Condition when it
//! cannot.

use k8s_openapi::api::core::v1::{ObjectReference, PersistentVolumeClaim};
use k8s_openapi::api::storage::v1::StorageClass;
use kube::Client;
use kube::api::{Api, Patch, PatchParams};
use kube::runtime::events::Recorder;
use servarr_crds::Condition;
use servarr_crds::condition_types::CONFIG_STORAGE_READY;

use super::{Error, TenantEvent, publish_event};
use servarr_api::TenantSafeMessage;

/// Everything one app's PVC pass needs from the reconcile.
pub(super) struct PvcApplyRequest<'a> {
    pub client: &'a Client,
    pub ns: &'a str,
    pub plan: servarr_resources::pvc::PvcPlan,
    pub recorder: &'a Recorder,
    pub obj_ref: &'a ObjectReference,
    pub now: &'a str,
}

/// Create missing claims and return a `ConfigStorageReady` Condition when something is wrong.
///
/// An existing claim is never modified: every PVC field that matters here is immutable, so a
/// changed operator default must not turn into a delete/recreate (#820).
pub(super) async fn apply(request: PvcApplyRequest<'_>) -> Result<Option<Condition>, Error> {
    let PvcApplyRequest {
        client,
        ns,
        plan,
        recorder,
        obj_ref,
        now,
    } = request;

    if !plan.blocked_config_volumes.is_empty() {
        return Ok(Some(Condition::fail(
            CONFIG_STORAGE_READY,
            "StorageClassRequired",
            TenantSafeMessage::new(format!(
                "No StorageClass resolved for config volume(s) {}. Set the operator's \
                 DEFAULT_CONFIG_STORAGE_CLASS, set an explicit storageClass, or set \
                 allowClusterDefault: true on the volume.",
                plan.blocked_config_volumes.join(", ")
            )),
            now,
        )));
    }

    if let Some(condition) = validate_classes(client, &plan, now).await? {
        return Ok(Some(condition));
    }

    let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), ns);
    let pp = PatchParams::apply("servarr-operator").force();
    for pvc in &plan.claims {
        let pvc_name = pvc.metadata.name.as_deref().unwrap_or("unknown");
        match pvc_api.get(pvc_name).await {
            Ok(existing) => {
                advise_migration(&plan, pvc_name, &existing, recorder, obj_ref).await;
            }
            Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {
                pvc_api
                    .patch(pvc_name, &pp, &Patch::Apply(pvc))
                    .await
                    .map_err(Error::Kube)?;
            }
            Err(e) => return Err(Error::Kube(e)),
        }
    }
    Ok(None)
}

/// Check every named class exists before a claim is created with it.
///
/// Returns `Err(Error::Kube)` only for an unexpected get; a missing class and a permission
/// denial both become a Condition, because neither is an operator bug.
async fn validate_classes(
    client: &Client,
    plan: &servarr_resources::pvc::PvcPlan,
    now: &str,
) -> Result<Option<Condition>, Error> {
    let sc_api = Api::<StorageClass>::all(client.clone());
    let mut names: Vec<&str> = plan
        .protected_claims
        .iter()
        .filter_map(|(_, class)| class.as_deref())
        .collect();
    names.sort_unstable();
    names.dedup();
    for name in names {
        match sc_api.get(name).await {
            Ok(_) => {}
            Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {
                return Ok(Some(Condition::fail(
                    CONFIG_STORAGE_READY,
                    "StorageClassNotFound",
                    TenantSafeMessage::new(format!(
                        "StorageClass '{name}' does not exist. Create it, or correct \
                         DEFAULT_CONFIG_STORAGE_CLASS."
                    )),
                    now,
                )));
            }
            Err(e) if servarr_api::k8s::is_kube_permission_denied(&e) => {
                return Ok(Some(Condition::unknown(
                    CONFIG_STORAGE_READY,
                    "StorageClassCheckFailed",
                    TenantSafeMessage::new(format!(
                        "Cannot read StorageClass '{name}' (permission denied). The operator \
                         needs cluster-scoped get on storageclasses."
                    )),
                    now,
                )));
            }
            Err(e) => return Err(Error::Kube(e)),
        }
    }
    Ok(None)
}

/// Publish a one-line advisory when a protected claim already exists on a different class.
///
/// A bound claim cannot be moved, so this names the claim and leaves the migration to the
/// documented stopped-app procedure (#820).
async fn advise_migration(
    plan: &servarr_resources::pvc::PvcPlan,
    pvc_name: &str,
    existing: &PersistentVolumeClaim,
    recorder: &Recorder,
    obj_ref: &ObjectReference,
) {
    let Some((_, desired)) = plan
        .protected_claims
        .iter()
        .find(|(name, _)| name == pvc_name)
    else {
        return;
    };
    let actual = existing
        .spec
        .as_ref()
        .and_then(|s| s.storage_class_name.clone());
    if &actual == desired {
        return;
    }
    let shown = actual.as_deref().unwrap_or("<cluster default>");
    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_: kube::runtime::events::EventType::Warning,
            reason: "ConfigStorageMigrationAdvisory",
            note: TenantSafeMessage::new(format!(
                "Protected config claim '{pvc_name}' is on StorageClass '{shown}'. Claims are \
                 immutable; migrate it with the documented stopped-app procedure."
            )),
            action: "PvcMigrationAdvisory",
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
    use servarr_crds::{AppType, PersistenceSpec, PvcVolume, ServarrApp, ServarrAppSpec};
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn protected_app() -> ServarrApp {
        let mut app = ServarrApp {
            metadata: ObjectMeta {
                name: Some("media-cleanuparr".into()),
                namespace: Some("media".into()),
                uid: Some("uid-820".into()),
                ..Default::default()
            },
            spec: ServarrAppSpec {
                app: AppType::Cleanuparr,
                ..Default::default()
            },
            status: None,
        };
        app.spec.persistence = Some(PersistenceSpec {
            volumes: vec![PvcVolume {
                name: "config".into(),
                mount_path: "/config".into(),
                size: "1Gi".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        app
    }

    const NOW: &str = "2026-01-01T00:00:00Z";

    fn recorder_for(client: &Client) -> Recorder {
        Recorder::new(
            client.clone(),
            kube::runtime::events::Reporter {
                controller: "test-controller".into(),
                instance: None,
            },
        )
    }

    fn not_found() -> serde_json::Value {
        serde_json::json!({
            "kind": "Status",
            "apiVersion": "v1",
            "status": "Failure",
            "reason": "NotFound",
            "code": 404
        })
    }

    /// The default persistence set for these apps also carries a `downloads` claim. Give it a
    /// discoverable 404 and a successful create so the test only exercises the config claim.
    async fn mount_other_claims(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path(
                "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-downloads",
            ))
            .respond_with(ResponseTemplate::new(404).set_body_json(not_found()))
            .mount(server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(
                "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-downloads",
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "apiVersion": "v1",
                "kind": "PersistentVolumeClaim",
                "metadata": {
                    "name": "media-cleanuparr-downloads",
                    "namespace": "media"
                }
            })))
            .mount(server)
            .await;
    }

    fn obj_ref() -> ObjectReference {
        ObjectReference {
            kind: Some("ServarrApp".into()),
            name: Some("media-cleanuparr".into()),
            namespace: Some("media".into()),
            uid: Some("app-uid-1".into()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn refuses_a_protected_config_claim_with_no_class() {
        let server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let recorder = Recorder::new(
            client.clone(),
            kube::runtime::events::Reporter {
                controller: "test-controller".into(),
                instance: None,
            },
        );
        let app = protected_app();
        let plan = servarr_resources::pvc::build_all(&app, None).expect("plan");

        let condition = apply(PvcApplyRequest {
            client: &client,
            ns: "media",
            plan,
            recorder: &recorder,
            obj_ref: &obj_ref(),
            now: "2026-01-01T00:00:00Z",
        })
        .await
        .expect("apply")
        .expect("condition");

        assert_eq!(condition.reason, "StorageClassRequired");
        assert_eq!(condition.status, "False");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn reports_a_missing_storage_class_and_creates_nothing() {
        let server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let recorder = Recorder::new(
            client.clone(),
            kube::runtime::events::Reporter {
                controller: "test-controller".into(),
                instance: None,
            },
        );
        let app = protected_app();
        let plan = servarr_resources::pvc::build_all(&app, Some("gone-class")).expect("plan");

        Mock::given(method("GET"))
            .and(path("/apis/storage.k8s.io/v1/storageclasses/gone-class"))
            .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "kind": "Status",
                "apiVersion": "v1",
                "status": "Failure",
                "reason": "NotFound",
                "code": 404
            })))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(
                "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
            ))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&server)
            .await;

        let condition = apply(PvcApplyRequest {
            client: &client,
            ns: "media",
            plan,
            recorder: &recorder,
            obj_ref: &obj_ref(),
            now: "2026-01-01T00:00:00Z",
        })
        .await
        .expect("apply")
        .expect("condition");

        assert_eq!(condition.reason, "StorageClassNotFound");
    }

    #[tokio::test]
    async fn creates_a_claim_when_the_class_exists() {
        let server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let recorder = recorder_for(&client);
        let plan = servarr_resources::pvc::build_all(&protected_app(), Some("openebs-hostpath"))
            .expect("plan");

        mount_other_claims(&server).await;
        Mock::given(method("GET"))
            .and(path(
                "/apis/storage.k8s.io/v1/storageclasses/openebs-hostpath",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "storage.k8s.io/v1",
                "kind": "StorageClass",
                "metadata": {"name": "openebs-hostpath"}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(
                "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
            ))
            .respond_with(ResponseTemplate::new(404).set_body_json(not_found()))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(
                "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "apiVersion": "v1",
                "kind": "PersistentVolumeClaim",
                "metadata": {
                    "name": "media-cleanuparr-config",
                    "namespace": "media"
                },
                "spec": {"storageClassName": "openebs-hostpath"}
            })))
            .mount(&server)
            .await;

        let condition = apply(PvcApplyRequest {
            client: &client,
            ns: "media",
            plan,
            recorder: &recorder,
            obj_ref: &obj_ref(),
            now: NOW,
        })
        .await
        .expect("apply");

        assert!(condition.is_none(), "a resolved class reports nothing");
    }

    #[tokio::test]
    async fn advises_migration_for_an_existing_claim_on_another_class() {
        let server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let recorder = recorder_for(&client);
        let plan = servarr_resources::pvc::build_all(&protected_app(), Some("openebs-hostpath"))
            .expect("plan");

        mount_other_claims(&server).await;
        Mock::given(method("GET"))
            .and(path(
                "/apis/storage.k8s.io/v1/storageclasses/openebs-hostpath",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "storage.k8s.io/v1",
                "kind": "StorageClass",
                "metadata": {"name": "openebs-hostpath"}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(
                "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "v1",
                "kind": "PersistentVolumeClaim",
                "metadata": {
                    "name": "media-cleanuparr-config",
                    "namespace": "media"
                },
                "spec": {"storageClassName": "nfs-synology"}
            })))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(
                "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
            ))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/apis/events.k8s.io/v1/namespaces/media/events"))
            .and(body_partial_json(serde_json::json!({
                "reason": "ConfigStorageMigrationAdvisory"
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "apiVersion": "events.k8s.io/v1",
                "kind": "Event",
                "metadata": {"name": "advisory", "namespace": "media"},
                "reason": "ConfigStorageMigrationAdvisory"
            })))
            .mount(&server)
            .await;

        let condition = apply(PvcApplyRequest {
            client: &client,
            ns: "media",
            plan,
            recorder: &recorder,
            obj_ref: &obj_ref(),
            now: NOW,
        })
        .await
        .expect("apply");

        assert!(condition.is_none());
        assert!(
            server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .any(|r| r.url.path().ends_with("/events")),
            "the advisory event must be published"
        );
    }

    #[tokio::test]
    async fn existing_claim_on_the_same_class_publishes_nothing() {
        let server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let recorder = recorder_for(&client);
        let plan = servarr_resources::pvc::build_all(&protected_app(), Some("openebs-hostpath"))
            .expect("plan");

        mount_other_claims(&server).await;
        Mock::given(method("GET"))
            .and(path(
                "/apis/storage.k8s.io/v1/storageclasses/openebs-hostpath",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "storage.k8s.io/v1",
                "kind": "StorageClass",
                "metadata": {"name": "openebs-hostpath"}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(
                "/api/v1/namespaces/media/persistentvolumeclaims/media-cleanuparr-config",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "v1",
                "kind": "PersistentVolumeClaim",
                "metadata": {
                    "name": "media-cleanuparr-config",
                    "namespace": "media"
                },
                "spec": {"storageClassName": "openebs-hostpath"}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/apis/events.k8s.io/v1/namespaces/media/events"))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&server)
            .await;

        let condition = apply(PvcApplyRequest {
            client: &client,
            ns: "media",
            plan,
            recorder: &recorder,
            obj_ref: &obj_ref(),
            now: NOW,
        })
        .await
        .expect("apply");

        assert!(condition.is_none());
    }

    #[tokio::test]
    async fn a_permission_denied_class_read_is_unknown() {
        let server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let recorder = recorder_for(&client);
        let plan = servarr_resources::pvc::build_all(&protected_app(), Some("openebs-hostpath"))
            .expect("plan");

        mount_other_claims(&server).await;
        Mock::given(method("GET"))
            .and(path(
                "/apis/storage.k8s.io/v1/storageclasses/openebs-hostpath",
            ))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "kind": "Status",
                "apiVersion": "v1",
                "status": "Failure",
                "reason": "Forbidden",
                "code": 403
            })))
            .mount(&server)
            .await;

        let condition = apply(PvcApplyRequest {
            client: &client,
            ns: "media",
            plan,
            recorder: &recorder,
            obj_ref: &obj_ref(),
            now: NOW,
        })
        .await
        .expect("apply")
        .expect("condition");

        assert_eq!(condition.reason, "StorageClassCheckFailed");
        assert_eq!(condition.status, "Unknown");
    }
}
