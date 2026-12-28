//! Which admin accounts Bazarr can store.

use regex::Regex;
use std::sync::LazyLock;

/// The form values that Bazarr reads as a boolean or as no value (#1159, #1163).
const CONVERTED: [&str; 5] = ["true", "false", "None", "null", "undefined"];

/// Whether Bazarr stores another account than this one, so that no login opens it.
pub(super) fn bazarr_changes(username: &str, password: &str) -> bool {
    CONVERTED.contains(&username) || CONVERTED.contains(&password) || is_rewritten_number(username)
}

/// Bazarr casts the user name with Python `int()`, so `007` and `1_000` lose their form.
/// The password is one of the values that Bazarr keeps as text.
fn is_rewritten_number(value: &str) -> bool {
    // What `int()` reads: a sign, decimal digits of any script, one `_` between digits.
    static READS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^\s*[+-]?\p{Nd}+(_\p{Nd}+)*\s*$").ok());
    // What `str()` writes back.
    static WRITES: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^(0|-?[1-9][0-9]*)$").ok());
    let matches = |regex: &LazyLock<Option<Regex>>| regex.as_ref().map(|r| r.is_match(value));
    matches(&READS) == Some(true) && matches(&WRITES) == Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_bazarr_converts_is_refused() {
        for value in ["true", "false", "None", "null", "undefined"] {
            assert!(bazarr_changes(value, "secret"), "{value}");
            assert!(bazarr_changes("admin", value), "{value}");
        }
    }

    #[test]
    fn a_number_that_bazarr_rewrites_is_refused_as_a_user_name_only() {
        for value in ["007", "+7", "1_000", "-0", "-007", " 7", "7\n", "00"] {
            assert!(bazarr_changes(value, "secret"), "{value:?}");
            assert!(!bazarr_changes("admin", value), "{value:?}");
        }
    }

    #[test]
    fn a_value_that_bazarr_keeps_is_accepted() {
        for value in [
            "²", "½", "True", "NULL", "yes", "on", "~", "1.5", "-1", "0", "12345678", "_1", "1__0",
            "a1",
        ] {
            assert!(!bazarr_changes(value, value), "{value}");
        }
    }

    #[test]
    fn a_number_in_another_script_is_refused() {
        assert!(bazarr_changes("\u{661}\u{662}", "secret"));
    }

    proptest::proptest! {
        #[test]
        fn a_canonical_integer_is_accepted(number in proptest::num::i64::ANY) {
            proptest::prop_assert!(!bazarr_changes(&number.to_string(), "secret"));
        }

        #[test]
        fn another_form_of_an_integer_is_refused(number in 1..i64::MAX, form in 0..4_u8) {
            let text = match form {
                0 => format!("0{number}"),
                1 => format!("+{number}"),
                2 => format!(" {number}"),
                _ => format!("{number}_0"),
            };
            proptest::prop_assert!(bazarr_changes(&text, "secret"), "{text:?}");
        }

        #[test]
        fn any_text_is_judged_without_a_panic(value in ".*") {
            let _ = bazarr_changes(&value, &value);
        }
    }
}
