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

/// Each `BootstrapReady` reason that the bootstrap reaches only after the setup is closed.
const SETUP_CLOSED: [&str; 8] = [
    "BootstrapCredentialsRejected",
    "BootstrapMfaRequired",
    "BootstrapOidcOnly",
    "BootstrapRateLimited",
    "BootstrapKeyUnavailable",
    "BootstrapVerifyFailed",
    "ApiKeySecretConflict",
    "ApiKeySecretWriteFailed",
];

/// The `AdminAccountCreated` condition, while the setup of an account that the operator made
/// is open. A later failed pass changes the `BootstrapReady` reason, so the fact needs its own
/// condition. It ends when the setup closes, or when the app turns the bootstrap off.
///
/// The record names no account. A reset of the Cleanuparr data while it stays leaves it in
/// place.
pub(super) fn created_condition(
    app: &ServarrApp,
    cleanuparr: &Option<Condition>,
    now: &str,
) -> Option<Condition> {
    let outcome = cleanuparr.as_ref()?;
    if outcome.status == "True" || SETUP_CLOSED.contains(&outcome.reason.as_str()) {
        return None;
    }
    let failed_now = outcome.reason == "BootstrapCompleteFailed";
    (failed_now || account_created(app)).then(|| {
        Condition::ok(
            condition_types::ADMIN_ACCOUNT_CREATED,
            "SetupOpen",
            TenantSafeMessage::new(
                "The operator made the account and has not seen its setup closed",
            ),
            now,
        )
    })
}

/// Whether an earlier pass recorded that the operator made the account.
pub(super) fn account_created(app: &ServarrApp) -> bool {
    app.status.as_ref().is_some_and(|status| {
        status
            .conditions
            .iter()
            .any(|c| c.condition_type == condition_types::ADMIN_ACCOUNT_CREATED)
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

    fn failed(reason: &str) -> Option<Condition> {
        Some(Condition::fail(
            condition_types::BOOTSTRAP_READY,
            reason,
            TenantSafeMessage::new("no"),
            "t",
        ))
    }

    /// The reasons that leave the setup open, or that do not show its state.
    const SETUP_OPEN: [&str; 16] = [
        "AdminCredentialsIncomplete",
        "AdminCredentialsSecretMissing",
        "AdminCredentialsSecretUnreadable",
        "ServiceUnavailable",
        "ApiKeyMismatch",
        "ApiKeySecretMissing",
        "ApiKeySecretUnreadable",
        "BootstrapCompleteFailed",
        "BootstrapCreateRateLimited",
        "BootstrapCreateRejected",
        "BootstrapCredentialsInvalid",
        "BootstrapInProgress",
        "BootstrapRecoveryRequired",
        "BootstrapStatusWriteFailed",
        "CleanuparrUnexpectedResponse",
        "CleanuparrUnreachable",
    ];

    #[test]
    fn each_cleanuparr_reason_says_whether_the_setup_is_closed() {
        let sources = [
            include_str!("cleanuparr_bootstrap.rs"),
            include_str!("cleanuparr_bootstrap/login.rs"),
            include_str!("cleanuparr_bootstrap/secret.rs"),
            include_str!("bootstrap_common.rs"),
        ];
        let prefixes = [
            "AdminCredentials",
            "ApiKey",
            "Bootstrap",
            "Cleanuparr",
            "ServiceUnavailable",
        ];
        // Each second piece of a split at the quotes is the text of a string literal.
        let literals: Vec<&str> = sources
            .iter()
            .flat_map(|source| source.lines())
            .flat_map(|line| line.split('"').skip(1).step_by(2))
            .collect();
        let stale: Vec<&&str> = SETUP_CLOSED
            .iter()
            .chain(&SETUP_OPEN)
            .filter(|reason| !literals.contains(reason))
            .collect();
        assert!(stale.is_empty(), "no source gives these reasons: {stale:?}");

        let unclassified: Vec<&str> = literals
            .into_iter()
            .filter(|text| prefixes.iter().any(|p| text.starts_with(p)))
            .filter(|text| text.chars().all(|c| c.is_ascii_alphabetic()))
            .filter(|text| !["ApiKey", "Bootstrap", "Cleanuparr"].contains(text))
            .filter(|text| !SETUP_CLOSED.contains(text) && !SETUP_OPEN.contains(text))
            .collect();

        assert!(
            unclassified.is_empty(),
            "add each reason to SETUP_CLOSED or SETUP_OPEN: {unclassified:?}"
        );
    }

    #[test]
    fn the_made_account_is_remembered_until_the_bootstrap_passes() {
        let mut app = ServarrApp::new("cleanuparr", Default::default());
        assert!(created_condition(&app, &failed("Unreachable"), "t").is_none());

        let made = created_condition(&app, &failed("BootstrapCompleteFailed"), "t")
            .expect("the account was made on this pass");
        app.status = Some(servarr_crds::ServarrAppStatus {
            conditions: vec![made],
            ..Default::default()
        });

        assert!(created_condition(&app, &failed("Unreachable"), "t").is_some());
        assert!(created_condition(&app, &bootstrap(true), "t").is_none());
        assert!(created_condition(&app, &None, "t").is_none());
        for reason in SETUP_CLOSED {
            assert!(
                created_condition(&app, &failed(reason), "t").is_none(),
                "{reason}"
            );
        }
    }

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

    proptest::proptest! {
        #[test]
        fn a_closed_setup_is_never_recorded_again_without_a_failed_close(
            steps in proptest::collection::vec(0..10usize, 0..12),
        ) {
            let mut app = ServarrApp::new("cleanuparr", Default::default());
            for step in steps {
                let outcome = match SETUP_CLOSED.get(step) {
                    Some(reason) => failed(reason),
                    None if step == SETUP_CLOSED.len() => bootstrap(true),
                    None => failed("Unreachable"),
                };
                let before = account_created(&app);
                let made = created_condition(&app, &outcome, "t");
                proptest::prop_assert_eq!(made.is_some(), before && step > SETUP_CLOSED.len());
                app.status = Some(servarr_crds::ServarrAppStatus {
                    conditions: made.into_iter().collect(),
                    ..Default::default()
                });
            }
        }
    }
}
