use proptest::prelude::*;
use serde_json::{Value, json};
use servarr_crds::{AppType, ServarrAppSpec};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

fn roundtrip(map: &RegistrationMap) -> RegistrationMap {
    let text = serde_json::to_string_pretty(map).expect("write");
    serde_json::from_str(&text).expect("read")
}

proptest! {
    #[test]
    fn a_map_reads_back_as_it_was_written(
        entries in proptest::collection::btree_map("\\PC{0,12}", any::<i64>(), 0..6),
        urls in proptest::collection::btree_map("\\PC{0,12}", "\\PC{0,20}", 0..4),
        pending in proptest::collection::btree_set("\\PC{0,12}", 0..4),
        refused in proptest::collection::btree_set("\\PC{0,12}", 0..4),
        orphaned in proptest::collection::btree_map(any::<i64>(), "[a-z]{0,8}", 0..4),
    ) {
        let map = RegistrationMap { entries, urls, pending, refused, orphaned };

        prop_assert_eq!(roundtrip(&map), map);
    }
}

#[tokio::test]
async fn a_written_map_with_an_orphan_reads_back_from_the_cluster() {
    let server = MockServer::start().await;
    let mut app = ServarrApp::new(
        "houndarr",
        ServarrAppSpec {
            app: AppType::Houndarr,
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-houndarr".into());
    let map = RegistrationMap {
        entries: BTreeMap::from([("uid-sonarr-1".to_owned(), 43)]),
        orphaned: BTreeMap::from([(42, "sonarr".to_owned())]),
        ..Default::default()
    };
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": map_name(&app)}
        })))
        .mount(&server)
        .await;
    let client = crate::testutils::build_mock_client(&server.uri()).await;
    write_map(&client, &app, &map).await.expect("write");
    let written: Value = server.received_requests().await.expect("requests")[0]
        .body_json()
        .expect("body");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "ConfigMapList", "metadata": {}, "items": [written]
        })))
        .mount(&server)
        .await;

    let read = read_map(&client, &app).await.expect("read");

    assert_eq!(read, map);
}
