//! The code that the account bootstraps share (Houndarr and Cleanuparr).

use servarr_crds::condition_types;
use std::time::Duration;

use crate::login_hold::{Hold, LoginHolds};
use kube::{Client, ResourceExt};
use servarr_api::k8s::is_kube_not_found;
use servarr_api::{ApiError, SecretError, TenantSafeMessage, read_secret_keys};
use servarr_crds::{Condition, ServarrApp};

use super::chrono_now;

/// How long to wait before a retry of a step that failed for a reason that may pass.
pub(super) const RETRY_SOON: Duration = Duration::from_secs(15);
/// How long to wait when the user must act first.
pub(super) const RETRY_LATER: Duration = Duration::from_secs(300);
/// The longest wait that a bootstrap can put on the reconcile of an app. A
/// server can ask for a day, and the rest of the app must not stall that long.
const MAX_BOOTSTRAP_WAIT: Duration = Duration::from_secs(3600);

/// What a bootstrap step tells the reconcile loop.
pub(super) struct Outcome {
    /// `None` when the app does not ask for bootstrap.
    pub condition: Option<Condition>,
    /// `true` when the account exists and the operator can use it.
    pub ready: bool,
    /// The wait before the next try, when the step did not finish.
    pub retry: Option<Duration>,
}

impl Outcome {
    pub(super) fn not_requested() -> Self {
        Self {
            condition: None,
            ready: false,
            retry: None,
        }
    }

    /// `true` when the app asks for bootstrap and the account is not usable yet.
    pub(super) fn blocks_sync(&self) -> bool {
        self.condition.is_some() && !self.ready
    }
}

/// The sync condition of `condition_type` while the bootstrap is not finished. `None` when
/// the sync may run.
pub(super) fn wait_condition(
    sync_on: bool,
    outcome: &Outcome,
    condition_type: &str,
    message: &str,
) -> Option<Condition> {
    (sync_on && outcome.blocks_sync()).then(|| {
        Condition::fail(
            condition_type,
            "WaitingForBootstrap",
            TenantSafeMessage::new(message),
            &chrono_now(),
        )
    })
}

/// A step that stopped a bootstrap, with the reason that the user sees.
pub(super) struct Stop {
    pub reason: &'static str,
    pub message: TenantSafeMessage,
    pub retry: Duration,
}

pub(super) fn stop(reason: &'static str, message: &str, retry: Duration) -> Stop {
    Stop {
        reason,
        message: TenantSafeMessage::new(message),
        retry,
    }
}

/// The stop for a `server` that gives no answer or a server error.
pub(super) fn unreachable_stop(reason: &'static str, server: &str, error: &ApiError) -> Stop {
    stop(
        reason,
        &format!("Cannot reach {server}: {}", error.log_summary()),
        RETRY_SOON,
    )
}

/// The stop for a failed call to `server`: no answer, or an answer that the operator
/// cannot use.
pub(super) fn answer_stop(
    server: &str,
    unreachable_reason: &'static str,
    unexpected_reason: &'static str,
    error: &ApiError,
) -> Stop {
    match error {
        ApiError::Request(_)
        | ApiError::Transport { .. }
        | ApiError::ApiResponse {
            status: 500..=599, ..
        } => unreachable_stop(unreachable_reason, server, error),
        _ => stop(
            unexpected_reason,
            &format!(
                "{server} gave an answer that the operator cannot use: {}",
                error.log_summary()
            ),
            RETRY_SOON,
        ),
    }
}

/// Add to the message of `stopped` that an enabled Gateway route waits for the bootstrap.
pub(super) fn note_held_route(app: &ServarrApp, stopped: &mut Stop) {
    let gateway = app.spec.gateway.as_ref();
    if gateway.is_some_and(|g| g.enabled == Some(true)) {
        let message = stopped.message.to_string();
        stopped.message = TenantSafeMessage::new(format!(
            "{}. The Gateway route is not made until this passes.",
            message.trim_end_matches('.')
        ));
    }
}

/// Whether the last pass finished the bootstrap.
pub(super) fn ready_before(app: &ServarrApp) -> bool {
    app.status.as_ref().is_some_and(|status| {
        status
            .conditions
            .iter()
            .any(|c| c.condition_type == condition_types::BOOTSTRAP_READY && c.status == "True")
    })
}

/// The admin account of a bootstrap.
pub(super) struct Account {
    pub username: String,
    pub password: String,
}

/// Read the admin account from the `username` and `password` keys of a Secret, with one request.
///
/// A missing Secret is `AdminCredentialsSecretMissing`. A Secret that exists but has no usable
/// key is `AdminCredentialsIncomplete`. A transient API error is
/// `AdminCredentialsSecretUnreadable`, with a short retry, so a 403 or a timeout does not read
/// as a missing Secret (#999).
pub(super) async fn read_account(client: &Client, ns: &str, secret: &str) -> Result<Account, Stop> {
    let [username, password] = read_secret_keys(client, ns, secret, ["username", "password"])
        .await
        .map_err(|e| secret_stop(&e))?;
    Ok(Account { username, password })
}

