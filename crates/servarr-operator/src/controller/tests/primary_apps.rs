//! Which instance a sync uses when its target holds one.

use super::*;

fn app_json(name: &str, spec: serde_json::Value) -> serde_json::Value {
    json!({
        "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
        "metadata": { "name": name, "namespace": "test", "uid": name },
        "spec": spec
    })
}

#[tokio::test]
async fn subgen_uses_the_jellyfin_with_no_instance_and_names_the_other() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    let apps = json!([
        app_json(
            "a-4k",
            json!({ "app": "Jellyfin", "instance": "4k", "apiKeySecret": "other" }),
        ),
        app_json(
            "main",
            json!({ "app": "Jellyfin", "apiKeySecret": "jellyfin-key" })
        ),
    ]);
    mount_servarrapps_list(&mock_server, apps).await;
    let data = json!({ "api-key": "c29uYXJyLWtleQ==" });
    mount_secret_mock(&mock_server, "test", "jellyfin-key", data).await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "apps/v1", "kind": "Deployment", "metadata": { "name": "my-subgen" }
        })))
        .mount(&mock_server)
        .await;

    let skipped = sync_subgen_jellyfin(&client, &subgen, "test", Some(&mock_server.uri()))
        .await
        .expect("sync");

    assert_eq!(skipped, ["jellyfin a-4k (Subgen holds one)"]);
}

#[tokio::test]
async fn maintainerr_names_a_second_plex() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let m_server = MockServer::start().await;
    let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
    mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
    let data = json!({ "plex-token": "bXktcGxleC10b2tlbg==" });
    mount_secret_mock(&mock_server, "test", "plex-token-secret", data).await;
    let apps = json!([plex_app_json("plex-b"), plex_app_json("plex-a")]);
    mount_servarrapps_list(&mock_server, apps).await;
    mount_maintainerr_list_mocks(&m_server).await;

    let message = sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri()))
        .await
        .expect_err("no Plex endpoint answers")
        .to_string();

    assert!(message.contains("plex plex-a"), "{message}");
    assert!(
        message.contains("plex plex-b (Maintainerr holds one)"),
        "{message}"
    );
}

#[tokio::test]
async fn a_failed_subgen_sync_names_the_other_jellyfin() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    let apps = json!([
        app_json("a-4k", json!({ "app": "Jellyfin", "instance": "4k" })),
        app_json("main", json!({ "app": "Jellyfin" })),
    ]);
    mount_servarrapps_list(&mock_server, apps).await;

    let message = sync_subgen_jellyfin(&client, &subgen, "test", None)
        .await
        .expect_err("the primary has no key")
        .to_string();

    assert!(
        message.contains("Jellyfin main has no apiKeySecret"),
        "{message}"
    );
    assert!(
        message.contains("Skipped: jellyfin a-4k (Subgen holds one)"),
        "{message}"
    );
}

#[tokio::test]
async fn a_failed_subgen_patch_names_both_jellyfins() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    let apps = json!([
        app_json("a-4k", json!({ "app": "Jellyfin", "instance": "4k" })),
        app_json("main", json!({ "app": "Jellyfin", "apiKeySecret": "jf" })),
    ]);
    mount_servarrapps_list(&mock_server, apps).await;
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/test/secrets/jf"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "Secret", "metadata": { "name": "jf" },
            "data": { "api-key": "a2V5" }
        })))
        .mount(&mock_server)
        .await;

    let message = sync_subgen_jellyfin(&client, &subgen, "test", None)
        .await
        .expect_err("no Deployment to patch")
        .to_string();

    assert!(message.contains("for Jellyfin main"), "{message}");
    assert!(
        message.contains("jellyfin a-4k (Subgen holds one)"),
        "{message}"
    );
}

#[tokio::test]
async fn a_deleted_app_is_removed_from_each_syncing_prowlarr() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    mount_event_post_mock(&mock_server).await;
    let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
    let sync =
        json!({ "app": "Prowlarr", "apiKeySecret": "pk", "prowlarrSync": { "enabled": true } });
    let apps = json!([app_json("one", sync.clone()), app_json("two", sync)]);
    mount_servarrapps_list(&mock_server, apps).await;
    mount_secret_mock(&mock_server, "test", "pk", json!({ "api-key": "a2V5" })).await;

    let prowlarr = MockServer::start().await;
    let url = "http://my-sonarr.test.svc:8989";
    Mock::given(method("GET"))
        .and(path("/api/v1/applications"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": 1, "name": "sonarr", "fields": [{ "name": "baseUrl", "value": url }] }
        ])))
        .mount(&prowlarr)
        .await;
    // The first instance answers that the application is gone, and the second is still cleaned.
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(404))
        .expect(2)
        .mount(&prowlarr)
        .await;

    let recorder = Recorder::new(client.clone(), "test".into());
    let outcome = crate::controller::cleanup::cleanup_prowlarr_registration_body(
        &client,
        &app,
        "test",
        &recorder,
        &app.object_ref(&()),
        Some(&prowlarr.uri()),
    )
    .await;

    assert!(outcome.is_ok());
}

