//! Check that the running Transmission holds the settings of the CR (#947).
//!
//! The start script of the pod applies `appConfig.transmission.settings` again after the image
//! wrote its own values. A failed re-apply leaves only a line in the pod log, and the daemon
//! starts with the values of the image. `session-get` reports the values in use.

use kube::ResourceExt;
use kube::runtime::events::{EventType, Recorder};
use serde_json::{Map, Value};
use servarr_api::{ApiError, TenantSafeMessage};
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};
use tracing::warn;

use super::{TenantEvent, TransmissionAccess, publish_event};

/// The Event and the condition name this many keys. The message stays short for a long list.
const MAX_NAMED_KEYS: usize = 10;

/// Two values are the same when they are equal, or when both are numbers of equal value.
/// The daemon can report `100` as `100.0`.
fn same_value(wanted: &Value, live: &Value) -> bool {
    match (wanted.as_f64(), live.as_f64()) {
        (Some(w), Some(l)) if wanted.is_number() && live.is_number() => (w - l).abs() < 1e-9,
        _ => wanted == live,
    }
}

/// The keys of `wanted` that the daemon reports with another value, in key order.
///
/// A key that the daemon does not report cannot be checked, so it is not listed.
fn differing_keys(wanted: &Map<String, Value>, live: &Map<String, Value>) -> Vec<String> {
    let mut keys: Vec<String> = wanted
        .iter()
        .filter(|(key, value)| live.get(*key).is_some_and(|l| !same_value(value, l)))
        .map(|(key, _)| key.clone())
        .collect();
    keys.sort();
    keys
}

fn condition(
    wanted: &Map<String, Value>,
    live: Result<Map<String, Value>, ApiError>,
    now: &str,
) -> Condition {
    let kind = condition_types::TRANSMISSION_SETTINGS_APPLIED;
    let live = match live {
        Ok(live) => live,
        Err(e) => {
            warn!(error = %e.log_summary(), "cannot read the Transmission settings");
            return Condition::unknown(
                kind,
                "CheckFailed",
                TenantSafeMessage::new(format!("Cannot read the settings: {}", e.log_summary())),
                now,
            );
        }
    };
    let differing = differing_keys(wanted, &live);
    if differing.is_empty() {
        return Condition::ok(
            kind,
            "SettingsApplied",
            TenantSafeMessage::new("Transmission holds the settings of the ServarrApp"),
            now,
        );
    }
    let named: Vec<&str> = differing
        .iter()
        .take(MAX_NAMED_KEYS)
        .map(String::as_str)
        .collect();
    let more = differing.len().saturating_sub(MAX_NAMED_KEYS);
    let tail = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    Condition::fail(
        kind,
        "SettingsDiffer",
        TenantSafeMessage::new(format!(
            "Transmission runs with other values for: {}{tail}. Read the transmission-auth lines \
             of the pod log, then delete the pod",
            named.join(", ")
        )),
        now,
    )
}

