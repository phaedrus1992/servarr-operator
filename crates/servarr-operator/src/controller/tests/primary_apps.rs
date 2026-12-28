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
async fn subgen_leaves_out_a_variable_that_the_spec_sets() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let mut subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    subgen.spec.env = vec![
        serde_json::from_value(json!({ "name": "JELLYFIN_SERVER", "value": "http://other" }))
            .expect("env var"),
    ];
    let apps = json!([app_json(
        "main",
        json!({ "app": "Jellyfin", "apiKeySecret": "jellyfin-key" })
    )]);
    mount_servarrapps_list(&mock_server, apps).await;
    let data = json!({ "api-key": "c29uYXJyLWtleQ==" });
    mount_secret_mock(&mock_server, "test", "jellyfin-key", data).await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "apps/v1", "kind": "Deployment", "metadata": { "name": "my-subgen" }
        })))
        .mount(&mock_server)
        .await;

    let skipped = sync_subgen_jellyfin(&client, &subgen, "test", None)
        .await
        .expect("sync");

    assert_eq!(skipped, ["JELLYFIN_SERVER (spec.env sets it)"]);
    let requests = mock_server.received_requests().await.expect("requests");
    let patch = requests
        .iter()
        .find(|r| r.method.as_str() == "PATCH")
        .expect("patch");
    let body = String::from_utf8_lossy(&patch.body);
    assert!(!body.contains("JELLYFIN_SERVER"), "{body}");
    assert!(body.contains("JELLYFIN_TOKEN"), "{body}");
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
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "Namespace",
            "metadata": { "name": "test",
                "annotations": { "servarr.dev/allow-sync-from": "infra" } }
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
    owned_deployment(env, &[])
}

/// A Deployment with the variables `env`, of which the sync manager owns `owned`.
fn owned_deployment(env: &[&str], owned: &[&str]) -> Deployment {
    let env: Vec<_> = env
        .iter()
        .map(|name| json!({ "name": name, "value": "x" }))
        .collect();
    let fields: serde_json::Map<_, _> = owned
        .iter()
        .map(|name| (format!("k:{{\"name\":\"{name}\"}}"), json!({})))
        .collect();
    serde_json::from_value(json!({
        "apiVersion": "apps/v1", "kind": "Deployment",
        "metadata": { "name": "my-subgen", "managedFields": [{
            "manager": "servarr-operator/subgen",
            "fieldsV1": { "f:spec": { "f:template": { "f:spec": { "f:containers": {
                "k:{\"name\":\"subgen\"}": { "f:env": fields }
            } } } } }
        }] },
        "spec": { "selector": {}, "template": { "spec": { "containers": [
            { "name": "subgen", "env": env }
        ] } } }
    }))
    .expect("Deployment")
}

fn env_names(deployment: &Deployment) -> Vec<String> {
    deployment
        .spec
        .iter()
        .filter_map(|spec| spec.template.spec.as_ref())
        .flat_map(|pod| &pod.containers)
        .flat_map(|c| c.env.iter().flatten())
        .map(|var| var.name.clone())
        .collect()
}

#[test]
fn the_drift_check_does_not_see_the_variables_of_the_sync() {
    let subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    let sync = ["JELLYFIN_SERVER", "JELLYFIN_TOKEN"];
    let mut live = owned_deployment(&["TZ", "JELLYFIN_SERVER", "JELLYFIN_TOKEN"], &sync);

    crate::controller::subgen_sync::take_sync_env(&subgen, &mut live);

    assert_eq!(env_names(&live), ["TZ"]);
}

#[test]
fn a_variable_of_another_manager_stays_visible_to_the_drift_check() {
    let subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    let mut live = owned_deployment(&["JELLYFIN_SERVER", "JELLYFIN_TOKEN"], &["JELLYFIN_TOKEN"]);

    crate::controller::subgen_sync::take_sync_env(&subgen, &mut live);

    assert_eq!(env_names(&live), ["JELLYFIN_SERVER"]);
}

proptest::proptest! {
    #[test]
    fn take_sync_env_removes_only_owned_sync_names(
        names in proptest::collection::btree_set("JELLYFIN_(SERVER|TOKEN|URL)|TZ|PUID", 0..5),
        owned in proptest::collection::btree_set("JELLYFIN_(SERVER|TOKEN|URL)|TZ", 0..4),
    ) {
        let subgen = make_test_app("my-subgen", "test", AppType::Subgen);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let owned: Vec<&str> = owned.iter().map(String::as_str).collect();
        let mut live = owned_deployment(&names, &owned);

        crate::controller::subgen_sync::take_sync_env(&subgen, &mut live);

        let expected: Vec<&str> = names
            .iter()
            .copied()
            .filter(|n| {
                !(owned.contains(n) && ["JELLYFIN_SERVER", "JELLYFIN_TOKEN"].contains(n))
            })
            .collect();
        proptest::prop_assert_eq!(env_names(&live), expected);
    }
}

/// How many release patches one call sends for a live Deployment where the sync owns `owned`.
async fn release_patches(subgen: &ServarrApp, owned: &[&str], expected: u64) {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(owned_deployment(owned, owned)))
        .mount(&mock_server)
        .await;
    Mock::given(method("PATCH"))
        .and(wiremock::matchers::query_param(
            "fieldManager",
            "servarr-operator/subgen",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(subgen_deployment(&[])))
        .expect(expected)
        .mount(&mock_server)
        .await;
    let api = Api::<Deployment>::namespaced(client, "test");

    crate::controller::subgen_sync::release_sync_env(&api, subgen)
        .await
        .expect("release");
}

fn subgen_with(sync: serde_json::Value, env: &[&str]) -> ServarrApp {
    let mut subgen = make_test_app("my-subgen", "test", AppType::Subgen);
    subgen.spec.subgen_sync = Some(serde_json::from_value(sync).expect("sync spec"));
    subgen.spec.env = env
        .iter()
        .map(|name| serde_json::from_value(json!({ "name": name, "value": "x" })).expect("env var"))
        .collect();
    subgen
}

#[tokio::test]
async fn the_sync_variables_are_released_only_when_they_must_be() {
    let owned = ["JELLYFIN_TOKEN"];
    let on = json!({ "enabled": true });
    let off = json!({ "enabled": false });
    let elsewhere = json!({ "enabled": true, "namespaceScope": "media" });

    release_patches(&subgen_with(off.clone(), &[]), &owned, 1).await;
    release_patches(&subgen_with(elsewhere, &[]), &owned, 1).await;
    release_patches(&subgen_with(on.clone(), &["JELLYFIN_TOKEN"]), &owned, 1).await;
    release_patches(&subgen_with(on.clone(), &["JELLYFIN_SERVER"]), &owned, 0).await;
    release_patches(&subgen_with(on, &[]), &owned, 0).await;
    release_patches(&subgen_with(off, &[]), &[], 0).await;
}
