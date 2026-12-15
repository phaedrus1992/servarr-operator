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
/// Integers compare exactly, because an `f64` cannot tell two large integers apart.
/// The daemon can report `100` as `100.0`.
fn same_value(wanted: &Value, live: &Value) -> bool {
    match (wanted, live) {
        (Value::Number(w), Value::Number(l)) => {
            if let (Some(a), Some(b)) = (w.as_i64(), l.as_i64()) {
                return a == b;
            }
            if let (Some(a), Some(b)) = (w.as_u64(), l.as_u64()) {
                return a == b;
            }
            matches!((w.as_f64(), l.as_f64()), (Some(a), Some(b)) if (a - b).abs() < 1e-9)
        }
        _ => wanted == live,
    }
}

/// The keys of `wanted` that the daemon reports with another value, and the keys that it does
/// not report. Both lists are in key order.
#[derive(Debug, Default, PartialEq, Eq)]
struct Comparison {
    differing: Vec<String>,
    /// A key that `session-get` does not return, such as `rpc-password`. It cannot be checked.
    unverified: Vec<String>,
}

fn compare(wanted: &Map<String, Value>, live: &Map<String, Value>) -> Comparison {
    let mut result = Comparison::default();
    for (key, value) in wanted {
        match live.get(key) {
            Some(l) if same_value(value, l) => {}
            Some(_) => result.differing.push(key.clone()),
            None => result.unverified.push(key.clone()),
        }
    }
    result.differing.sort();
    result.unverified.sort();
    result
}

/// The keys as one text. The Events API refuses a note of more than 1024 characters, so a
/// long list is cut and counted.
fn named_keys(keys: &[String]) -> String {
    let named = keys
        .iter()
        .take(MAX_NAMED_KEYS)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    match keys.len().saturating_sub(MAX_NAMED_KEYS) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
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
    let found = compare(wanted, &live);
    if !found.differing.is_empty() {
        return Condition::fail(
            kind,
            "SettingsDiffer",
            TenantSafeMessage::new(format!(
                "Transmission runs with other values for: {}. Read the transmission-auth lines \
                 of the pod log, then delete the pod",
                named_keys(&found.differing)
            )),
            now,
        );
    }
    let message = if found.unverified.is_empty() {
        "Transmission holds the settings of the ServarrApp".to_string()
    } else {
        format!(
            "Transmission holds the settings that it reports. It does not report: {}",
            named_keys(&found.unverified)
        )
    };
    Condition::ok(
        kind,
        "SettingsApplied",
        TenantSafeMessage::new(message),
        now,
    )
}

