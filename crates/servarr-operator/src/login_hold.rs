//! The apps whose login an app refused for a rate limit (#1045).
//!
//! The wait holds back only the login and the account requests, so the other work of the reconcile runs on time. A
//! restart of the operator forgets the waits, and each app then gets one more attempt.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};

/// The wait of one app: the deadline, and the same time of day as a condition message states it.
#[derive(Debug, Clone)]
pub(crate) struct Hold {
    until: Instant,
    pub(crate) retry_at: String,
}

impl Hold {
    /// The time that is left.
    pub(crate) fn remaining(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }
}

/// The time before which the operator does not log in, by app.
#[derive(Debug, Default)]
pub(crate) struct LoginHolds(Mutex<HashMap<String, Hold>>);

impl LoginHolds {
    /// Hold back the login of `key` for `wait`, and forget each wait that is over.
    pub(crate) fn hold(&self, key: &str, wait: Duration) -> Hold {
        let now = Instant::now();
        // The source of `wait` caps it, so the sums do not overflow.
        let retry_at = chrono::Duration::from_std(wait)
            .ok()
            .and_then(|wait| Utc::now().checked_add_signed(wait))
            .unwrap_or_else(Utc::now)
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        let hold = Hold {
            until: now.checked_add(wait).unwrap_or(now),
            retry_at,
        };
        let mut holds = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        holds.retain(|_, held| held.until > now);
        holds.insert(key.to_owned(), hold.clone());
        hold
    }

    /// Forget the wait of `key`.
    pub(crate) fn forget(&self, key: &str) {
        let mut holds = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        holds.remove(key);
    }

    /// Forget each other wait whose key is equal to `key` up to the last `|`.
    pub(crate) fn forget_others(&self, key: &str) {
        let Some((app, _)) = key.rsplit_once('|') else {
            return;
        };
        let mut holds = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        holds.retain(|held, _| {
            held == key || held.rsplit_once('|').is_none_or(|(other, _)| other != app)
        });
    }

    /// The wait of `key`. `None` when its login can run.
    pub(crate) fn held(&self, key: &str) -> Option<Hold> {
        let holds = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        holds
            .get(key)
            .filter(|hold| hold.until > Instant::now())
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn forget_others_keeps_the_key_and_the_other_apps(
            keys in proptest::collection::hash_set((0..3u8, 0..3u8), 1..8),
            chosen in (0..3u8, 0..3u8),
        ) {
            let name = |(app, account): (u8, u8)| format!("{app}|url|{account}");
            let holds = LoginHolds::default();
            for key in &keys {
                holds.hold(&name(*key), Duration::from_secs(3600));
            }

            holds.forget_others(&name(chosen));
            holds.forget_others(&name(chosen));

            for key in keys {
                let kept = key.0 != chosen.0 || key == chosen;
                prop_assert_eq!(holds.held(&name(key)).is_some(), kept);
            }
        }
    }

    #[test]
    fn a_newer_account_forgets_the_waits_of_the_same_app_only() {
        let holds = LoginHolds::default();
        for key in ["uid|url|a", "uid|url|b", "other|url|a", "no-separator"] {
            holds.hold(key, Duration::from_secs(3600));
        }
        holds.forget_others("uid|url|b");
        holds.forget_others("no-separator");

        assert!(holds.held("uid|url|a").is_none());
        for key in ["uid|url|b", "other|url|a", "no-separator"] {
            assert!(holds.held(key).is_some(), "{key}");
        }
    }

    proptest! {
        #[test]
        fn a_login_is_held_exactly_while_its_last_wait_runs(
            waits in proptest::collection::vec((0..3usize, 0..2u64), 0..8),
        ) {
            let holds = LoginHolds::default();
            let mut last = [0u64; 3];
            for (app, hours) in waits {
                holds.hold(&app.to_string(), Duration::from_secs(hours * 3600));
                last[app] = hours * 3600;
            }

            for (app, wait) in last.into_iter().enumerate() {
                let held = holds.held(&app.to_string());
                prop_assert_eq!(held.is_some(), wait > 0);
                prop_assert!(held.is_none_or(|h| h.remaining() <= Duration::from_secs(wait)));
            }
        }
    }
}
