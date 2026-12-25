//! The Prowlarr and Seerr cleanup finalizers of the Servarr v3 apps.

use super::sync_instances::{Scope, syncing_instances};
use super::*;

/// What the finalizer step leaves for the rest of the pass.
#[derive(Debug, Default)]
pub(super) struct Finalized {
    /// Ends the pass, because the app is being deleted.
    pub(super) done: Option<Action>,
    /// A failed list of the ServarrApps. The pass returns it at its end, so that it runs again
    /// and adds the finalizer (#1118).
    pub(super) list_failure: Option<Error>,
}

pub(super) async fn reconcile(pass: &Pass<'_>) -> Result<Finalized, Error> {
    if !matches!(
        pass.app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr
    ) {
        return Ok(Finalized::default());
    }
    if pass.app.metadata.deletion_timestamp.is_some() {
        let done = Some(clean_up(pass).await?);
        return Ok(Finalized {
            done,
            list_failure: None,
        });
    }
    let list_failure = add_missing(pass).await?;
    Ok(Finalized {
        done: None,
        list_failure,
    })
}

/// The namespace of the app, seen as far as the operator watches.
fn scope<'a>(pass: &'a Pass<'_>) -> Scope<'a> {
    Scope {
        namespace: &pass.ns,
        cluster_wide: pass.ctx.watch_namespace.is_none(),
    }
}

fn has_finalizer(app: &ServarrApp, finalizer: &str) -> bool {
    app.finalizers().iter().any(|f| f == finalizer)
}

async fn patch_finalizers(pass: &Pass<'_>, finalizers: &[String]) -> Result<(), Error> {
    // With the resourceVersion, a stale list gets a 409 and the pass runs again.
    let patch = serde_json::json!({
        "metadata": {
            "finalizers": finalizers,
            "resourceVersion": pass.app.metadata.resource_version,
        }
    });
    Api::<ServarrApp>::namespaced(pass.client.clone(), &pass.ns)
        .patch(&pass.name, &PatchParams::default(), &Patch::Merge(patch))
        .await
        .map_err(Error::Kube)?;
    Ok(())
}

/// One patch adds every missing finalizer, because a merge patch replaces the whole list.
///
/// Returns the error of a failed list, after the other finalizer is added.
async fn add_missing(pass: &Pass<'_>) -> Result<Option<Error>, Error> {
    let mut finalizers = pass.app.finalizers().to_vec();
    let mut list_failure = None;
    if !has_finalizer(pass.app, PROWLARR_FINALIZER) {
        match prowlarr_sync_exists(pass.client, scope(pass)).await {
            Ok(true) => finalizers.push(PROWLARR_FINALIZER.to_string()),
            Ok(false) => {}
            Err(e) => list_failure = Some(e),
        }
    }
    if !has_finalizer(pass.app, SEERR_FINALIZER) {
        match seerr_sync_exists(pass.client, scope(pass)).await {
            Ok(true) => finalizers.push(SEERR_FINALIZER.to_string()),
            Ok(false) => {}
            Err(e) => list_failure = Some(e),
        }
    }
    if finalizers.len() != pass.app.finalizers().len() {
        patch_finalizers(pass, &finalizers).await?;
    }
    if let Some(ref e) = list_failure {
        pass.publish(TenantEvent {
            type_: EventType::Warning,
            reason: "CleanupFinalizerNotAdded",
            note: TenantSafeMessage::new(format!(
                "Cannot list the ServarrApps, so a cleanup finalizer can be missing. A delete \
                 before the next pass can leave a Prowlarr or Seerr registration: {}",
                servarr_api::k8s::kube_err_public_summary(e)
            )),
            action: "AddFinalizer",
        })
        .await;
    }
    Ok(list_failure.map(Error::Kube))
}

/// The finalizers that stay after the cleanup attempts of a deleted app.
fn kept(existing: &[String], prowlarr_done: bool, seerr_done: bool) -> Vec<String> {
    existing
        .iter()
        .filter(|x| {
            !(prowlarr_done && *x == PROWLARR_FINALIZER || seerr_done && *x == SEERR_FINALIZER)
        })
        .cloned()
        .collect()
}

