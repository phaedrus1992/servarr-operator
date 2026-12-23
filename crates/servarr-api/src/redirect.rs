//! The redirect rule for clients that send credentials.
//!
//! reqwest removes only a few standard headers on a cross-host redirect, so an
//! `X-Api-Key` header reaches the new host. A redirect to the same origin is
//! followed, because an app with a URL Base answers `/api` with one. Any other
//! redirect is an error: the generated SDK code reads a bare 3xx as success.

/// The longest redirect chain that is followed.
const MAX_HOPS: usize = 5;
const REFUSED: &str = "redirect refused: the target is not on the configured server";

fn may_follow(previous: &[url::Url], next: &url::Url) -> bool {
    previous.len() <= MAX_HOPS
        && previous
            .first()
            .is_some_and(|first| first.origin() == next.origin())
}

/// The policy for the `reqwest` clients.
pub(crate) fn same_origin() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if may_follow(attempt.previous(), attempt.url()) {
            attempt.follow()
        } else {
            attempt.error(REFUSED)
        }
    })
}

/// The policy for the `reqwest` 0.12 client that the SDK crates use.
pub(crate) fn same_origin_012() -> reqwest012::redirect::Policy {
    reqwest012::redirect::Policy::custom(|attempt| {
        if may_follow(attempt.previous(), attempt.url()) {
            attempt.follow()
        } else {
            attempt.error(REFUSED)
        }
    })
}
