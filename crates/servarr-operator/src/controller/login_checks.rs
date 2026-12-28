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
    // The length keeps two accounts apart whatever characters they hold.
    let digest = Sha256::digest(format!("{}:{username}{password}", username.len()));
    let uid = app.metadata.uid.as_deref().unwrap_or_default();
    format!("{uid}|{base_url}|{}", hex::encode(digest))
}

/// Forget the waits of the earlier accounts of this app. The app can hold another one now,
/// so a change back to an earlier account is a new check.
pub(super) fn forget_other_accounts(key: &str) {
    PASSED.forget_others(key);
    REFUSED.forget_others(key);
}

/// Do not log in with this account for [`WAIT`]. Returns the time of the next attempt.
pub(super) fn wait(holds: &LoginHolds, key: &str) -> String {
    holds.hold(key, WAIT).retry_at
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_nul_in_a_name_does_not_join_two_accounts() {
        let app: ServarrApp = ServarrApp::new("app", Default::default());
        assert_ne!(key(&app, "url", "a\0b", "c"), key(&app, "url", "a", "b\0c"));
    }

    proptest! {
        #[test]
        fn two_accounts_share_a_key_only_when_they_are_equal(
            first in ("[a:0\u{0}]{0,4}", "[a:0\u{0}]{0,4}"),
            second in ("[a:0\u{0}]{0,4}", "[a:0\u{0}]{0,4}"),
        ) {
            let app: ServarrApp = ServarrApp::new("app", Default::default());
            let of = |(user, password): &(String, String)| key(&app, "url", user, password);
            prop_assert_eq!(of(&first) == of(&second), first == second);
        }
    }
}
