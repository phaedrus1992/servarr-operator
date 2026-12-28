//! How often the operator logs in to check an account.
//!
//! Each login can add a session or a history row to the app, and Jellyfin can disable an
//! account after failed logins. A restart of the operator forgets both waits.

use super::*;
use crate::login_hold::LoginHolds;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use std::time::Duration;

/// The wait after a login that the app answered, and after one that it refused.
const WAIT: Duration = Duration::from_secs(3600);

/// The accounts that logged in.
pub(super) static PASSED: LazyLock<LoginHolds> = LazyLock::new(LoginHolds::default);
/// The accounts that the app refused.
pub(super) static REFUSED: LazyLock<LoginHolds> = LazyLock::new(LoginHolds::default);

/// One account on one app. A changed Secret is another key, so it is checked at once.
pub(super) fn key(app: &ServarrApp, base_url: &str, username: &str, password: &str) -> String {
    let mut hasher = Sha256::new();
    for part in [username, password] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let uid = app.metadata.uid.as_deref().unwrap_or_default();
    format!("{uid}|{base_url}|{}", hex::encode(hasher.finalize()))
}

/// Do not log in with this account for [`WAIT`]. Returns the time of the next attempt.
pub(super) fn wait(holds: &LoginHolds, key: &str) -> String {
    holds.hold(key, WAIT).retry_at
}
