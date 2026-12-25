//! The Prowlarr and Seerr cleanup finalizers of the Servarr v3 apps.

use super::*;

/// Returns the action that ends the pass when the app is being deleted.
pub(super) async fn reconcile(pass: &Pass<'_>) -> Result<Option<Action>, Error> {
    if !matches!(
        pass.app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr
    ) {
        return Ok(None);
    }
    if pass.app.metadata.deletion_timestamp.is_some() {
        return clean_up(pass).await.map(Some);
    }
    add_missing(pass).await?;
    Ok(None)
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
async fn add_missing(pass: &Pass<'_>) -> Result<(), Error> {
    let mut finalizers = pass.app.finalizers().to_vec();
    if !has_finalizer(pass.app, PROWLARR_FINALIZER)
        && prowlarr_sync_exists(pass.client, &pass.ns).await
    {
        finalizers.push(PROWLARR_FINALIZER.to_string());
    }
    if !has_finalizer(pass.app, SEERR_FINALIZER) && seerr_sync_exists(pass.client, &pass.ns).await {
        finalizers.push(SEERR_FINALIZER.to_string());
    }
    if finalizers.len() == pass.app.finalizers().len() {
        return Ok(());
    }
    patch_finalizers(pass, &finalizers).await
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
    let prowlarr = cleanup_prowlarr_registration(
        pass.client,
        pass.app,
        &pass.ns,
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
        &pass.ns,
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

/// Check if any Prowlarr instance with prowlarr_sync.enabled exists in the namespace.
pub(super) async fn prowlarr_sync_exists(client: &Client, namespace: &str) -> bool {
    use kube::api::ListParams;
    let api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    match api.list(&ListParams::default()).await {
        Ok(list) => list.iter().any(|a| {
            a.spec.app == AppType::Prowlarr
                && a.spec.prowlarr_sync.as_ref().is_some_and(|s| s.enabled)
        }),
        Err(e) => {
            warn!(error = %kube_err_summary(&e), %namespace, "failed to list ServarrApps for prowlarr-sync check, assuming no sync exists");
            false
        }
    }
}

/// Check if any Seerr instance with seerr_sync.enabled exists in the namespace.
pub(super) async fn seerr_sync_exists(client: &Client, namespace: &str) -> bool {
    use kube::api::ListParams;
    let api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    match api.list(&ListParams::default()).await {
        Ok(list) => list.iter().any(|a| {
            a.spec.app == AppType::Seerr && a.spec.seerr_sync.as_ref().is_some_and(|s| s.enabled)
        }),
        Err(e) => {
            warn!(error = %kube_err_summary(&e), %namespace, "failed to list ServarrApps for seerr-sync check, assuming no sync exists");
            false
        }
    }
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

        let action = reconcile(&Pass::new(&sonarr, &ctx)).await.expect("pass");

        assert_eq!(action, Some(Action::await_change()));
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