fn secret_stop(error: &SecretError) -> Stop {
    let (reason, what, retry) = match error {
        SecretError::Kube(inner) if !is_kube_not_found(inner) => (
            "AdminCredentialsSecretUnreadable",
            "cannot read the admin credentials Secret",
            RETRY_SOON,
        ),
        SecretError::Kube(_) => (
            "AdminCredentialsSecretMissing",
            "the admin credentials Secret is not found",
            RETRY_LATER,
        ),
        SecretError::NoData { .. }
        | SecretError::KeyNotFound { .. }
        | SecretError::InvalidUtf8 { .. } => (
            "AdminCredentialsIncomplete",
            "the admin credentials Secret is not usable",
            RETRY_LATER,
        ),
        SecretError::EmptyValue { .. } => (
            "AdminCredentialsIncomplete",
            "the admin credentials Secret needs a non-empty value",
            RETRY_LATER,
        ),
    };
    stop(
        reason,
        &format!("{what}: {}", error.public_summary()),
        retry,
    )
}

/// The key of an app in the login holds.
fn hold_key(app: &ServarrApp) -> String {
    app.metadata.uid.clone().unwrap_or_else(|| {
        format!(
            "{}/{}",
            servarr_resources::common::app_namespace(app),
            app.name_any()
        )
    })
}

/// The stop of a rate-limited login. The retry is short enough for the other work of the app
/// to run on time, and the message names a time, so it does not change on each pass.
fn rate_limited(product: &str, hold: &Hold, wait: Duration) -> Stop {
    stop(
        "BootstrapRateLimited",
        &format!(
            "{product} limits the request rate; the operator tries again after {}",
            hold.retry_at
        ),
        wait.min(RETRY_LATER),
    )
}

/// Refuse a login that still waits for a rate limit (#1045).
pub(super) fn check_hold(holds: &LoginHolds, app: &ServarrApp, product: &str) -> Result<(), Stop> {
    holds.held(&hold_key(app)).map_or(Ok(()), |hold| {
        Err(rate_limited(product, &hold, hold.remaining()))
    })
}

/// Start the wait of a login that `product` refused for its rate limit.
pub(super) fn hold_login(
    holds: &LoginHolds,
    app: &ServarrApp,
    product: &str,
    retry_after: Option<Duration>,
) -> Stop {
    // A changed Secret does not end a hold, so the cap bounds how long that can take.
    let wait = retry_after
        .unwrap_or(RETRY_LATER)
        .clamp(RETRY_SOON, MAX_BOOTSTRAP_WAIT);
    rate_limited(product, &holds.hold(&hold_key(app), wait), wait)
}

/// The requeue wait: the shortest bootstrap retry, or `default` without one.
pub(super) fn requeue_after(default: Duration, retries: [Option<Duration>; 2]) -> Duration {
    retries
        .into_iter()
        .flatten()
        .min()
        .map_or(default, |wait| wait.min(MAX_BOOTSTRAP_WAIT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_hold_stays_between_the_soon_retry_and_the_cap(seconds in proptest::option::of(any::<u64>())) {
            let holds = LoginHolds::default();
            let app = ServarrApp::new("a", servarr_crds::ServarrAppSpec::default());

            hold_login(&holds, &app, "A", seconds.map(Duration::from_secs));

            let left = holds.held(&hold_key(&app)).expect("held").remaining();
            prop_assert!(left <= MAX_BOOTSTRAP_WAIT);
            prop_assert!(left > RETRY_SOON.saturating_sub(Duration::from_secs(1)));
        }
    }

    fn retry() -> impl Strategy<Value = Option<Duration>> {
        proptest::option::of(any::<u64>().prop_map(Duration::from_secs))
    }

    #[test]
    fn an_empty_admin_credential_names_the_secret_and_the_key() {
        let error = SecretError::EmptyValue {
            name: "admin".to_string(),
            key: "password".to_string(),
        };

        let text = format!("{:?}", secret_stop(&error).message);
        assert!(
            text.contains("secret admin") && text.contains("key password"),
            "{text}"
        );
    }

    proptest! {
        #[test]
        fn requeue_after_is_the_default_or_a_capped_retry(
            default in any::<u64>().prop_map(Duration::from_secs),
            first in retry(),
            second in retry(),
        ) {
            let wait = requeue_after(default, [first, second]);
            let shortest = [first, second].into_iter().flatten().min();

            match shortest {
                None => prop_assert_eq!(wait, default),
                Some(retry) => {
                    prop_assert!(wait <= retry && wait <= MAX_BOOTSTRAP_WAIT);
                    prop_assert!(wait == retry || wait == MAX_BOOTSTRAP_WAIT);
                }
            }
        }
    }

    #[test]
    fn a_held_route_note_starts_a_new_sentence() {
        let mut app = ServarrApp::new("a", servarr_crds::ServarrAppSpec::default());
        app.spec.gateway = serde_json::from_value(serde_json::json!({ "enabled": true })).ok();
        for message in ["no key", "no key."] {
            let mut stopped = stop("Reason", message, RETRY_SOON);

            note_held_route(&app, &mut stopped);

            assert_eq!(
                stopped.message.to_string(),
                "no key. The Gateway route is not made until this passes."
            );
        }
    }

    #[test]
    fn requeue_after_takes_the_shortest_retry_up_to_the_cap() {
        let secs = std::time::Duration::from_secs;
        assert_eq!(requeue_after(secs(300), [None, None]), secs(300));
        assert_eq!(
            requeue_after(secs(300), [Some(secs(15)), Some(secs(900))]),
            secs(15)
        );
        assert_eq!(requeue_after(secs(300), [None, Some(secs(900))]), secs(900));
        assert_eq!(
            requeue_after(secs(300), [Some(secs(86400)), None]),
            secs(3600)
        );
    }
}
