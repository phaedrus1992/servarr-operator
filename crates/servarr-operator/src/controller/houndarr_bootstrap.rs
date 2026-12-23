//! Bootstrap of the Houndarr admin account (#786).
//!
//! Design: docs/designs/786-automate-houndarr-first-run-admin-account-setup.md

use std::time::Duration;

use kube::{Client, ResourceExt};
use servarr_api::k8s::is_kube_not_found;
use servarr_api::{
    ApiError, HoundarrBootstrap, HoundarrCreateOutcome, HoundarrLoginOutcome, HoundarrSetupStatus,
    SecretError, TenantSafeMessage, read_secret_key, validate_houndarr_account,
};
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};

use super::chrono_now;

/// How long to wait before a retry of a step that failed for a reason that may pass.
const RETRY_SOON: Duration = Duration::from_secs(15);
/// How long to wait when the user must act first.
const RETRY_LATER: Duration = Duration::from_secs(300);

/// What the bootstrap step tells the reconcile loop.
pub(super) struct Outcome {
    /// `None` when the app does not ask for bootstrap.
    pub condition: Option<Condition>,
    /// `true` when the admin account exists and login works.
    pub login_ready: bool,
    /// The wait before the next try, when the step did not finish.
    pub retry: Option<Duration>,
}

impl Outcome {
    fn not_requested() -> Self {
        Self {
            condition: None,
            login_ready: false,
            retry: None,
        }
    }

    /// `true` when the app asks for bootstrap and login is not ready yet.
    pub(super) fn blocks_sync(&self) -> bool {
        self.condition.is_some() && !self.login_ready
    }
}

/// The sync condition while the bootstrap is not finished. `None` when the sync may run.
pub(super) fn sync_wait_condition(app: &ServarrApp, outcome: &Outcome) -> Option<Condition> {
    let sync_on = app.spec.houndarr_sync.as_ref().is_some_and(|s| s.enabled);
    if app.spec.app != AppType::Houndarr || !sync_on || !outcome.blocks_sync() {
        return None;
    }
    Some(Condition::fail(
        condition_types::HOUNDARR_SYNC_READY,
        "WaitingForBootstrap",
        TenantSafeMessage::new("The Houndarr admin bootstrap is not finished"),
        &chrono_now(),
    ))
}

/// A step that stopped the bootstrap, with the reason that the user sees.
struct Stop {
    reason: &'static str,
    message: TenantSafeMessage,
    retry: Duration,
}

fn stop(reason: &'static str, message: &str, retry: Duration) -> Stop {
    Stop {
        reason,
        message: TenantSafeMessage::new(message),
        retry,
    }
}

struct Account {
    username: String,
    password: String,
}

/// `true` when the app asks for bootstrap and the previous reconcile did not finish it.
/// The first-run routes of Houndarr need no login, so the Gateway route waits.
pub(super) fn holds_route(app: &ServarrApp) -> bool {
    if app.spec.app != AppType::Houndarr || app.spec.admin_credentials.is_none() {
        return false;
    }
    let ready = app.status.as_ref().is_some_and(|status| {
        status
            .conditions
            .iter()
            .any(|c| c.condition_type == condition_types::BOOTSTRAP_READY && c.status == "True")
    });
    !ready
}

