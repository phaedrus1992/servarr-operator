//! Bootstrap of the Cleanuparr account and of its API key Secret (#785).
//!
//! Design: docs/designs/785-automate-cleanuparr-first-run-account-api-key-setup.md

use std::time::Duration;

use kube::api::{Api, Patch, PatchParams};
use kube::{Client, ResourceExt};
use servarr_api::{
    ApiError, CleanuparrBootstrap, CleanuparrClient, CreateOutcome, CrossAppSync, LoginOutcome,
    TenantSafeMessage, validate_account,
};
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};

use super::{FIELD_MANAGER, chrono_now, kube_err_public_summary};

mod secret;

use secret::{read_stored, store_key};

/// How long to wait before a retry of a step that failed for a reason that may pass.
const RETRY_SOON: Duration = Duration::from_secs(15);
/// How long to wait when the user must act first.
const RETRY_LATER: Duration = Duration::from_secs(300);
/// Cleanuparr closes the setup with one call. A short loop covers a dropped answer.
const COMPLETE_ATTEMPTS: usize = 3;
/// Any authenticated read works as a check of the API key.
const KEY_CHECK_KIND: &str = "sonarr";

/// What the bootstrap step tells the reconcile loop.
pub(super) struct Outcome {
    /// `None` when the app does not ask for bootstrap.
    pub condition: Option<Condition>,
    /// `true` when the stored API key opens the Cleanuparr API.
    pub key_ready: bool,
    /// The wait before the next try, when the step did not finish.
    pub retry: Option<Duration>,
}

impl Outcome {
    fn not_requested() -> Self {
        Self {
            condition: None,
            key_ready: false,
            retry: None,
        }
    }

    /// `true` when the app asks for bootstrap and the key is not usable yet.
    pub(super) fn blocks_sync(&self) -> bool {
        self.condition.is_some() && !self.key_ready
    }
}

/// The sync condition while the bootstrap is not finished. `None` when the sync may run.
pub(super) fn sync_wait_condition(app: &ServarrApp, outcome: &Outcome) -> Option<Condition> {
    let sync_on = app.spec.cleanuparr_sync.as_ref().is_some_and(|s| s.enabled);
    if app.spec.app != AppType::Cleanuparr || !sync_on || !outcome.blocks_sync() {
        return None;
    }
    Some(Condition::fail(
        condition_types::CLEANUPARR_SYNC_READY,
        "WaitingForBootstrap",
        TenantSafeMessage::new("The Cleanuparr account bootstrap is not finished"),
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
/// The first-run routes of Cleanuparr need no login, so the Gateway route waits.
pub(super) fn holds_route(app: &ServarrApp) -> bool {
    if app.spec.app != AppType::Cleanuparr || app.spec.admin_credentials.is_none() {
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

/// The root URL of the Cleanuparr Service, or the test override.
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
            "Cleanuparr service spec has no ports; check spec.service or app defaults",
        )
    })?;
    let ns = servarr_resources::common::app_namespace(app);
    let host = servarr_resources::common::service_name(app);
    Ok(format!("http://{host}.{ns}.svc:{port}"))
}

/// Run the bootstrap of a Cleanuparr app that sets `adminCredentials`.
pub(super) async fn run(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
) -> Outcome {
    if app.spec.app != AppType::Cleanuparr || app.spec.admin_credentials.is_none() {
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
                "KeyAuthenticated",
                TenantSafeMessage::new("The Cleanuparr API key in the Secret works"),
                &now,
            )),
            key_ready: true,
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
                message = %stopped.message, "Cleanuparr bootstrap did not finish");
            Outcome {
                condition: Some(Condition::fail(
                    condition_types::BOOTSTRAP_READY,
                    stopped.reason,
                    stopped.message,
                    &now,
                )),
                key_ready: false,
                retry: Some(stopped.retry),
            }
        }
    }
}

async fn drive(client: &Client, app: &ServarrApp, base_url: &str) -> Result<(), Stop> {
    let key_secret = app.spec.api_key_secret.as_deref().ok_or_else(|| {
        stop(
            "ApiKeySecretMissing",
            "spec.apiKeySecret is required when adminCredentials is set",
            RETRY_LATER,
        )
    })?;
    let stored = read_stored(client, app, key_secret).await?;
    if let Some(key) = stored.key.as_deref()
        && key_authenticates(base_url, key).await?
    {
        return Ok(());
    }
    if stored.exists && !stored.owned {
        return Err(stop(
            "ApiKeyMismatch",
            "The Secret named by apiKeySecret holds a key that Cleanuparr rejects, and the \
             operator does not own it; fix the key or delete the Secret",
            RETRY_LATER,
        ));
    }
    let account = read_account(client, app).await?;
    let boot = CleanuparrBootstrap::new(base_url).map_err(|e| api_stop(&e))?;
    let key = obtain_key(client, app, &boot, &account).await?;
    store_key(client, app, key_secret, &stored, &key).await?;
    if key_authenticates(base_url, &key).await? {
        Ok(())
    } else {
        Err(stop(
            "BootstrapVerifyFailed",
            "Cleanuparr rejects the key that it just returned",
            RETRY_SOON,
        ))
    }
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
            reason: "CleanuparrUnexpectedResponse",
            message: TenantSafeMessage::new(format!(
                "Cleanuparr gave an answer that the operator cannot use: {}",
                error.log_summary()
            )),
            retry: RETRY_SOON,
        },
    }
}

