use super::*;
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client(server: &MockServer) -> CleanuparrClient {
    CleanuparrClient::new(&server.uri(), "k").expect("client")
}

#[tokio::test]
async fn each_section_uses_its_own_route_and_the_api_key() {
    let cases = [
        (
            ConfigSection::QueueCleaner,
            "/api/configuration/queue_cleaner",
        ),
        (
            ConfigSection::DownloadCleaner,
            "/api/configuration/download_cleaner",
        ),
        (
            ConfigSection::MalwareBlocker,
            "/api/configuration/malware_blocker",
        ),
    ];
    for (section, route) in cases {
        let server = MockServer::start().await;
        let doc = json!({"enabled": true, "unknownField": {"keep": [1, 2]}});
        Mock::given(method("GET"))
            .and(path(route))
            .and(header("X-Api-Key", "k"))
            .respond_with(ResponseTemplate::new(200).set_body_json(doc.clone()))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(route))
            .and(header("X-Api-Key", "k"))
            .and(body_json(doc.clone()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"message": "ok"})))
            .expect(1)
            .mount(&server)
            .await;
        let api = client(&server);
        let read = api.read_section(section).await.expect("read");
        assert_eq!(read, doc);
        api.write_section(section, &read).await.expect("write");
    }
}

#[tokio::test]
async fn a_rejected_write_is_an_error_without_the_body() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/api/configuration/queue_cleaner"))
        .respond_with(ResponseTemplate::new(400).set_body_string("bad cron"))
        .mount(&server)
        .await;
    let err = client(&server)
        .write_section(ConfigSection::QueueCleaner, &json!({}))
        .await
        .expect_err("400");
    assert!(matches!(err, ApiError::ApiResponse { status: 400, .. }));
    assert!(!err.log_summary().contains("bad cron"));
}

#[tokio::test]
async fn a_read_that_is_not_json_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/configuration/malware_blocker"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    assert!(
        client(&server)
            .read_section(ConfigSection::MalwareBlocker)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn orphaned_files_are_written_to_the_client_route() {
    let server = MockServer::start().await;
    let id = "0b5c1b0e-2f0a-4c1c-9a36-3f3b0a3f6a11";
    let doc = json!({"enabled": true, "scanDirectories": ["/downloads"], "orphanedDirectory": "/q",
        "excludePatterns": [], "minFileAgeHours": 24, "purgeAfterHours": null});
    Mock::given(method("PUT"))
        .and(path(format!("/api/orphaned-files-config/{id}")))
        .and(body_json(doc.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(doc.clone()))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .write_orphaned_files(id, &doc)
        .await
        .expect("write");
}

#[tokio::test]
async fn a_client_id_with_a_path_part_is_refused_before_any_request() {
    let server = MockServer::start().await;
    let api = client(&server);
    for id in ["", "../x", "a/b", "a%2fb", "id with space", &"a".repeat(65)] {
        assert!(
            api.write_orphaned_files(id, &json!({})).await.is_err(),
            "{id:?}"
        );
    }
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn a_client_id_of_64_characters_is_the_longest_that_is_accepted() {
    let server = MockServer::start().await;
    let longest = "a".repeat(64);
    Mock::given(method("PUT"))
        .and(path(format!("/api/orphaned-files-config/{longest}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .write_orphaned_files(&longest, &json!({}))
        .await
        .expect("64 characters");
    assert!(
        client(&server)
            .write_orphaned_files(&"a".repeat(65), &json!({}))
            .await
            .is_err()
    );
}

const ID: &str = "0b5c1b0e-2f0a-4c1c-9a36-3f3b0a3f6a11";

#[tokio::test]
async fn queue_rules_use_the_stall_and_slow_routes() {
    for (kind, route) in [(RuleKind::Stall, "stall"), (RuleKind::Slow, "slow")] {
        let server = MockServer::start().await;
        let doc = json!({"name": "r"});
        let base = format!("/api/queue-rules/{route}");
        Mock::given(method("GET"))
            .and(path(base.clone()))
            .and(header("X-Api-Key", "k"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([doc.clone()])))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(base.clone()))
            .and(body_json(doc.clone()))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(format!("{base}/{ID}")))
            .and(body_json(doc.clone()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        let api = client(&server);
        assert_eq!(
            api.read_queue_rules(kind).await.expect("read"),
            json!([doc.clone()])
        );
        api.create_queue_rule(kind, &doc).await.expect("create");
        api.update_queue_rule(kind, ID, &doc).await.expect("update");
    }
}

#[tokio::test]
async fn seeding_rules_use_the_client_and_rule_routes() {
    let server = MockServer::start().await;
    let doc = json!({"name": "tv"});
    Mock::given(method("GET"))
        .and(path(format!("/api/seeding-rules/{ID}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/api/seeding-rules/{ID}")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/seeding-rules/abc-123"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let api = client(&server);
    assert_eq!(api.read_seeding_rules(ID).await.expect("read"), json!([]));
    api.create_seeding_rule(ID, &doc).await.expect("create");
    api.update_seeding_rule("abc-123", &doc)
        .await
        .expect("update");
}

#[tokio::test]
async fn dead_torrent_unlinked_and_arr_config_use_their_routes() {
    let server = MockServer::start().await;
    for (verb, route) in [
        ("PUT", format!("/api/dead-torrent-config/{ID}")),
        ("PUT", format!("/api/unlinked-config/{ID}")),
        ("PUT", "/api/configuration/sonarr".to_string()),
    ] {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/api/configuration/sonarr"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"failedImportMaxStrikes": -1})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let api = client(&server);
    api.write_dead_torrent(ID, &json!({})).await.expect("dead");
    api.write_unlinked(ID, &json!({})).await.expect("unlinked");
    api.write_arr_config("sonarr", &json!({"failedImportMaxStrikes": 12}))
        .await
        .expect("arr write");
    assert_eq!(
        api.read_arr_config("sonarr").await.expect("arr read")["failedImportMaxStrikes"],
        -1
    );
}

#[tokio::test]
async fn bad_ids_and_kinds_are_refused_before_any_request() {
    let server = MockServer::start().await;
    let api = client(&server);
    for bad in ["", "../x", "a/b", "a%2fb", "id with space"] {
        assert!(api.read_seeding_rules(bad).await.is_err(), "{bad:?}");
        assert!(
            api.create_seeding_rule(bad, &json!({})).await.is_err(),
            "{bad:?}"
        );
        assert!(
            api.update_seeding_rule(bad, &json!({})).await.is_err(),
            "{bad:?}"
        );
        assert!(
            api.update_queue_rule(RuleKind::Stall, bad, &json!({}))
                .await
                .is_err(),
            "{bad:?}"
        );
        assert!(
            api.write_dead_torrent(bad, &json!({})).await.is_err(),
            "{bad:?}"
        );
        assert!(
            api.write_unlinked(bad, &json!({})).await.is_err(),
            "{bad:?}"
        );
    }
    assert!(api.read_arr_config("plex").await.is_err());
    assert!(api.write_arr_config("../x", &json!({})).await.is_err());
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

proptest::proptest! {
    #[test]
    fn a_url_id_holds_only_hex_digits_and_hyphens(id in "[0-9a-fA-F/.g-]{0,70}|.{0,8}") {
        let plain = !id.is_empty()
            && id.len() <= 64
            && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');

        proptest::prop_assert_eq!(super::check_id(&id).is_ok(), plain);
    }
}
