//! The `Retry-After` header of a login route.

use std::time::Duration;

/// A `Retry-After` value larger than this is not a plausible lockout time.
const MAX_RETRY_AFTER_SECS: u64 = 86_400;

/// The wait that the answer of `server` asks for. `None` without a usable header.
pub(crate) fn retry_after(response: &reqwest::Response, server: &str) -> Option<Duration> {
    let value = response.headers().get(reqwest::header::RETRY_AFTER)?;
    let parsed = value.to_str().ok().and_then(parse_retry_after);
    if parsed.is_none() {
        tracing::debug!(
            server,
            "the Retry-After header is not a usable number of seconds"
        );
    }
    parsed
}

/// Read the seconds form of `Retry-After`. The date form is not supported.
fn parse_retry_after(text: &str) -> Option<Duration> {
    let text = text.trim();
    // RFC 9110 delay-seconds is digits only, and `u64::from_str` also takes a `+`.
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secs: u64 = text.parse().ok()?;
    (secs <= MAX_RETRY_AFTER_SECS).then(|| Duration::from_secs(secs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_signed_value_is_not_delay_seconds() {
        assert_eq!(parse_retry_after("+5"), None);
        assert_eq!(parse_retry_after("-5"), None);
        assert_eq!(parse_retry_after(" 5 "), Some(Duration::from_secs(5)));
    }

    proptest! {
        #[test]
        fn a_value_with_a_non_digit_is_refused(
            text in "[0-9]{0,3}[^0-9 \t\r\n]{1}[0-9]{0,3}",
        ) {
            prop_assume!(text.trim().bytes().any(|b| !b.is_ascii_digit()));
            prop_assert_eq!(parse_retry_after(&text), None);
        }

        #[test]
        fn a_sign_is_always_refused(secs: u64) {
            prop_assert_eq!(parse_retry_after(&format!("+{secs}")), None);
        }

        #[test]
        fn never_panics_and_never_exceeds_the_cap(text in ".{0,40}") {
            if let Some(d) = parse_retry_after(&text) {
                prop_assert!(d.as_secs() <= MAX_RETRY_AFTER_SECS);
            }
        }

        #[test]
        fn reads_every_number_within_the_cap(
            n in 0u64..=MAX_RETRY_AFTER_SECS,
            lead in "[ \t]{0,3}",
            trail in "[ \t]{0,3}",
        ) {
            let parsed = parse_retry_after(&format!("{lead}{n}{trail}"));
            prop_assert_eq!(parsed, Some(Duration::from_secs(n)));
        }

        #[test]
        fn refuses_every_number_above_the_cap(n in (MAX_RETRY_AFTER_SECS + 1)..=u64::MAX) {
            prop_assert_eq!(parse_retry_after(&n.to_string()), None);
        }
    }
}
