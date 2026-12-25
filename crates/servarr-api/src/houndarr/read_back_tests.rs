//! Tests of the read-back that follows a sent write.

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::tests::{edit_form_html, mount_successful_login};
use super::*;

#[tokio::test]
async fn an_instance_that_is_gone_after_the_update_fails_it() {
    let empty = serde_json::json!({ "instances": [] });
    let read_back = ResponseTemplate::new(200).set_body_json(empty);
    let message = mode_update_with_read_back(read_back).await.to_string();
    assert!(
        message.contains("did not apply the search-mode update"),
        "{message}"
    );
    assert!(message.contains("instance 7 is gone"), "{message}");
}

/// Send a mode update whose `/api/status` read-back gets `read_back`.
async fn mode_update_with_read_back(read_back: ResponseTemplate) -> ApiError {
    let server = MockServer::start().await;
    mount_successful_login(&server).await;
    Mock::given(method("GET"))
        .and(path("/settings/instances/7/edit"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(edit_form_html(7, false, false, false)),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/settings/instances/7"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(read_back)
        .mount(&server)
        .await;
    let client = HoundarrClient::new(&server.uri(), "admin", "hunter2")
        .await
        .expect("login");
    let desired = SearchModeFlags {
        missing: true,
        cutoff: false,
        upgrade: false,
    };
    client
        .update_instance_search_modes(7, desired)
        .await
        .expect_err("the read-back fails")
}

#[tokio::test]
async fn a_failed_mode_read_back_says_that_the_update_was_sent() {
    for (read_back, cause) in [
        (
            ResponseTemplate::new(500).set_body_string("secret-body"),
            "status: 500",
        ),
        (
            ResponseTemplate::new(303).insert_header("Location", "/login"),
            "session expired",
        ),
    ] {
        let summary = mode_update_with_read_back(read_back).await.log_summary();
        assert!(
            summary.starts_with("the search-mode read-back failed after the update was sent: "),
            "{summary}"
        );
        assert!(summary.contains(cause), "{summary}");
        assert!(!summary.contains("secret-body"), "{summary}");
    }
}

#[test]
fn a_log_summary_keeps_the_detail_of_other_transport_errors_out() {
    let error = ApiError::Transport {
        kind: "cannot decode the response",
        detail: "invalid type: string \"secret\"".to_string(),
    };
    assert_eq!(error.log_summary(), "cannot decode the response");
}
