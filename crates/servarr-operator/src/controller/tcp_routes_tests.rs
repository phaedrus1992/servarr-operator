use super::*;
use serde_json::{Value, json};
use servarr_crds::ServarrAppSpec;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ROUTES: &str = "/apis/gateway.networking.k8s.io/v1alpha2/namespaces/media/tcproutes";

fn file_server() -> ServarrApp {
    let spec = ServarrAppSpec {
        app: AppType::FileServer,
        ..Default::default()
    };
    let mut app = ServarrApp::new("files", spec);
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-files".into());
    app
}

fn status(code: u16) -> Value {
    json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"x","code":code})
}

fn route(name: &str, owner: &str) -> Value {
    json!({"apiVersion":"gateway.networking.k8s.io/v1alpha2","kind":"TCPRoute",
           "metadata":{"name":name,"ownerReferences":[{
               "apiVersion":"servarr.dev/v1alpha1","kind":"ServarrApp","name":"files","uid":owner}]}})
}

/// Removes the routes of an app with no gateway. Returns the requests and the failures.
async fn run(sftp: (u16, Value), delete: u16) -> (Vec<String>, Vec<String>) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ROUTES}/files-sftp")))
        .respond_with(ResponseTemplate::new(sftp.0).set_body_json(sftp.1))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROUTES}/files")))
        .respond_with(ResponseTemplate::new(404).set_body_json(status(404)))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(delete).set_body_json(status(delete)))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let failed = delete_unwanted(&client, &file_server(), "media").await;
    let requests = server.received_requests().await.expect("requests");
    let sent = requests
        .iter()
        .map(|r| {
            let name = r.url.path().rsplit('/').next().unwrap_or_default();
            format!("{} {name}", r.method)
        })
        .collect();
    (sent, failed)
}

#[tokio::test]
async fn an_owned_route_that_the_spec_dropped_is_deleted() {
    let (sent, failed) = run((200, route("files-sftp", "uid-files")), 200).await;
    assert_eq!(sent, ["GET files-sftp", "DELETE files-sftp", "GET files"]);
    assert!(failed.is_empty());
}

#[tokio::test]
async fn a_route_of_another_owner_stays() {
    let (sent, failed) = run((200, route("files-sftp", "uid-other")), 200).await;
    assert_eq!(sent, ["GET files-sftp", "GET files"]);
    assert!(failed.is_empty());
}

#[tokio::test]
async fn a_forbidden_delete_is_reported_and_the_next_route_is_checked() {
    let (sent, failed) = run((200, route("files-sftp", "uid-files")), 403).await;
    assert_eq!(sent, ["GET files-sftp", "DELETE files-sftp", "GET files"]);
    assert_eq!(failed, ["files-sftp"]);
}

#[tokio::test]
async fn a_refused_apply_names_the_route() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(422).set_body_json(status(422)))
        .expect(1)
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let mut app = file_server();
    app.spec.gateway = Some(servarr_crds::GatewaySpec {
        enabled: Some(true),
        route_type: Some(servarr_crds::RouteType::Tcp),
        parent_refs: vec![Default::default()],
        ..Default::default()
    });
    let params = PatchParams::apply("test").force();

    let error = apply(&client, &app, "media", &params)
        .await
        .expect_err("the apply is refused");

    let summary = error.public_summary();
    assert!(
        summary.starts_with("cannot apply TCPRoute files: "),
        "{summary}"
    );
}
