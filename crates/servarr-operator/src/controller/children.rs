//! The child objects of an app, before and after its Deployment.

use super::*;

/// The objects that exist before the Deployment.
///
/// The Deployment mounts the derived rpc-password Secret (#848). A new pod mounts keys of the
/// authorized-keys Secret and of the sshd ConfigMap with subPath, and a key that does not exist
/// yet becomes a directory. A missing ConfigMap of the app holds back the start of the pod
/// (#1065).
pub(super) async fn apply_prerequisites(pass: &Pass<'_>) -> Result<(), Error> {
    rpc_password::ensure_rpc_password_secret(
        pass.client,
        pass.app,
        &pass.ns,
        &pass.recorder,
        &pass.obj_ref,
    )
    .await?;
    let keys = servarr_resources::secret::build_authorized_keys(pass.app);
    pass.apply(keys, "authorized-keys Secret").await?;
    let sshd = servarr_resources::file_server::build_config(pass.app);
    pass.apply(sshd, "sshd settings ConfigMap").await?;
    apply_config_maps(pass).await
}

/// The objects that follow the Deployment.
///
/// Returns the `ConfigStorageReady` condition of an app with a protected config claim (#820).
pub(super) async fn apply(pass: &Pass<'_>) -> Result<Option<Condition>, Error> {
    // After the Deployment, which no longer mounts the old wrapper.
    wrapper_cleanup::delete_wrapper_config(pass.client, pass.app, &pass.ns).await;
    apply_service(pass).await?;
    let config_storage = apply_volumes(pass).await?;
    apply_network_policy(pass).await?;
    apply_secrets(pass).await?;
    apply_routes(pass).await?;
    apply_certificate(pass).await?;
    Ok(config_storage)
}

/// The Service name differs from the app name when `service_name` is set.
async fn apply_service(pass: &Pass<'_>) -> Result<(), Error> {
    let service = servarr_resources::service::build(pass.app).map_err(Error::AppDefaults)?;
    pass.apply(Some(service), "Service").await
}

/// The PVCs use get-or-create, because most of their fields are immutable.
///
/// A protected config volume with no StorageClass gets a condition and not the cluster default.
async fn apply_volumes(pass: &Pass<'_>) -> Result<Option<Condition>, Error> {
    let plan = servarr_resources::pvc::build_all(
        pass.app,
        pass.ctx.default_config_storage_class.as_deref(),
    )
    .map_err(Error::AppDefaults)?;
    let protected = !plan.blocked_config_claims.is_empty() || !plan.protected_claims.is_empty();
    let now = chrono_now();
    let problem = pvc_apply::apply(pvc_apply::PvcApplyRequest {
        client: pass.client,
        ns: &pass.ns,
        plan,
        recorder: &pass.recorder,
        obj_ref: &pass.obj_ref,
        now: &now,
    })
    .await?;
    Ok(protected.then(|| {
        problem.unwrap_or_else(|| {
            Condition::ok(
                condition_types::CONFIG_STORAGE_READY,
                "Configured",
                TenantSafeMessage::new("Protected config claim has a resolved StorageClass"),
                &now,
            )
        })
    }))
}

async fn apply_network_policy(pass: &Pass<'_>) -> Result<(), Error> {
    let operator_namespace = pass.ctx.operator_namespace.as_deref();
    let events =
        network_policy::reconcile(pass.client, pass.app, operator_namespace, &pass.pp).await?;
    for event in events {
        pass.publish(event).await;
    }
    Ok(())
}

async fn apply_config_maps(pass: &Pass<'_>) -> Result<(), Error> {
    use servarr_resources::configmap;
    let app = pass.app;
    pass.apply(configmap::build(app), "ConfigMap").await?;
    pass.apply(configmap::build_tar_unpack(app), "tar-unpack ConfigMap")
        .await?;
    pass.apply(
        configmap::build_prowlarr_definitions(app),
        "Prowlarr definitions ConfigMap",
    )
    .await?;
    pass.apply(configmap::build_bazarr_init(app), "Bazarr init ConfigMap")
        .await?;
    pass.apply(
        configmap::build_unpackerr_init(app),
        "Unpackerr init ConfigMap",
    )
    .await
}

/// Create the API key Secret, and roll the pods when the admin Secret changes.
///
/// The checksum annotation rolls the pods of Sonarr, Radarr, Lidarr and Prowlarr. Transmission gets no
/// annotation, and Tautulli writes its login at pod start, so a changed Secret takes effect at
/// the next pod restart, and the credential check
/// of each pass reports the difference.
async fn apply_secrets(pass: &Pass<'_>) -> Result<(), Error> {
    tracing::debug!(name = %pass.name, "ensuring API key secret");
    ensure_api_key_secret(pass.client, pass.app).await?;
    let rolls = matches!(
        pass.app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr | AppType::Tautulli
    );
    if rolls && let Some(ref credentials) = pass.app.spec.admin_credentials {
        let secret_name = &credentials.secret_name;
        tracing::debug!(name = %pass.name, %secret_name, "patching admin credentials checksum");
        let skipped = patch_admin_credentials_checksum(pass.client, pass.app, secret_name).await?;
        if let Some(note) = skipped {
            pass.publish(TenantEvent {
                type_: EventType::Warning,
                reason: "CredentialsRolloutSkipped",
                note,
                action: "RolloutCheck",
            })
            .await;
        }
    }
    Ok(())
}