/// The root URL of the Houndarr Service, or the test override.
pub(super) fn service_url(
    app: &ServarrApp,
    base_url_override: Option<&str>,
) -> Result<String, TenantSafeMessage> {
    if let Some(url) = base_url_override {
        return Ok(url.to_owned());
    }
    let defaults = servarr_crds::AppDefaults::try_for_app(&app.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let service = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = service.ports.first().map(|p| p.port).ok_or_else(|| {
        TenantSafeMessage::new(
            "Houndarr service spec has no ports; check spec.service or app defaults",
        )
    })?;
    let ns = servarr_resources::common::app_namespace(app);
    let host = servarr_resources::common::service_name(app);
    Ok(format!("http://{host}.{ns}.svc:{port}"))
}

/// Run the bootstrap of a Houndarr app that sets `adminCredentials`.
pub(super) async fn run(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
) -> Outcome {
    if app.spec.app != AppType::Houndarr || app.spec.admin_credentials.is_none() {
        return Outcome::not_requested();
    }
    let now = chrono_now();
    let result = match service_url(app, base_url_override) {
        Ok(url) => drive(client, app, &url).await,
        Err(message) => Err(Stop {
            reason: "ServiceUnavailable",
            message,
            retry: RETRY_LATER,
        }),
    };
    match result {
        Ok(()) => Outcome {
            condition: Some(Condition::ok(
                condition_types::BOOTSTRAP_READY,
                "LoginVerified",
                TenantSafeMessage::new("The Houndarr admin account exists and login works"),
                &now,
            )),
            login_ready: true,
            retry: None,
        },
        Err(mut stopped) => {
            if app
                .spec
                .gateway
                .as_ref()
                .is_some_and(|g| g.enabled == Some(true))
            {
                stopped.message = TenantSafeMessage::new(format!(
                    "{} The Gateway route is not made until this passes.",
                    stopped.message
                ));
            }
            tracing::warn!(app = %app.name_any(), reason = stopped.reason,
                message = %stopped.message, "Houndarr bootstrap did not finish");
            Outcome {
                condition: Some(Condition::fail(
                    condition_types::BOOTSTRAP_READY,
                    stopped.reason,
                    stopped.message,
                    &now,
                )),
                login_ready: false,
                retry: Some(stopped.retry),
            }
        }
    }
}

async fn drive(client: &Client, app: &ServarrApp, base_url: &str) -> Result<(), Stop> {
    let account = read_account(client, app).await?;
    let boot = HoundarrBootstrap::new(base_url).map_err(|e| api_stop(&e))?;

    // Check whether setup is needed
    let status = boot.status().await.map_err(|e| api_stop(&e))?;
    if status == HoundarrSetupStatus::Uninitialized {
        create_account(&boot, &account).await?;
    }

    // Verify login works with the supplied credentials
    verify_login(&boot, &account).await
}

/// The reason follows the kind of error: no answer, or an answer that the operator cannot use.
fn api_stop(error: &ApiError) -> Stop {
    match error {
        ApiError::Request(_)
        | ApiError::Transport { .. }
        | ApiError::ApiResponse {
            status: 500..=599, ..
        } => unreachable_stop(error),
        _ => Stop {
            reason: "HoundarrUnexpectedResponse",
            message: TenantSafeMessage::new(format!(
                "Houndarr gave an answer that the operator cannot use: {}",
                error.log_summary()
            )),
            retry: RETRY_SOON,
        },
    }
}

/// The longest wait that a bootstrap can put on the reconcile of an app. A
/// server can ask for a day, and the rest of the app must not stall that long.
const MAX_BOOTSTRAP_WAIT: Duration = Duration::from_secs(3600);

/// The requeue wait: the shortest bootstrap retry, or `default` without one.
pub(super) fn requeue_after(default: Duration, retries: [Option<Duration>; 2]) -> Duration {
    retries
        .into_iter()
        .flatten()
        .min()
        .map_or(default, |wait| wait.min(MAX_BOOTSTRAP_WAIT))
}

fn unreachable_stop(error: &ApiError) -> Stop {
    Stop {
        reason: "HoundarrUnreachable",
        message: TenantSafeMessage::new(format!("Cannot reach Houndarr: {}", error.log_summary())),
        retry: RETRY_SOON,
    }
}

/// Read the admin account from the Secret named by `spec.adminCredentials.secretName`.
async fn read_account(client: &Client, app: &ServarrApp) -> Result<Account, Stop> {
    let secret_name = app.spec.houndarr_admin_secret().ok_or_else(|| {
        stop(
            "AdminCredentialsMissing",
            "spec.adminCredentials.secretName is required when houndarrSync is enabled",
            RETRY_LATER,
        )
    })?;
    let ns = servarr_resources::common::app_namespace(app);

    let username = read_account_field(client, &ns, secret_name, "username").await?;
    let password = read_account_field(client, &ns, secret_name, "password").await?;

    if username.is_empty() || password.is_empty() {
        return Err(stop(
            "AdminCredentialsIncomplete",
            "the admin credentials Secret must have non-empty 'username' and 'password' keys",
            RETRY_LATER,
        ));
    }
    Ok(Account { username, password })
}

/// Read one key from the admin credentials Secret.
///
/// A missing Secret is `AdminCredentialsSecretMissing`. A Secret that exists but has no usable
/// key is `AdminCredentialsIncomplete`. A transient API error is
/// `AdminCredentialsSecretUnreadable`, with a short retry, so a 403 or a timeout does not read
/// as a missing Secret (#999).
async fn read_account_field(
    client: &Client,
    ns: &str,
    secret: &str,
    key: &str,
) -> Result<String, Stop> {
    read_secret_key(client, ns, secret, key)
        .await
        .map_err(|e| match &e {
            SecretError::Kube(inner) if !is_kube_not_found(inner) => stop(
                "AdminCredentialsSecretUnreadable",
                &format!(
                    "cannot read the admin credentials Secret: {}",
                    e.public_summary()
                ),
                RETRY_SOON,
            ),
            SecretError::Kube(_) => stop(
                "AdminCredentialsSecretMissing",
                &format!(
                    "the admin credentials Secret is not found: {}",
                    e.public_summary()
                ),
                RETRY_LATER,
            ),
            other => stop(
                "AdminCredentialsIncomplete",
                &format!(
                    "the admin credentials Secret is not usable: {}",
                    other.public_summary()
                ),
                RETRY_LATER,
            ),
        })
}

/// Create the admin account. A later call to this function is safe: it ends in
/// `BootstrapRecoveryRequired` when an account exists that this call did not make.
async fn create_account(boot: &HoundarrBootstrap, account: &Account) -> Result<(), Stop> {
    validate_houndarr_account(&account.username, &account.password)
        .map_err(|m| stop("BootstrapCredentialsInvalid", m, RETRY_LATER))?;

    let answer = boot
        .create_account(&account.username, &account.password)
        .await;
    match answer {
        Ok(HoundarrCreateOutcome::Created) => Ok(()),
        Ok(HoundarrCreateOutcome::Conflict) => Err(stop(
            "BootstrapRecoveryRequired",
            "Houndarr already has an admin account that this operator did not create; \
             verify the credentials in the Secret or delete the account manually",
            RETRY_LATER,
        )),
        Err(ApiError::ApiResponse { status: 422, .. }) => Err(stop(
            "BootstrapSetupRejected",
            "Houndarr rejected the setup form; check the user name and password limits",
            RETRY_LATER,
        )),
        Err(e) => Err(api_stop(&e)),
    }
}

/// Verify that login works with the supplied credentials.
async fn verify_login(boot: &HoundarrBootstrap, account: &Account) -> Result<(), Stop> {
    let outcome = boot
        .login(&account.username, &account.password)
        .await
        .map_err(|e| api_stop(&e))?;

    match outcome {
        HoundarrLoginOutcome::Success => Ok(()),
        HoundarrLoginOutcome::InvalidCredentials => Err(stop(
            "BootstrapCredentialsRejected",
            "Houndarr rejects the credentials in the Secret; update the Secret or reset the account",
            RETRY_LATER,
        )),
        HoundarrLoginOutcome::RateLimited { retry_after } => {
            let retry = retry_after.unwrap_or(RETRY_LATER).max(RETRY_SOON);
            Err(stop(
                "BootstrapRateLimited",
                "Houndarr is rate-limiting login attempts; wait and try again",
                retry,
            ))
        }
    }
}

#[cfg(test)]
#[path = "houndarr_bootstrap_tests.rs"]
mod tests;