/// `None` when the app is not Transmission, the CR holds no settings, or the health check is
/// off, so that the operator has no access to the daemon.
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
            return Some(Condition::unknown(
                condition_types::TRANSMISSION_SETTINGS_APPLIED,
                "NoAccess",
                TenantSafeMessage::new(
                    "The operator has no access to read the settings of the daemon",
                ),
                now,
            ));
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

        assert_eq!(compare(&wanted, &live).differing, ["a", "speed-limit-down"]);
    }

    #[test]
    fn a_key_that_the_daemon_does_not_report_is_unverified() {
        let wanted = map(json!({ "rpc-password": "x" }));

        let found = compare(&wanted, &map(json!({})));

        assert!(found.differing.is_empty());
        assert_eq!(found.unverified, ["rpc-password"]);
    }

    #[test]
    fn the_message_of_a_true_condition_names_the_unverified_keys() {
        let wanted = map(json!({ "rpc-password": "x", "speed-limit-down": 100 }));
        let live = map(json!({ "speed-limit-down": 100 }));

        let found = condition(&wanted, Ok(live), "now");

        assert_eq!(found.status, "True");
        assert!(found.message.contains("rpc-password"));
        assert!(!found.message.contains("speed-limit-down"));
    }

    #[test]
    fn an_integer_and_an_equal_float_are_the_same_value() {
        let wanted = map(json!({ "ratio-limit": 2, "speed-limit-up": 50 }));
        let live = map(json!({ "ratio-limit": 2.0, "speed-limit-up": 50.5 }));

        assert_eq!(compare(&wanted, &live).differing, ["speed-limit-up"]);
    }

    #[test]
    fn two_large_integers_are_different_values() {
        let near = json!(9_007_199_254_740_993_i64);
        let other = json!(9_007_199_254_740_992_i64);

        assert!(!same_value(&near, &other));
        assert!(same_value(&near, &near));
    }

    #[test]
    fn two_unsigned_integers_above_the_signed_range_compare_exactly() {
        let top = json!(u64::MAX);

        assert!(same_value(&top, &json!(u64::MAX)));
        assert!(!same_value(&top, &json!(u64::MAX - 1)));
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
    async fn check_against(live: Value) -> (Option<Condition>, usize) {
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
        let found = check(&app, Some(&access), &recorder, &obj_ref, "now").await;
        let received = server.received_requests().await.unwrap_or_default();
        let events = received
            .iter()
            .filter(|r| r.url.path() == "/apis/events.k8s.io/v1/namespaces/test/events")
            .count();
        (found, events)
    }

    #[tokio::test]
    async fn a_daemon_with_other_values_gives_a_false_condition() {
        let (found, events) = check_against(json!({ "speed-limit-down": 900 })).await;

        assert_eq!(found.map(|c| c.status), Some("False".to_string()));
        assert_eq!(events, 1);
    }

    #[tokio::test]
    async fn a_daemon_with_the_values_gives_a_true_condition() {
        let (found, events) = check_against(json!({ "speed-limit-down": 100 })).await;

        assert_eq!(found.map(|c| c.status), Some("True".to_string()));
        assert_eq!(events, 0);
    }

    #[tokio::test]
    async fn a_daemon_that_the_operator_cannot_reach_gives_an_unknown_condition() {
        let server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&server.uri()).await;
        let mut app = super::super::tests::make_test_app("tr", "test", AppType::Transmission);
        app.spec.app_config = Some(servarr_crds::AppConfig::Transmission(
            servarr_crds::TransmissionConfig {
                settings: json!({ "speed-limit-down": 100 }),
                peer_port: None,
                auth: None,
            },
        ));
        let recorder = super::super::tests::make_recorder(&client);
        let obj_ref = kube::Resource::object_ref(&app, &());
        let denied = Err("secret read denied".to_string());

        let found = check(&app, Some(&denied), &recorder, &obj_ref, "now").await;

        assert_eq!(
            found.map(|c| (c.status, c.reason)),
            Some(("Unknown".to_string(), "NoAccess".to_string()))
        );
    }

    mod properties {
        use proptest::prelude::*;

        use super::*;

        fn arb_value() -> impl Strategy<Value = Value> {
            prop_oneof![
                any::<i64>().prop_map(|n| json!(n)),
                any::<bool>().prop_map(|b| json!(b)),
                "[a-z]{0,6}".prop_map(|text| json!(text)),
            ]
        }

        fn arb_map() -> impl Strategy<Value = Map<String, Value>> {
            prop::collection::btree_map("[a-z-]{1,8}", arb_value(), 0..6)
                .prop_map(|entries| entries.into_iter().collect())
        }

        proptest! {
            #[test]
            fn same_value_is_reflexive_and_symmetric(a in arb_value(), b in arb_value()) {
                prop_assert!(same_value(&a, &a));
                prop_assert_eq!(same_value(&a, &b), same_value(&b, &a));
            }

            #[test]
            fn two_integers_are_the_same_value_only_when_equal(a in any::<i64>(), b in any::<i64>()) {
                prop_assert_eq!(same_value(&json!(a), &json!(b)), a == b);
            }

            #[test]
            fn compare_splits_the_keys_of_wanted(wanted in arb_map(), live in arb_map()) {
                let found = compare(&wanted, &live);
                for key in found.differing.iter().chain(&found.unverified) {
                    prop_assert!(wanted.contains_key(key));
                }
                prop_assert!(found.differing.windows(2).all(|pair| pair[0] < pair[1]));
                prop_assert!(found.unverified.windows(2).all(|pair| pair[0] < pair[1]));
                prop_assert!(found.differing.iter().all(|k| !found.unverified.contains(k)));
                prop_assert!(found.unverified.iter().all(|k| !live.contains_key(k)));
            }

            #[test]
            fn the_same_map_has_no_difference(wanted in arb_map()) {
                prop_assert_eq!(compare(&wanted, &wanted), Comparison::default());
            }

            #[test]
            fn an_empty_live_map_leaves_every_key_unverified(wanted in arb_map()) {
                let found = compare(&wanted, &Map::new());
                prop_assert!(found.differing.is_empty());
                prop_assert_eq!(found.unverified.len(), wanted.len());
            }
        }
    }
}
