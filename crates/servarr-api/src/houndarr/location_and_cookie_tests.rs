//! Tests of the `Location` and `Set-Cookie` readers.

use super::*;

#[test]
fn a_relative_location_ignores_the_query_and_fragment() {
    assert!(location_is_path("/login?next=/x", "/login"));
    assert!(location_is_path("/login#top", "/login"));
    assert!(!location_is_path("/a?next=/login", "/login"));
}

proptest::proptest! {
    #[test]
    fn a_location_matches_on_its_path_only(
        path in "/[a-z]{1,8}(/[a-z]{1,8}){0,2}",
        tail in "([?#][a-z=/]{0,12})?",
    ) {
        let relative = format!("{path}{tail}");
        proptest::prop_assert!(location_is_path(&relative, &path));
        let absolute = format!("http://houndarr:8877{path}{tail}");
        proptest::prop_assert!(location_is_path(&absolute, &path));
        let longer = format!("{path}x{tail}");
        proptest::prop_assert!(!location_is_path(&longer, &path));
    }

    #[test]
    fn a_cookie_is_a_session_only_with_a_value_inside_the_quotes(
        value in "[a-zA-Z0-9._~-]{0,20}",
        quoted: bool,
    ) {
        let sent = if quoted { format!("\"{value}\"") } else { value.clone() };
        let header = format!("houndarr_session={sent}; Path=/");
        let extracted = extract_cookie_value(&[header.as_str()], "houndarr_session");
        proptest::prop_assert_eq!(extracted, (!value.is_empty()).then_some(sent));
    }
}

#[test]
fn a_quoted_empty_cookie_is_no_session() {
    let headers = [r#"houndarr_session=""; Max-Age=0"#];
    assert_eq!(extract_cookie_value(&headers, "houndarr_session"), None);
}
