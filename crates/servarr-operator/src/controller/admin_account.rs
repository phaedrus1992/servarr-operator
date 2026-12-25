//! The record that the admin account of an app logged in at least once (#973).

use kube::runtime::events::EventType;
use servarr_api::TenantSafeMessage;
use servarr_crds::{Condition, ServarrApp, condition_types};

use super::TenantEvent;

/// The `AdminAccountVerified` condition, once a bootstrap has passed.
///
/// `BootstrapReady` turns `False` on any later login failure. The first-run NetworkPolicy
/// must not return then, so this condition stays for the life of the object.
pub(super) fn verified_condition(
    app: &ServarrApp,
    bootstraps: [&Option<Condition>; 2],
    now: &str,
) -> Option<Condition> {
    let passed_now = bootstraps.into_iter().flatten().any(|c| c.status == "True");
    (passed_now || app.admin_account_verified()).then(|| {
        Condition::ok(
            condition_types::ADMIN_ACCOUNT_VERIFIED,
            "LoginSeen",
            TenantSafeMessage::new("The admin account logged in at least once"),
            now,
        )
    })
}

/// The Warning Event for a pending first-run bootstrap whose routes stay open (#1000).
/// `None` when nothing is pending or the NetworkPolicy restricts the routes.
pub(super) fn open_first_run_warning(
    app: &ServarrApp,
    policy_enabled: bool,
    operator_namespace: Option<&str>,
) -> Option<TenantEvent> {
    if !app.bootstrap_pending() {
        return None;
    }
    let why = match (policy_enabled, operator_namespace) {
        (false, _) => "the NetworkPolicy of the app is off",
        (true, None) => "the operator does not know its namespace (OPERATOR_NAMESPACE)",
        (true, Some(_)) => return None,
    };
    Some(TenantEvent {
        type_: EventType::Warning,
        reason: "FirstRunRoutesOpen",
        note: TenantSafeMessage::new(format!(
            "The operator has not verified a login yet, and the first-run routes are not \
             restricted, because {why}. If no account exists, any pod that can reach the \
             Service can make one."
        )),
        action: "Bootstrap",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bootstrap(passed: bool) -> Option<Condition> {
        let kind = condition_types::BOOTSTRAP_READY;
        Some(if passed {
            Condition::ok(kind, "LoginVerified", TenantSafeMessage::new("ok"), "t")
        } else {
            Condition::fail(kind, "Unreachable", TenantSafeMessage::new("no"), "t")
        })
    }

    #[test]
    fn open_first_run_routes_are_reported() {
        let mut app = ServarrApp::new("houndarr", Default::default());
        app.spec.app = servarr_crds::AppType::Houndarr;
        assert!(open_first_run_warning(&app, false, None).is_none());

        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "admin".into(),
        });
        let mut verified = app.clone();
        let mut status = servarr_crds::ServarrAppStatus::default();
        status.set_condition(Condition::ok(
            condition_types::ADMIN_ACCOUNT_VERIFIED,
            "LoginSeen",
            TenantSafeMessage::new("ok"),
            "t",
        ));
        verified.status = Some(status);
        assert!(open_first_run_warning(&verified, false, None).is_none());

        for (enabled, namespace, why) in [
            (false, Some("ops"), Some("is off")),
            (false, None, Some("is off")),
            (true, None, Some("OPERATOR_NAMESPACE")),
            (true, Some("ops"), None),
        ] {
            let event = open_first_run_warning(&app, enabled, namespace);
            match (event, why) {
                (Some(event), Some(why)) => {
                    assert_eq!(event.reason, "FirstRunRoutesOpen");
                    assert!(matches!(event.type_, EventType::Warning));
                    assert!(event.note.to_string().contains(why));
                }
                (event, why) => assert!(event.is_none() && why.is_none()),
            }
        }
    }

    #[test]
    fn the_record_starts_with_a_passed_bootstrap_and_stays() {
        let mut app = ServarrApp::new("houndarr", Default::default());
        assert!(verified_condition(&app, [&None, &bootstrap(false)], "t").is_none());

        let first = verified_condition(&app, [&None, &bootstrap(true)], "t").expect("record");
        let mut status = servarr_crds::ServarrAppStatus::default();
        status.set_condition(first);
        app.status = Some(status);

        assert!(verified_condition(&app, [&None, &bootstrap(false)], "t").is_some());
    }
}
