//! The record that the admin account of an app logged in at least once (#973).

use servarr_api::TenantSafeMessage;
use servarr_crds::{Condition, ServarrApp, condition_types};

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
