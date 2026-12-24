use super::*;
use serde_json::{Value, json};
use servarr_crds::ServarrAppSpec;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CONFIG: &str = "/api/v1/namespaces/media/configmaps/jump-restricted-rsync";

fn bastion() -> ServarrApp {
    let spec = ServarrAppSpec {
        app: AppType::SshBastion,
        ..Default::default()
    };
    let mut app = ServarrApp::new("jump", spec);
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-jump".into());
    app
}

fn config_map(owner: &str) -> Value {
    json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{
        "name":"jump-restricted-rsync","ownerReferences":[{
            "apiVersion":"servarr.dev/v1alpha1","kind":"ServarrApp","name":"jump","uid":owner}]}})
}

/// Runs the cleanup and returns the methods that it sent.
async fn run(owner: &str, delete: u16) -> Vec<String> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(CONFIG))
        .respond_with(ResponseTemplate::new(200).set_body_json(config_map(owner)))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(CONFIG))
        .respond_with(ResponseTemplate::new(delete).set_body_json(json!({
            "kind":"Status","apiVersion":"v1","status":"Failure","reason":"x","code":delete})))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    delete_wrapper_config(&client, &bastion(), "media").await;
    let requests = server.received_requests().await.expect("requests");
    requests.iter().map(|r| r.method.to_string()).collect()
}

#[tokio::test]
async fn a_config_map_of_another_owner_stays() {
    assert_eq!(run("uid-other", 200).await, ["GET"]);
}

#[tokio::test]
async fn a_forbidden_delete_returns_to_the_caller() {
    // With a subscriber the warning is built, so a bad field in it shows up here.
    let subscriber = tracing_subscriber::fmt().with_test_writer().finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    assert_eq!(run("uid-jump", 403).await, ["GET", "DELETE"]);
}
