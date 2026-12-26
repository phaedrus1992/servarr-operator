//! Bootstrap of the Houndarr admin account (#786).
//!
//! Design: docs/designs/786-automate-houndarr-first-run-admin-account-setup.md

use kube::{Client, ResourceExt};
use servarr_api::{
    ApiError, HoundarrBootstrap, HoundarrCreateOutcome, HoundarrLoginOutcome, HoundarrSetupStatus,
    TenantSafeMessage, validate_houndarr_account,
};
use servarr_crds::{AppType, Condition, ServarrApp, condition_types};

pub(super) use super::bootstrap_common::Outcome;
use super::bootstrap_common::{
    Account, RETRY_LATER, Stop, answer_stop, check_hold, hold_login, note_held_route, read_account,
    stop, wait_condition,
};
use super::chrono_now;
use crate::login_hold::LoginHolds;

/// The sync condition while the bootstrap is not finished. `None` when the sync may run.
pub(super) fn sync_wait_condition(app: &ServarrApp, outcome: &Outcome) -> Option<Condition> {
    let sync_on = app.spec.houndarr_sync.as_ref().is_some_and(|s| s.enabled);
    wait_condition(
        app.spec.app == AppType::Houndarr && sync_on,
        outcome,
        condition_types::HOUNDARR_SYNC_READY,
        "The Houndarr admin bootstrap is not finished",
    )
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
fn service_url(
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
    holds: &LoginHolds,
) -> Outcome {
    let admin = app.spec.admin_credentials.as_ref();
    let Some(admin) = admin.filter(|_| app.spec.app == AppType::Houndarr) else {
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
                "LoginVerified",
                TenantSafeMessage::new("The Houndarr admin account exists and login works"),
                &now,
            )),
            ready: true,
            retry: None,
        },
        Err(mut stopped) => {
            note_held_route(app, &mut stopped);
            tracing::warn!(app = %app.name_any(), reason = stopped.reason,
                message = %stopped.message, "Houndarr bootstrap did not finish");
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
    let ns = servarr_resources::common::app_namespace(app);
    let account = read_account(client, &ns, admin_secret).await?;
    let boot = HoundarrBootstrap::new(base_url).map_err(|e| api_stop(&e))?;

    // Check whether setup is needed
    let status = boot.status().await.map_err(|e| api_stop(&e))?;
    if status == HoundarrSetupStatus::Uninitialized {
        create_account(&boot, &account, app, holds).await?;
    }

    // Verify login works with the supplied credentials
    verify_login(&boot, &account, app, holds).await
}

/// The reason follows the kind of error: no answer, or an answer that the operator cannot use.
fn api_stop(error: &ApiError) -> Stop {
    answer_stop(
        "Houndarr",
        "HoundarrUnreachable",
        "HoundarrUnexpectedResponse",
        error,
    )
}

/// Create the admin account. A later call to this function is safe: it ends in
/// `BootstrapRecoveryRequired` when an account exists that this call did not make.
async fn create_account(
    boot: &HoundarrBootstrap,
    account: &Account,
    app: &ServarrApp,
    holds: &LoginHolds,
) -> Result<(), Stop> {
    check_hold(holds, app, "Houndarr")?;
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
        Err(ApiError::RateLimited { retry_after }) => {
            Err(hold_login(holds, app, "Houndarr", retry_after))
        }
        Err(e) => Err(api_stop(&e)),
    }
}

/// Verify that login works with the supplied credentials.
async fn verify_login(
    boot: &HoundarrBootstrap,
    account: &Account,
    app: &ServarrApp,
    holds: &LoginHolds,
) -> Result<(), Stop> {
    if let Err(held) = check_hold(holds, app, "Houndarr") {
        // The sync shares the hold. Its rate limit says nothing about the account.
        return if ready_before(app) { Ok(()) } else { Err(held) };
    }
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
            Err(hold_login(holds, app, "Houndarr", retry_after))
        }
    }
}

/// Whether the last pass verified the login of the account.
fn ready_before(app: &ServarrApp) -> bool {
    app.status.as_ref().is_some_and(|status| {
        status
            .conditions
            .iter()
            .any(|c| c.condition_type == condition_types::BOOTSTRAP_READY && c.status == "True")
    })
}

#[cfg(test)]
#[path = "houndarr_bootstrap_tests.rs"]
mod tests;
