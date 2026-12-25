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