/// `None` when the app is not Transmission, the CR holds no settings, or the operator has no
/// access to the daemon.
pub(super) async fn check(
    app: &ServarrApp,
    access: Option<&Result<TransmissionAccess, String>>,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    now: &str,
) -> Option<Condition> {
    if app.spec.app != AppType::Transmission {
        return None;
    }
    let wanted = servarr_resources::effective_user_settings(app);
    if wanted.is_empty() {
        return None;
    }
    let live = match access? {
        Ok(access) => access.client.session_settings().await,
        Err(cause) => {
            warn!(app = %app.name_any(), %cause, "no access to read the Transmission settings");
            return None;
        }
    };
    let condition = condition(&wanted, live, now);
    if condition.status == "False" {
        publish_event(
            recorder,
            obj_ref,
            TenantEvent {
                type_: EventType::Warning,
                reason: "SettingsNotApplied",
                note: TenantSafeMessage::new(condition.message.clone()),
                action: "SettingsCheck",
            },
        )
        .await;
    }
    Some(condition)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn lists_the_keys_whose_value_differs() {
        let wanted = map(json!({ "speed-limit-down": 100, "download-dir": "/data", "a": true }));
        let live = map(json!({ "speed-limit-down": 900, "download-dir": "/data", "a": false }));

        assert_eq!(differing_keys(&wanted, &live), ["a", "speed-limit-down"]);
    }

    #[test]
    fn a_key_that_the_daemon_does_not_report_is_not_listed() {
        let wanted = map(json!({ "rpc-password": "x" }));

        assert!(differing_keys(&wanted, &map(json!({}))).is_empty());
    }

    #[test]
    fn an_integer_and_an_equal_float_are_the_same_value() {
        let wanted = map(json!({ "ratio-limit": 2, "speed-limit-up": 50 }));
        let live = map(json!({ "ratio-limit": 2.0, "speed-limit-up": 50.5 }));

        assert_eq!(differing_keys(&wanted, &live), ["speed-limit-up"]);
    }

    #[test]
    fn a_string_never_equals_a_number() {
        assert!(!same_value(&json!("2"), &json!(2)));
    }

    #[test]
    fn the_condition_names_the_differing_keys() {
        let wanted = map(json!({ "speed-limit-down": 100 }));
        let live = map(json!({ "speed-limit-down": 900 }));

        let found = condition(&wanted, Ok(live), "now");

        assert_eq!(
            (found.status.as_str(), found.reason.as_str()),
            ("False", "SettingsDiffer")
        );
        assert!(found.message.contains("speed-limit-down"));
        assert!(!found.message.contains("900"));
    }

    #[test]
    fn matching_settings_give_a_true_condition() {
        let wanted = map(json!({ "speed-limit-down": 100 }));

        let found = condition(&wanted, Ok(wanted.clone()), "now");

        assert_eq!(
            (found.status.as_str(), found.reason.as_str()),
            ("True", "SettingsApplied")
        );
    }

    #[test]
    fn an_unreadable_session_gives_an_unknown_condition() {
        let wanted = map(json!({ "speed-limit-down": 100 }));
        let failed = ApiError::ApiResponse {
            status: 500,
            body: String::new(),
        };

        let found = condition(&wanted, Err(failed), "now");

        assert_eq!(found.status, "Unknown");
    }

    #[test]
    fn a_long_list_of_keys_is_cut_and_counted() {
        let wanted: Map<String, Value> = (0..12).map(|n| (format!("k{n:02}"), json!(1))).collect();
        let live: Map<String, Value> = (0..12).map(|n| (format!("k{n:02}"), json!(2))).collect();

        let found = condition(&wanted, Ok(live), "now");

        assert!(found.message.contains("and 2 more"));
        assert!(!found.message.contains("k11"));
    }

    /// Run `check` against a mock daemon that reports `live`.
    async fn check_against(live: Value) -> Option<Condition> {
        use servarr_crds::{AppConfig, TransmissionConfig};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "result": "success", "arguments": live })),
            )
            .mount(&server)
            .await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let mut app = super::super::tests::make_test_app("tr", "test", AppType::Transmission);
        app.spec.app_config = Some(AppConfig::Transmission(TransmissionConfig {
            settings: json!({ "speed-limit-down": 100 }),
            peer_port: None,
            auth: None,
        }));
        let access = Ok(TransmissionAccess {
            client: servarr_api::TransmissionClient::new(&server.uri(), None).expect("client"),
            credentials_incomplete: false,
            credentials_error: None,
        });
        let recorder = super::super::tests::make_recorder(&client);
        let obj_ref = kube::Resource::object_ref(&app, &());
        check(&app, Some(&access), &recorder, &obj_ref, "now").await
    }

    #[tokio::test]
    async fn a_daemon_with_other_values_gives_a_false_condition() {
        let found = check_against(json!({ "speed-limit-down": 900 })).await;

        assert_eq!(found.map(|c| c.status), Some("False".to_string()));
    }

    #[tokio::test]
    async fn a_daemon_with_the_values_gives_a_true_condition() {
        let found = check_against(json!({ "speed-limit-down": 100 })).await;

        assert_eq!(found.map(|c| c.status), Some("True".to_string()));
    }
}
