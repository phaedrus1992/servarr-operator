//! The requeue wait of the account bootstraps (Houndarr and Cleanuparr).

use std::time::Duration;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requeue_after_takes_the_shortest_retry_up_to_the_cap() {
        let secs = std::time::Duration::from_secs;
        assert_eq!(requeue_after(secs(300), [None, None]), secs(300));
        assert_eq!(
            requeue_after(secs(300), [Some(secs(15)), Some(secs(900))]),
            secs(15)
        );
        assert_eq!(requeue_after(secs(300), [None, Some(secs(900))]), secs(900));
        assert_eq!(
            requeue_after(secs(300), [Some(secs(86400)), None]),
            secs(3600)
        );
    }
}
