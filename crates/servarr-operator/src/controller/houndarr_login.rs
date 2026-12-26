//! The login of the Houndarr sync. It shares the rate limit wait of the bootstrap (#1045).

use servarr_api::{ApiError, HoundarrClient, TenantSafeMessage};
use servarr_crds::ServarrApp;

use super::bootstrap_common::{check_hold, hold_login};
use crate::login_hold::LoginHolds;

/// Where the sync logs in, and the waits that can hold that login back.
pub(super) struct Reach<'a> {
    /// The address that a test uses in place of the Service.
    pub(super) url: Option<&'a str>,
    pub(super) holds: &'a LoginHolds,
}

/// Log in to Houndarr, unless a rate limit still holds the login of `app`.
pub(super) async fn login(
    app: &ServarrApp,
    holds: &LoginHolds,
    url: &str,
    [username, password]: &[String; 2],
) -> Result<HoundarrClient, TenantSafeMessage> {
    check_hold(holds, app, "Houndarr").map_err(|stop| stop.message)?;
    HoundarrClient::new(url, username, password)
        .await
        .map_err(|e| match e {
            ApiError::RateLimited { retry_after } => {
                hold_login(holds, app, "Houndarr", retry_after).message
            }
            e => {
                TenantSafeMessage::new(format!("failed to log in to Houndarr: {}", e.log_summary()))
            }
        })
}