/// Remove the registrations of a deleted app, then the finalizers whose cleanup finished.
///
/// A cleanup finishes when it succeeds, or when it proves that the target is gone. A transient
/// failure keeps its finalizer, and the returned error makes `error_policy` requeue. A finalizer
/// that was never present does not block, even when its cleanup failed.
async fn clean_up(pass: &Pass<'_>) -> Result<Action, Error> {
    for (finalizer, kind) in [
        (PROWLARR_FINALIZER, AppType::Prowlarr),
        (SEERR_FINALIZER, AppType::Seerr),
    ] {
        warn_if_unmatched(pass, finalizer, kind).await;
    }
    let prowlarr = cleanup_prowlarr_registration(
        pass.client,
        pass.app,
        scope(pass),
        &pass.recorder,
        &pass.obj_ref,
        pass.base_url_override(),
    )
    .await;
    if let Err(ref e) = prowlarr {
        warn!(name = %pass.name, error = %e, "failed to clean up Prowlarr registration");
    }
    let seerr = cleanup_seerr_registration(
        pass.client,
        pass.app,
        scope(pass),
        &pass.recorder,
        &pass.obj_ref,
        pass.base_url_override(),
    )
    .await;
    if let Err(ref e) = seerr {
        warn!(name = %pass.name, error = %e, "failed to clean up Seerr registration");
    }

    let existing = pass.app.finalizers();
    let finalizers = kept(existing, prowlarr.is_ok(), seerr.is_ok());
    if finalizers != existing {
        patch_finalizers(pass, &finalizers).await?;
    }
    let still_pending = finalizers
        .iter()
        .any(|x| x == PROWLARR_FINALIZER || x == SEERR_FINALIZER);
    if still_pending {
        return Err(Error::CleanupPending);
    }
    Ok(Action::await_change())
}

/// Say so when a finalizer is present and no instance syncs the namespace now, because the
/// finalizer goes with no registration removed. A failed list is left to the cleanup.
async fn warn_if_unmatched(pass: &Pass<'_>, finalizer: &str, kind: AppType) {
    if !has_finalizer(pass.app, finalizer) {
        return;
    }
    let found = syncing_instances(pass.client, scope(pass), kind.clone()).await;
    if !found.is_ok_and(|instances| instances.is_empty()) {
        return;
    }
    warn!(name = %pass.name, %kind, "no instance syncs the namespace; nothing to clean up");
    pass.publish(TenantEvent {
        type_: EventType::Warning,
        reason: "CleanupSkipped",
        note: TenantSafeMessage::new(format!(
            "No {kind} with autoRemove syncs this namespace, so none was changed. Remove the \
             entry for this app by hand if one is left"
        )),
        action: "Finalize",
    })
    .await;
}

/// Check if any Prowlarr instance syncs the namespace.
pub(super) async fn prowlarr_sync_exists(
    client: &Client,
    scope: impl Into<Scope<'_>>,
) -> Result<bool, kube::Error> {
    sync_exists(client, scope.into(), AppType::Prowlarr).await
}

/// Check if any Seerr instance syncs the namespace.
pub(super) async fn seerr_sync_exists(
    client: &Client,
    scope: impl Into<Scope<'_>>,
) -> Result<bool, kube::Error> {
    sync_exists(client, scope.into(), AppType::Seerr).await
}

