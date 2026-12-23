use super::*;

#[tokio::test]
async fn adopt_existing_skips_an_app_with_no_uid() {
    let server = MockServer::start().await;
    mount_configmap_not_found(&server).await;
    mount_status(&server, json!([])).await;

    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let houndarr = houndarr_client(&server).await;
    let mut no_uid = discovered("sonarr-1", AppType::Sonarr);
    no_uid.uid = String::new();

    let error = adopt_existing(&client, &app(false, None), &houndarr, &[no_uid])
        .await
        .expect_err("an app with no uid is a reported failure");
    assert!(error.to_string().contains("no metadata.uid"), "{error}");

    let requests = server.received_requests().await.expect("requests");
    assert!(
        !requests
            .iter()
            .any(|r| r.url.path() == "/settings/instances"),
        "an app with no uid must not be registered"
    );
}
