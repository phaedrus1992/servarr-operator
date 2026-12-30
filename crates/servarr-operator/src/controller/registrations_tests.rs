use super::*;
use serde_json::json;
use servarr_api::CleanuparrClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn servarr(name: &str, app: &str) -> ServarrApp {
    serde_json::from_value(json!({
        "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
        "metadata": { "name": name, "namespace": "media" },
        "spec": { "app": app }
    }))
    .expect("app")
}

fn records<'a>(client: &'a Client, owner: &'a ServarrApp, ids: &[(&str, &str)]) -> Records<'a> {
    let ids: BTreeMap<String, String> = ids
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Records {
        client,
        owner,
        namespace: "media",
        saved: ids.clone(),
        ids,
    }
}

const KINDS: Kinds = &[(AppType::Sonarr, "sonarr")];

#[tokio::test]
async fn only_a_recorded_registration_of_a_deleted_app_is_removed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/configuration/sonarr"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "instances": [
                { "id": "gone-id", "name": "gone", "url": "http://gone.media.svc:8989/" },
                { "id": "moved-id", "name": "moved", "url": "http://192.168.1.5:8989/" },
            ]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/configuration/sonarr/instances/gone-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let api = CleanuparrClient::new(&server.uri(), "key").expect("client");
    let kube = crate::testutils::build_mock_client(&server.uri()).await;
    let owner = servarr("cleanuparr", "Cleanuparr");
    let mut records = records(
        &kube,
        &owner,
        &[
            ("media.sonarr.gone", "gone-id http://gone.media.svc:8989"),
            ("media.sonarr.moved", "moved-id http://moved.media.svc:8989"),
            ("media.sonarr.live", "live-id http://live.media.svc:8989"),
            ("other.sonarr.far", "far-id http://far.other.svc:8989"),
        ],
    );
    // A live app with no key still exists.
    let existing = [servarr("live", "Sonarr")];

    let failed = remove_deleted(&api, KINDS, &existing, &mut records).await;

    assert!(failed.is_empty(), "{failed:?}");
    let keys: Vec<&str> = records.ids.keys().map(String::as_str).collect();
    assert_eq!(keys, ["media.sonarr.live", "other.sonarr.far"]);
}

#[tokio::test]
async fn a_refused_removal_keeps_the_record_and_is_named() {
    for (status, kept) in [(404, 0), (500, 1)] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "instances": [
                    { "id": "gone-id", "name": "gone", "url": "http://gone.media.svc:8989/" }
                ]})),
            )
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let api = CleanuparrClient::new(&server.uri(), "key").expect("client");
        let kube = crate::testutils::build_mock_client(&server.uri()).await;
        let owner = servarr("cleanuparr", "Cleanuparr");
        let mut records = records(
            &kube,
            &owner,
            &[("media.sonarr.gone", "gone-id http://gone.media.svc:8989")],
        );

        let failed = remove_deleted(&api, KINDS, &[], &mut records).await;

        assert_eq!(records.ids.len(), kept, "{status}");
        assert_eq!(failed.len(), kept, "{status}");
    }
}

#[tokio::test]
async fn only_an_entry_with_the_name_and_address_of_an_app_is_recorded() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/configuration/sonarr"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "instances": [
                { "id": "mine", "name": "sonarr", "url": "http://sonarr.media.svc:8989/" },
                { "id": "theirs", "name": "by-hand", "url": "http://sonarr.media.svc:8989/" },
                { "id": "other", "name": "sonarr", "url": "http://192.168.1.5:8989/" },
            ]})),
        )
        .mount(&server)
        .await;
    let api = CleanuparrClient::new(&server.uri(), "key").expect("client");
    let kube = crate::testutils::build_mock_client(&server.uri()).await;
    let owner = servarr("cleanuparr", "Cleanuparr");
    let mut records = records(&kube, &owner, &[]);
    let app = DiscoveredApp {
        name: "sonarr".into(),
        uid: "u".into(),
        app_type: AppType::Sonarr,
        host: "sonarr.media.svc".into(),
        port: 8989,
        api_key: "k".into(),
        instance: None,
    };

    let failed = record(&api, KINDS, &[app], &mut records).await;

    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(
        records.ids,
        BTreeMap::from([(
            "media.sonarr.sonarr".to_string(),
            "mine http://sonarr.media.svc:8989".to_string()
        )])
    );
}