async fn sync_exists(
    client: &Client,
    scope: Scope<'_>,
    kind: AppType,
) -> Result<bool, kube::Error> {
    let instances = syncing_instances(client, scope, kind.clone())
        .await
        .inspect_err(|e| {
            warn!(error = %kube_err_summary(e), namespace = %scope.namespace, %kind,
                cluster_wide = scope.cluster_wide,
                "failed to list ServarrApps for the sync check; the pass runs again");
        })?;
    Ok(!instances.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn app(name: &str, spec: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1",
            "kind": "ServarrApp",
            "metadata": { "name": name, "namespace": "test", "uid": name },
            "spec": spec
        })
    }

    proptest::proptest! {
        #[test]
        fn a_cleanup_drops_only_its_own_finished_finalizer(
            existing in proptest::collection::vec(
                proptest::prop_oneof![
                    proptest::strategy::Just(PROWLARR_FINALIZER.to_string()),
                    proptest::strategy::Just(SEERR_FINALIZER.to_string()),
                    "[a-z]{1,8}/[a-z]{1,8}",
                ],
                0..6,
            ),
            prowlarr_done: bool,
            seerr_done: bool,
        ) {
            let kept = kept(&existing, prowlarr_done, seerr_done);
            let expected: Vec<String> = existing
                .iter()
                .filter(|f| match f.as_str() {
                    PROWLARR_FINALIZER => !prowlarr_done,
                    SEERR_FINALIZER => !seerr_done,
                    _ => true,
                })
                .cloned()
                .collect();
            proptest::prop_assert_eq!(kept, expected);
        }
    }

    #[tokio::test]
    async fn one_pass_keeps_both_missing_finalizers() {
        assert_both_after_one_pass(&[]).await;
    }

    #[tokio::test]
    async fn a_present_finalizer_stays_once() {
        assert_both_after_one_pass(&[PROWLARR_FINALIZER]).await;
        assert_both_after_one_pass(&[SEERR_FINALIZER]).await;
    }

    #[tokio::test]
    async fn a_pass_with_both_finalizers_sends_no_patch() {
        let server = MockServer::start().await;
        let present = [PROWLARR_FINALIZER, SEERR_FINALIZER];
        let (sonarr, ctx) = sonarr_app(&server, serde_json::json!({ "finalizers": present })).await;

        reconcile(&Pass::new(&sonarr, &ctx)).await.expect("pass");

        assert!(patches(&server).await.is_empty());
    }

    #[tokio::test]
    async fn a_finalizer_that_was_never_present_does_not_block_a_delete() {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let deleted = serde_json::json!({ "deletionTimestamp": "2026-01-01T00:00:00Z" });
        let (sonarr, ctx) = sonarr_app(&server, deleted).await;

        let finalized = reconcile(&Pass::new(&sonarr, &ctx)).await.expect("pass");

        assert_eq!(finalized.done, Some(Action::await_change()));
        let requests = server.received_requests().await.expect("requests");
        assert!(
            !requests.is_empty(),
            "the cleanup must have called the API and failed"
        );
    }

    /// A Sonarr app with the given metadata fields, and a context that calls `server`.
    async fn sonarr_app(server: &MockServer, metadata: serde_json::Value) -> (ServarrApp, Context) {
        let mut sonarr = app("sonarr", serde_json::json!({"app": "Sonarr"}));
        for (key, value) in metadata.as_object().expect("metadata") {
            sonarr["metadata"][key] = value.clone();
        }
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        let ctx = Context::for_test(Client::try_from(config).expect("client"));
        (serde_json::from_value(sonarr).expect("app"), ctx)
    }

    async fn patches(server: &MockServer) -> Vec<serde_json::Value> {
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
    async fn one_failed_list_does_not_stop_the_other_finalizer() {
        let server = MockServer::start().await;
        let prowlarr = app(
            "prowlarr",
            serde_json::json!({"app": "Prowlarr", "prowlarrSync": {"enabled": true}}),
        );
        Mock::given(wiremock::matchers::method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrAppList",
                "metadata": {}, "items": [prowlarr]
            })))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(wiremock::matchers::method("PATCH"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(app("sonarr", serde_json::json!({"app": "Sonarr"}))),
            )
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let (sonarr, ctx) = sonarr_app(&server, serde_json::json!({})).await;

        let finalized = reconcile(&Pass::new(&sonarr, &ctx)).await.expect("pass");

        assert!(matches!(finalized.list_failure, Some(Error::Kube(_))));
        let patches = patches(&server).await;
        assert_eq!(
            patches[0]["metadata"]["finalizers"],
            serde_json::json!([PROWLARR_FINALIZER])
        );
    }

    #[tokio::test]
    async fn a_failed_list_is_returned_for_the_end_of_the_pass() {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let (sonarr, ctx) = sonarr_app(&server, serde_json::json!({})).await;

        let finalized = reconcile(&Pass::new(&sonarr, &ctx)).await.expect("pass");

        assert!(finalized.done.is_none());
        assert!(matches!(finalized.list_failure, Some(Error::Kube(_))));
    }

    async fn assert_both_after_one_pass(present: &[&str]) {
        let server = MockServer::start().await;
        let base = "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps";
        let list = serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1",
            "kind": "ServarrAppList",
            "metadata": {},
            "items": [
                app("prowlarr", serde_json::json!({"app": "Prowlarr", "prowlarrSync": {"enabled": true}})),
                app("seerr", serde_json::json!({"app": "Seerr", "seerrSync": {"enabled": true}})),
            ]
        });
        Mock::given(method("GET"))
            .and(path(base))
            .respond_with(ResponseTemplate::new(200).set_body_json(list))
            .mount(&server)
            .await;
        let mut sonarr = app("sonarr", serde_json::json!({"app": "Sonarr"}));
        sonarr["metadata"]["finalizers"] = serde_json::json!(present);
        sonarr["metadata"]["resourceVersion"] = "7".into();
        Mock::given(method("PATCH"))
            .and(path(format!("{base}/sonarr")))
            .respond_with(ResponseTemplate::new(200).set_body_json(&sonarr))
            .mount(&server)
            .await;
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        let ctx = Context::for_test(Client::try_from(config).expect("client"));
        let sonarr: ServarrApp = serde_json::from_value(sonarr).expect("app");

        reconcile(&Pass::new(&sonarr, &ctx)).await.expect("pass");

        let sent = patches(&server).await;
        let [patch] = sent.as_slice() else {
            panic!("expected one finalizer patch, got {sent:?}");
        };
        // The resourceVersion makes the API server refuse a patch of a stale list.
        assert_eq!(patch["metadata"]["resourceVersion"], "7");
        let finalizers = patch["metadata"]["finalizers"]
            .as_array()
            .expect("finalizers");
        let mut names: Vec<_> = finalizers.iter().filter_map(|f| f.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, [SEERR_FINALIZER, PROWLARR_FINALIZER]);
    }
}