#[tokio::test]
async fn a_prowlarr_with_no_key_secret_does_not_stop_the_others() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    mount_event_post_mock(&mock_server).await;
    let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
    let sync = |secret: &str| json!({ "app": "Prowlarr", "apiKeySecret": secret, "prowlarrSync": { "enabled": true } });
    let apps = json!([app_json("one", sync("gone")), app_json("two", sync("pk"))]);
    mount_servarrapps_list(&mock_server, apps).await;
    mount_secret_mock(&mock_server, "test", "pk", json!({ "api-key": "a2V5" })).await;

    let prowlarr = MockServer::start().await;
    let url = "http://my-sonarr.test.svc:8989";
    Mock::given(method("GET"))
        .and(path("/api/v1/applications"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": 1, "name": "sonarr", "fields": [{ "name": "baseUrl", "value": url }] }
        ])))
        .mount(&prowlarr)
        .await;
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&prowlarr)
        .await;

    let recorder = Recorder::new(client.clone(), "test".into());
    let outcome = crate::controller::cleanup::cleanup_prowlarr_registration_body(
        &client,
        &app,
        "test",
        &recorder,
        &app.object_ref(&()),
        Some(&prowlarr.uri()),
    )
    .await;

    // A missing Secret counts as complete, after the other instance is cleaned.
    let failure = outcome.expect_err("one instance has no Secret");
    assert_eq!(
        failure.severity,
        crate::controller::cleanup_classify::CleanupSeverity::Terminal
    );
}

#[tokio::test]
async fn a_prowlarr_of_another_namespace_is_cleaned_and_named_with_it() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    mount_event_post_mock(&mock_server).await;
    let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
    let mut far = app_json(
        "far",
        json!({ "app": "Prowlarr", "apiKeySecret": "gone",
            "prowlarrSync": { "enabled": true, "namespaceScope": "test" } }),
    );
    far["metadata"]["namespace"] = "infra".into();
    Mock::given(method("GET"))
        .and(path("/apis/servarr.dev/v1alpha1/servarrapps"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrAppList",
            "metadata": {}, "items": [far]
        })))
        .mount(&mock_server)
        .await;
    mount_kube_status_error(
        &mock_server,
        "/api/v1/namespaces/infra/secrets/gone",
        403,
        "seed",
    )
    .await;

    let recorder = Recorder::new(client.clone(), "test".into());
    let scope = crate::controller::sync_instances::Scope {
        namespace: "test",
        cluster_wide: true,
    };
    let failure = crate::controller::cleanup::cleanup_prowlarr_registration_body(
        &client,
        &app,
        scope,
        &recorder,
        &app.object_ref(&()),
        None,
    )
    .await
    .expect_err("the key of the other namespace is refused");

    assert_eq!(
        failure.tenant_msg.to_string(),
        "infra/far: cannot read its API key"
    );
}

#[tokio::test]
async fn subgen_refuses_a_jellyfin_of_another_namespace() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let subgen = make_test_app("my-subgen", "test", AppType::Subgen);

    let message = sync_subgen_jellyfin(&client, &subgen, "media", None)
        .await
        .expect_err("the pod cannot read the Secret")
        .to_string();

    assert!(message.contains("another namespace"), "{message}");
    let requests = mock_server.received_requests().await.unwrap_or_default();
    assert!(requests.is_empty(), "nothing is read or written");
}

#[tokio::test]
async fn a_refused_api_key_is_named_apart_from_a_missing_one() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
    app.spec.api_key_secret = Some("key".into());
    app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
        secret_name: "admin-creds".into(),
    });
    let account = json!({ "username": "dXNlcg==", "password": "cGFzcw==" });
    mount_secret_mock(&mock_server, "test", "admin-creds", account).await;
    mount_secret_mock(&mock_server, "test", "key", json!({ "api-key": "a2V5" })).await;
    Mock::given(method("GET"))
        .and(path("/api/v3/config/host"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&mock_server)
        .await;

    let condition = sync_admin_credentials(&client, &app, Some(&mock_server.uri()), None, None)
        .await
        .expect("a refused key is reported");

    assert_eq!(condition.reason, "ApiKeyRejected");
}

fn subgen_deployment(env: &[&str]) -> Deployment {
    let env: Vec<_> = env
        .iter()
        .map(|name| json!({ "name": name, "value": "x" }))
        .collect();
    serde_json::from_value(json!({
        "apiVersion": "apps/v1", "kind": "Deployment",
        "metadata": { "name": "my-subgen" },
        "spec": { "selector": {}, "template": { "spec": { "containers": [
            { "name": "subgen", "env": env }
        ] } } }
    }))
    .expect("Deployment")
}

#[test]
fn the_drift_check_does_not_see_the_variables_of_the_sync() {
    let subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    let desired = subgen_deployment(&["TZ"]);
    let mut live = subgen_deployment(&["TZ", "JELLYFIN_SERVER", "JELLYFIN_TOKEN"]);

    assert!(crate::controller::subgen_sync::take_sync_env(
        &subgen, &desired, &mut live
    ));
    assert_eq!(live, desired);
}

#[test]
fn a_variable_of_the_spec_stays() {
    let subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    let desired = subgen_deployment(&["JELLYFIN_SERVER"]);
    let mut live = desired.clone();

    assert!(!crate::controller::subgen_sync::take_sync_env(
        &subgen, &desired, &mut live
    ));
    assert_eq!(live, desired);
}

#[tokio::test]
async fn only_a_sync_that_is_off_releases_its_variables() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    Mock::given(method("PATCH"))
        .and(wiremock::matchers::query_param(
            "fieldManager",
            "servarr-operator/subgen",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(subgen_deployment(&[])))
        .expect(1)
        .mount(&mock_server)
        .await;
    let api = Api::<Deployment>::namespaced(client, "test");
    let mut subgen = make_test_app("my-subgen", "test", AppType::Subgen);

    crate::controller::subgen_sync::release_sync_env(&api, &subgen)
        .await
        .expect("release");
    subgen.spec.subgen_sync =
        Some(serde_json::from_value(json!({ "enabled": true })).expect("sync spec"));
    crate::controller::subgen_sync::release_sync_env(&api, &subgen)
        .await
        .expect("nothing to release");
}