fn unreachable_stop(error: &ApiError) -> Stop {
    Stop {
        reason: "CleanuparrUnreachable",
        message: TenantSafeMessage::new(format!(
            "Cannot reach Cleanuparr: {}",
            error.log_summary()
        )),
        retry: RETRY_SOON,
    }
}

/// `Ok(false)` when Cleanuparr rejects the key, and an error when it gives no answer.
async fn key_authenticates(base_url: &str, key: &str) -> Result<bool, Stop> {
    let api = match CleanuparrClient::new(base_url, key) {
        Ok(api) => api,
        // A key with characters that no header can hold cannot be a working key.
        Err(ApiError::InvalidApiKey) => return Ok(false),
        Err(e) => return Err(api_stop(&e)),
    };
    match api.list_registered(KEY_CHECK_KIND).await {
        Ok(_) => Ok(true),
        Err(ApiError::ApiResponse {
            status: 401 | 403, ..
        }) => Ok(false),
        Err(e) => Err(api_stop(&e)),
    }
}

async fn obtain_key(
    client: &Client,
    app: &ServarrApp,
    boot: &CleanuparrBootstrap,
    account: &Account,
) -> Result<String, Stop> {
    let status = boot.status().await.map_err(|e| api_stop(&e))?;
    if !status.setup_completed {
        create_account(client, app, boot, account).await?;
    } else if status.oidc_exclusive_mode {
        return Err(stop(
            "BootstrapOidcOnly",
            "Cleanuparr accepts OIDC login only; set a working key in the apiKeySecret Secret",
            RETRY_LATER,
        ));
    }
    login_for_key(boot, account).await
}

/// Make the account and close the setup. A later call to this function is safe: it ends in
/// `BootstrapRecoveryRequired` when an account exists that this call did not make.
async fn create_account(
    client: &Client,
    app: &ServarrApp,
    boot: &CleanuparrBootstrap,
    account: &Account,
) -> Result<(), Stop> {
    validate_account(&account.username, &account.password)
        .map_err(|m| stop("BootstrapCredentialsInvalid", m, RETRY_LATER))?;
    persist_in_progress(client, app).await?;
    let answer = boot
        .create_account(&account.username, &account.password)
        .await;
    match classify_create(answer) {
        CreateAnswer::Made => complete_setup(boot).await,
        CreateAnswer::Exists => resolve_unknown_account(app, boot).await,
        CreateAnswer::Refused => Err(stop(
            "BootstrapCreateRejected",
            "Cleanuparr refused to make the account; check the adminCredentials values",
            RETRY_LATER,
        )),
        CreateAnswer::NotSent(error) => Err(unreachable_stop(&error)),
        CreateAnswer::Unknown(error) => {
            tracing::warn!(error = %error.log_summary(), "the answer to the account request is unknown");
            resolve_unknown_account(app, boot).await
        }
    }
}

/// What the answer to the create request says about the account.
enum CreateAnswer {
    /// Cleanuparr answered 201.
    Made,
    /// Cleanuparr answered 409: an account exists.
    Exists,
    /// A 4xx answer: Cleanuparr refused the request, so no account exists.
    Refused,
    /// No connection: the request did not arrive, so no account exists.
    NotSent(ApiError),
    /// A timeout or a 5xx: it is not known whether the account exists.
    Unknown(ApiError),
}

fn classify_create(answer: Result<CreateOutcome, ApiError>) -> CreateAnswer {
    match answer {
        Ok(CreateOutcome::Created) => CreateAnswer::Made,
        Ok(CreateOutcome::Conflict) => CreateAnswer::Exists,
        Err(ApiError::ApiResponse {
            status: 400..=499, ..
        }) => CreateAnswer::Refused,
        Err(ApiError::Request(e)) if e.is_connect() => CreateAnswer::NotSent(ApiError::Request(e)),
        Err(e) => CreateAnswer::Unknown(e),
    }
}