async fn apply_routes(pass: &Pass<'_>) -> Result<(), Error> {
    for route in tcp_routes::delete_unwanted(pass.client, pass.app, &pass.ns).await {
        pass.publish(TenantEvent {
            type_: EventType::Warning,
            reason: "StaleRouteNotDeleted",
            note: TenantSafeMessage::new(format!(
                "Cannot check or delete the TCPRoute {route}, so its port can stay open. \
                 If the route exists, delete it by hand. The operator needs get and \
                 delete on tcproutes."
            )),
            action: "DeleteRoute",
        })
        .await;
    }
    // The first-run routes of Cleanuparr (#785) and Houndarr (#786) need no login.
    if cleanuparr_bootstrap::holds_route(pass.app) {
        tracing::debug!(name = %pass.name, "holding the route until the Cleanuparr bootstrap is ready");
        return Ok(());
    }
    if houndarr_bootstrap::holds_route(pass.app) {
        tracing::debug!(name = %pass.name, "holding the route until the Houndarr bootstrap is ready");
        return Ok(());
    }
    // A TCPRoute replaces the HTTPRoute when the route type is Tcp or TLS is on.
    if tcp_routes::apply(pass.client, pass.app, &pass.ns, &pass.pp).await? {
        return Ok(());
    }
    let route = servarr_resources::httproute::build(pass.app).map_err(Error::AppDefaults)?;
    let Some(route) = route else {
        return Ok(());
    };
    let api_resource = kube::discovery::ApiResource {
        group: "gateway.networking.k8s.io".into(),
        version: "v1".into(),
        api_version: "gateway.networking.k8s.io/v1".into(),
        kind: "HTTPRoute".into(),
        plural: "httproutes".into(),
    };
    pass.apply_dynamic(&api_resource, &route).await
}

async fn apply_certificate(pass: &Pass<'_>) -> Result<(), Error> {
    let cert = servarr_resources::certificate::build(pass.app).map_err(Error::AppDefaults)?;
    let Some(cert) = cert else {
        return Ok(());
    };
    let api_resource = kube::discovery::ApiResource {
        group: "cert-manager.io".into(),
        version: "v1".into(),
        api_version: "cert-manager.io/v1".into(),
        kind: "Certificate".into(),
        plural: "certificates".into(),
    };
    pass.apply_dynamic(&api_resource, &cert).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn the_prerequisites_apply_the_scripts_config_map() {
        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path_regex("/configmaps/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "v1", "kind": "ConfigMap", "metadata": { "name": "t" }
            })))
            .expect(1..)
            .mount(&server)
            .await;
        let mut ctx = Context::for_test(crate::testutils::build_mock_client(&server.uri()).await);
        ctx.app_api_base_override = Some(server.uri());
        let mut app = ServarrApp::new("t", Default::default());
        app.spec.app = AppType::Transmission;
        app.metadata.namespace = Some("media".into());
        app.metadata.uid = Some("uid-t".into());

        apply_prerequisites(&Pass::new(&app, &ctx))
            .await
            .expect("prerequisites");

        let scripts = servarr_resources::configmap::build(&app)
            .and_then(|map| map.metadata.name)
            .expect("Transmission has a scripts ConfigMap");
        let requests = server.received_requests().await.expect("requests");
        assert!(
            requests
                .iter()
                .any(|r| r.url.path().ends_with(&format!("/configmaps/{scripts}"))),
            "{scripts} is not applied"
        );
    }

    #[tokio::test]
    async fn a_failed_config_map_fails_the_prerequisites_and_names_the_object() {
        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal detail"))
            .mount(&server)
            .await;
        let mut ctx = Context::for_test(crate::testutils::build_mock_client(&server.uri()).await);
        ctx.app_api_base_override = Some(server.uri());
        let mut app = ServarrApp::new("t", Default::default());
        app.spec.app = AppType::Transmission;
        app.metadata.namespace = Some("media".into());
        app.metadata.uid = Some("uid-t".into());

        let error = apply_prerequisites(&Pass::new(&app, &ctx))
            .await
            .expect_err("the ConfigMap is refused");

        let summary = error.public_summary();
        assert!(summary.starts_with("cannot apply "), "{summary}");
        assert!(summary.contains("ConfigMap t"), "{summary}");
        assert!(!summary.contains("internal detail"), "{summary}");
    }

    #[tokio::test]
    async fn a_refused_deployment_apply_names_the_deployment() {
        let server = MockServer::start().await;
        let answer = |code: u16| {
            ResponseTemplate::new(code).set_body_json(serde_json::json!({
                "kind": "Status", "apiVersion": "v1", "status": "Failure",
                "reason": "x", "code": code
            }))
        };
        Mock::given(method("GET"))
            .respond_with(answer(404))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .respond_with(answer(422))
            .mount(&server)
            .await;
        let ctx = Context::for_test(crate::testutils::build_mock_client(&server.uri()).await);
        let mut app = ServarrApp::new("t", Default::default());
        app.metadata.namespace = Some("media".into());
        app.metadata.uid = Some("uid-t".into());

        let error = crate::controller::workload::apply(&Pass::new(&app, &ctx), &Default::default())
            .await
            .expect_err("the apply is refused");

        let summary = error.public_summary();
        assert!(
            summary.starts_with("cannot apply Deployment t: "),
            "{summary}"
        );
    }
}
