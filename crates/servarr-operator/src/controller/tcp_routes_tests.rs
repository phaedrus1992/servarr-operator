use super::*;
use serde_json::{Value, json};
use servarr_crds::ServarrAppSpec;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SFTP_ROUTE: &str =
    "/apis/gateway.networking.k8s.io/v1alpha2/namespaces/media/tcproutes/files-sftp";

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

fn route() -> Value {
    json!({"apiVersion":"gateway.networking.k8s.io/v1alpha2","kind":"TCPRoute",
           "metadata":{"name":"files-sftp"}})
}

/// Applies the routes of an app with no gateway, and returns the methods that it sent.
async fn sent(get: (u16, Value), delete: u16) -> Vec<String> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SFTP_ROUTE))
        .respond_with(ResponseTemplate::new(get.0).set_body_json(get.1))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(SFTP_ROUTE))
        .respond_with(ResponseTemplate::new(delete).set_body_json(status(delete)))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    let has_route = apply(&client, &file_server(), "media", &PatchParams::default()).await;
    assert!(!has_route.expect("a failed delete must not stop the reconcile"));
    let requests = server.received_requests().await.expect("requests");
    requests.iter().map(|r| r.method.to_string()).collect()
}

#[tokio::test]
async fn an_sftp_route_that_the_spec_dropped_is_deleted() {
    assert_eq!(sent((200, route()), 200).await, ["GET", "DELETE"]);
}

#[tokio::test]
async fn an_absent_sftp_route_needs_no_delete() {
    assert_eq!(sent((404, status(404)), 200).await, ["GET"]);
}

#[tokio::test]
async fn a_forbidden_delete_does_not_stop_the_reconcile() {
    assert_eq!(sent((200, route()), 403).await, ["GET", "DELETE"]);
}
