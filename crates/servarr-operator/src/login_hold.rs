//! The apps whose login an app refused for a rate limit (#1045).
//!
//! The wait holds back only the login, so the other work of the reconcile runs on time. A
//! restart of the operator forgets the waits, and each app then gets one more attempt.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The time before which the operator does not log in, by app UID.
#[derive(Debug, Default)]
pub(crate) struct LoginHolds(Mutex<HashMap<String, Instant>>);

impl LoginHolds {
    /// Hold back the login of `uid` for `wait`, and forget each wait that is over.
    pub(crate) fn hold(&self, uid: &str, wait: Duration) {
        let now = Instant::now();
        let mut holds = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        holds.retain(|_, until| *until > now);
        if let Some(until) = now.checked_add(wait) {
            holds.insert(uid.to_owned(), until);
        }
    }

    /// How long the login of `uid` still waits. `None` when it can run.
    pub(crate) fn remaining(&self, uid: &str) -> Option<Duration> {
        let holds = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        holds
            .get(uid)
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .filter(|wait| !wait.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_lasts_for_its_wait_and_only_for_its_app() {
        let holds = LoginHolds::default();

        holds.hold("a", Duration::from_secs(900));
        holds.hold("over", Duration::ZERO);

        let wait = holds.remaining("a").expect("held");
        assert!(wait > Duration::from_secs(890) && wait <= Duration::from_secs(900));
        assert_eq!(holds.remaining("over"), None);
        assert_eq!(holds.remaining("b"), None);
    }
}
