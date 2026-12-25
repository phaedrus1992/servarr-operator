use super::*;

#[tokio::test]
async fn sync_maintainerr_no_plex_token_secret_skips_plex() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let m_server = MockServer::start().await;

    let maintainerr = maintainerr_app_with_plex_sync(None);
    mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
    mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
    mount_maintainerr_list_mocks(&m_server).await;

    // No plex-token-secret mock mounted, and no Plex endpoints mounted on
    // m_server: reading the secret and calling Plex endpoints must never be
    // attempted when plex_token_secret is None.
    let result =
        sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
    assert!(result.is_ok(), "expected Ok, got {result:?}");
}

#[tokio::test]
async fn sync_maintainerr_missing_plex_token_key_skips_plex_without_failure() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let m_server = MockServer::start().await;

    let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
    mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
    // Secret exists but lacks the plex-token key.
    mount_secret_mock(&mock_server, "test", "plex-token-secret", json!({})).await;
    mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
    mount_maintainerr_list_mocks(&m_server).await;

    // A missing key is logged and treated as "Plex not configured", not a
    // sync failure — matches the read_secret_key contract used everywhere else.
    let skipped = sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri()))
        .await
        .expect("a missing key is not a failure");
    assert_eq!(
        skipped,
        ["Plex (the Secret plex-token-secret has no plex-token key)"]
    );
}

#[tokio::test]
async fn sync_maintainerr_empty_plex_token_fails_the_sync() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let m_server = MockServer::start().await;

    let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
    mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
    let data = json!({ "plex-token": "" });
    mount_secret_mock(&mock_server, "test", "plex-token-secret", data).await;
    let apps = json!([plex_app_json("my-plex")]);
    mount_servarrapps_list(&mock_server, apps).await;
    mount_maintainerr_list_mocks(&m_server).await;

    let message = sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri()))
        .await
        .expect_err("an empty token is a failed sync")
        .to_string();

    assert!(message.contains("plex token:"), "{message}");
}

#[tokio::test]
async fn sync_maintainerr_plex_token_secret_api_error_counts_as_failure() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let m_server = MockServer::start().await;

    let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
    mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
    // Secret read fails with a non-404 K8s API error (e.g. RBAC denial).
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/test/secrets/plex-token-secret"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "apiVersion": "v1",
            "kind": "Status",
            "metadata": {},
            "status": "Failure",
            "message": "secrets \"plex-token-secret\" is forbidden",
            "reason": "Forbidden",
            "code": 403
        })))
        .mount(&mock_server)
        .await;
    mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
    mount_maintainerr_list_mocks(&m_server).await;

    // A non-404 Kubernetes API error (permission denied, transient failure) is an
    // infrastructure problem, not an intentional skip — it must count as a sync
    // failure so the controller retries with backoff (#253).
    let result =
        sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
    let message = result.expect_err("a refused read").to_string();
    assert!(message.contains("plex token:"), "{message}");
}

#[tokio::test]
async fn sync_maintainerr_set_plex_token_failure_counts_as_sync_failure() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let m_server = MockServer::start().await;

    let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
    mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
    mount_secret_mock(
        &mock_server,
        "test",
        "plex-token-secret",
        json!({ "plex-token": "bXktcGxleC10b2tlbg==" }),
    )
    .await;
    mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
    mount_maintainerr_list_mocks(&m_server).await;

    Mock::given(method("POST"))
        .and(path("/api/settings/plex/token"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&m_server)
        .await;

    let result =
        sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
    let message = result.expect_err("a failed Plex token call").to_string();
    assert!(message.contains("plex my-plex token"), "{message}");
}

#[tokio::test]
async fn sync_maintainerr_binary_plex_token_fails_the_sync() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let m_server = MockServer::start().await;

    let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
    mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
    let data = json!({ "plex-token": "//8=" });
    mount_secret_mock(&mock_server, "test", "plex-token-secret", data).await;
    let apps = json!([plex_app_json("my-plex")]);
    mount_servarrapps_list(&mock_server, apps).await;
    mount_maintainerr_list_mocks(&m_server).await;

    let message = sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri()))
        .await
        .expect_err("a binary token is a failed sync")
        .to_string();

    assert!(message.contains("plex token:"), "{message}");
}

#[tokio::test]
async fn sync_maintainerr_names_a_missing_secret_and_a_missing_plex() {
    for (mount_token, note) in [
        (false, "Plex (the Secret plex-token-secret is not found)"),
        (true, "Plex (the namespace has no Plex app)"),
    ] {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let m_server = MockServer::start().await;
        let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
        mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
        if mount_token {
            let data = json!({ "plex-token": "bXktcGxleC10b2tlbg==" });
            mount_secret_mock(&mock_server, "test", "plex-token-secret", data).await;
        } else {
            Mock::given(method("GET"))
                .and(path("/api/v1/namespaces/test/secrets/plex-token-secret"))
                .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                    "apiVersion": "v1", "kind": "Status", "metadata": {}, "status": "Failure",
                    "message": "not found", "reason": "NotFound", "code": 404
                })))
                .mount(&mock_server)
                .await;
        }
        mount_servarrapps_list(&mock_server, json!([])).await;
        mount_maintainerr_list_mocks(&m_server).await;

        let skipped =
            sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri()))
                .await
                .expect("neither is a failure");

        assert_eq!(skipped, [note]);
    }
}

#[tokio::test]
async fn a_maintainerr_list_failure_keeps_the_notes() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;
    let m_server = MockServer::start().await;
    let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
    mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
    mount_secret_mock(&mock_server, "test", "plex-token-secret", json!({})).await;
    mount_servarrapps_list(&mock_server, json!([])).await;
    // No list endpoint answers on `m_server`.

    let message = sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri()))
        .await
        .expect_err("the list fails")
        .to_string();

    assert!(message.contains("list_sonarr failed"), "{message}");
    assert!(message.contains("Skipped: Plex ("), "{message}");
}
