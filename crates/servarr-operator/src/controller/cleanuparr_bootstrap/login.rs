//! The login that gives the API key of the account.

use super::*;

pub(super) async fn login_for_key(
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
