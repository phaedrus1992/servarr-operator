//! Bootstrap of the Cleanuparr account and of its API key Secret (#785).
//!
//! Design: docs/designs/785-automate-cleanuparr-first-run-account-api-key-setup.md

use kube::api::{Api, Patch, PatchParams};
use kube::{Client, ResourceExt};
use servarr_api::{
    ApiError, CleanuparrBootstrap, CleanuparrClient, CreateOutcome, CrossAppSync, LoginOutcome,
    TenantSafeMessage, validate_account,
};
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};

use super::admin_account;
pub(super) use super::bootstrap_common::Outcome;
use super::bootstrap_common::{
    Account, RETRY_LATER, RETRY_SOON, Stop, answer_stop, check_hold, hold_login, note_held_route,
    read_account, stop, unreachable_stop, wait_condition,
};
use super::{FIELD_MANAGER, chrono_now, kube_err_public_summary};
use crate::login_hold::LoginHolds;

mod secret;

use secret::{read_stored, store_key};

/// Cleanuparr closes the setup with one call. A short loop covers a dropped answer.
const COMPLETE_ATTEMPTS: usize = 3;
/// Any authenticated read works as a check of the API key.
const KEY_CHECK_KIND: &str = "sonarr";

/// The sync condition while the bootstrap is not finished. `None` when the sync may run.
pub(super) fn sync_wait_condition(app: &ServarrApp, outcome: &Outcome) -> Option<Condition> {
    let sync_on = app.spec.cleanuparr_sync.as_ref().is_some_and(|s| s.enabled);
    wait_condition(
        app.spec.app == AppType::Cleanuparr && sync_on,
        outcome,
        condition_types::CLEANUPARR_SYNC_READY,
        "The Cleanuparr account bootstrap is not finished",
    )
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
    holds: &LoginHolds,
) -> Outcome {
    let admin = app.spec.admin_credentials.as_ref();
    let Some(admin) = admin.filter(|_| app.spec.app == AppType::Cleanuparr) else {
        return Outcome::not_requested();
    };
    let now = chrono_now();
    let result = match service_url(app, base_url_override) {
        Ok(url) => drive(client, app, &admin.secret_name, &url, holds).await,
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
            ready: true,
            retry: None,
        },
        Err(mut stopped) => {
            note_held_route(app, &mut stopped);
            tracing::warn!(app = %app.name_any(), reason = stopped.reason,
                message = %stopped.message, "Cleanuparr bootstrap did not finish");
            Outcome {
                condition: Some(Condition::fail(
                    condition_types::BOOTSTRAP_READY,
                    stopped.reason,
                    stopped.message,
                    &now,
                )),
                ready: false,
                retry: Some(stopped.retry),
            }
        }
    }
}

async fn drive(
    client: &Client,
    app: &ServarrApp,
    admin_secret: &str,
    base_url: &str,
    holds: &LoginHolds,
) -> Result<(), Stop> {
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
    let ns = servarr_resources::common::app_namespace(app);
    let account = read_account(client, &ns, admin_secret).await?;
    let boot = CleanuparrBootstrap::new(base_url).map_err(|e| api_stop(&e))?;
    let key = obtain_key(client, app, &boot, &account, holds).await?;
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
    answer_stop(
        "Cleanuparr",
        "CleanuparrUnreachable",
        "CleanuparrUnexpectedResponse",
        error,
    )
}

fn unreachable(error: &ApiError) -> Stop {
    unreachable_stop("CleanuparrUnreachable", "Cleanuparr", error)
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
    holds: &LoginHolds,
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
    login_for_key(boot, account, app, holds).await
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
        CreateAnswer::NotSent(error) => Err(unreachable(&error)),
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

/// An unknown account is completed only when an earlier pass made it with a definite 201
/// answer and then failed to close it. `BootstrapCompleteFailed` or the condition
/// `AdminAccountCreated` records that pass.
async fn resolve_unknown_account(app: &ServarrApp, boot: &CleanuparrBootstrap) -> Result<(), Stop> {
    let status = boot.status().await.map_err(|e| api_stop(&e))?;
    if status.setup_completed {
        return Ok(());
    }
    let failed_last = previous_reason(app).as_deref() == Some("BootstrapCompleteFailed");
    let recorded = admin_account::account_created(app);
    if failed_last || recorded {
        if !failed_last {
            tracing::warn!(app = %app.name_any(),
                "completing the setup of an account on the record AdminAccountCreated");
        }
        return complete_setup(boot).await;
    }
    Err(stop(
        "BootstrapRecoveryRequired",
        "Cleanuparr has an account with open setup that the operator cannot claim; finish the \
         setup in the Cleanuparr UI",
        RETRY_LATER,
    ))
}

async fn login_for_key(
    boot: &CleanuparrBootstrap,
    account: &Account,
    app: &ServarrApp,
    holds: &LoginHolds,
) -> Result<String, Stop> {
    check_hold(holds, app, "Cleanuparr")?;
    let outcome = boot
        .login(&account.username, &account.password)
        .await
        .map_err(|e| api_stop(&e))?;
    match outcome {
        LoginOutcome::Session(token) => boot.api_key(&token).await.map_err(|e| {
            // A retry of this read logs in again, so its rate limit holds the login too.
            if matches!(e, ApiError::ApiResponse { status: 429, .. }) {
                return hold_login(holds, app, "Cleanuparr", None);
            }
            Stop {
                reason: "BootstrapKeyUnavailable",
                message: TenantSafeMessage::new(format!(
                    "Cannot read the Cleanuparr API key: {}",
                    e.log_summary()
                )),
                retry: RETRY_SOON,
            }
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
        LoginOutcome::RateLimited { retry_after } => {
            Err(hold_login(holds, app, "Cleanuparr", retry_after))
        }
    }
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