async fn complete_setup(boot: &CleanuparrBootstrap) -> Result<(), Stop> {
    let mut last = None;
    for _ in 0..COMPLETE_ATTEMPTS {
        match boot.complete_setup().await {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(Stop {
        reason: "BootstrapCompleteFailed",
        message: TenantSafeMessage::new(format!(
            "Cleanuparr made the account but did not close the setup: {}",
            last.map_or_else(String::new, |e| e.log_summary())
        )),
        retry: RETRY_SOON,
    })
}

/// The operator never completes the setup of an account that it did not make. The one
/// exception is an account that an earlier pass made with a definite 201 answer and then
/// failed to close; the condition `BootstrapCompleteFailed` records that pass.
async fn resolve_unknown_account(app: &ServarrApp, boot: &CleanuparrBootstrap) -> Result<(), Stop> {
    let status = boot.status().await.map_err(|e| api_stop(&e))?;
    if status.setup_completed {
        return Ok(());
    }
    if previous_reason(app).as_deref() == Some("BootstrapCompleteFailed") {
        return complete_setup(boot).await;
    }
    Err(stop(
        "BootstrapRecoveryRequired",
        "Cleanuparr has an account with open setup that the operator cannot claim; finish the \
         setup in the Cleanuparr UI",
        RETRY_LATER,
    ))
}

async fn login_for_key(boot: &CleanuparrBootstrap, account: &Account) -> Result<String, Stop> {
    let outcome = boot
        .login(&account.username, &account.password)
        .await
        .map_err(|e| api_stop(&e))?;
    match outcome {
        LoginOutcome::Session(token) => boot.api_key(&token).await.map_err(|e| Stop {
            reason: "BootstrapKeyUnavailable",
            message: TenantSafeMessage::new(format!(
                "Cannot read the Cleanuparr API key: {}",
                e.log_summary()
            )),
            retry: RETRY_SOON,
        }),
        LoginOutcome::InvalidCredentials => Err(stop(
            "BootstrapCredentialsRejected",
            "Cleanuparr rejects the user name and password in the adminCredentials Secret",
            RETRY_LATER,
        )),
        LoginOutcome::TwoFactorRequired => Err(stop(
            "BootstrapMfaRequired",
            "The Cleanuparr account has a second factor; set a working key in the apiKeySecret \
             Secret",
            RETRY_LATER,
        )),
        LoginOutcome::PasswordLoginDisabled => Err(stop(
            "BootstrapOidcOnly",
            "Cleanuparr accepts OIDC login only; set a working key in the apiKeySecret Secret",
            RETRY_LATER,
        )),
        LoginOutcome::RateLimited { retry_after } => Err(Stop {
            reason: "BootstrapRateLimited",
            message: TenantSafeMessage::new("Cleanuparr limits the login rate; the operator waits"),
            retry: retry_after.unwrap_or(RETRY_LATER).max(RETRY_SOON),
        }),
    }
}

async fn read_account(client: &Client, app: &ServarrApp) -> Result<Account, Stop> {
    let ns = servarr_resources::common::app_namespace(app);
    let secret = app
        .spec
        .admin_credentials
        .as_ref()
        .map(|ac| ac.secret_name.as_str())
        .unwrap_or_default();
    Ok(Account {
        username: read_account_field(client, &ns, secret, "username").await?,
        password: read_account_field(client, &ns, secret, "password").await?,
    })
}

async fn read_account_field(
    client: &Client,
    ns: &str,
    secret: &str,
    key: &str,
) -> Result<String, Stop> {
    servarr_api::read_secret_key(client, ns, secret, key)
        .await
        .map_err(|e| {
            stop(
                "AdminCredentialsUnreadable",
                &format!("Cannot read adminCredentials: {}", e.public_summary()),
                RETRY_LATER,
            )
        })
}

/// Record the step before the account is made, so a crash leaves a trace in the status.
async fn persist_in_progress(client: &Client, app: &ServarrApp) -> Result<(), Stop> {
    let mut status = app.status.clone().unwrap_or_default();
    status.set_condition(Condition::fail(
        condition_types::BOOTSTRAP_READY,
        "BootstrapInProgress",
        TenantSafeMessage::new("The operator is making the Cleanuparr account"),
        &chrono_now(),
    ));
    let body = serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "status": status,
    });
    let ns = servarr_resources::common::app_namespace(app);
    let result = Api::<ServarrApp>::namespaced(client.clone(), &ns)
        .patch_status(
            &app.name_any(),
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(body),
        )
        .await;
    // The account is not made when the step cannot be recorded, so a crash leaves a trace.
    result.map(drop).map_err(|e| {
        stop(
            "BootstrapStatusWriteFailed",
            &format!(
                "Cannot record the bootstrap step: {}",
                kube_err_public_summary(&e)
            ),
            RETRY_SOON,
        )
    })
}

/// The reason of the `BootstrapReady` condition from the previous reconcile.
fn previous_reason(app: &ServarrApp) -> Option<String> {
    app.status
        .as_ref()?
        .conditions
        .iter()
        .find(|c| c.condition_type == condition_types::BOOTSTRAP_READY)
        .map(|c| c.reason.clone())
}

#[cfg(test)]
#[path = "cleanuparr_bootstrap_tests.rs"]
mod tests;
