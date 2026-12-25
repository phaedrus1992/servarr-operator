//! The redirect rule for clients that send credentials.
//!
//! reqwest removes only a few standard headers on a cross-host redirect, so an
//! `X-Api-Key` header reaches the new host. A 307 or 308 to the same origin is
//! followed, because an app with a URL Base answers `/api` with one. A 301, 302,
//! or 303 is refused: reqwest turns a 303, and a 301 or 302 of a POST, into a GET,
//! so a write is lost.
//! A refusal is an error: the generated SDK code reads a bare 3xx as success.

/// The longest redirect chain that is followed.
const MAX_HOPS: usize = 5;
const OTHER_SERVER: &str = "redirect refused: the target is not on the configured server";
const TOO_MANY: &str = "redirect refused: more than 5 redirects";
const CHANGES_METHOD: &str = "redirect refused: only 307 and 308 keep the request method";

/// The reason that the policy gave. Only the texts of this module are returned.
pub(crate) fn reason_of(error: &(dyn std::error::Error + 'static)) -> &'static str {
    std::iter::successors(error.source(), |cause| (*cause).source())
        .find_map(|cause| {
            let cause = cause.to_string();
            [OTHER_SERVER, TOO_MANY, CHANGES_METHOD]
                .into_iter()
                .find(|reason| cause == *reason)
        })
        .unwrap_or(crate::client::REDIRECT_REFUSED)
}

fn check(status: u16, previous: &[url::Url], next: &url::Url) -> Result<(), &'static str> {
    if !previous
        .first()
        .is_some_and(|first| first.origin() == next.origin())
    {
        Err(OTHER_SERVER)
    } else if !matches!(status, 307 | 308) {
        Err(CHANGES_METHOD)
    } else if previous.len() > MAX_HOPS {
        Err(TOO_MANY)
    } else {
        Ok(())
    }
}

/// The policy for the `reqwest` clients.
pub(crate) fn same_origin() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match check(attempt.status().as_u16(), attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

/// The policy for the `reqwest` 0.12 client that the SDK crates use.
pub(crate) fn same_origin_012() -> reqwest012::redirect::Policy {
    reqwest012::redirect::Policy::custom(|attempt| {
        match check(attempt.status().as_u16(), attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

#[cfg(test)]
#[path = "redirect_tests.rs"]
mod tests;
