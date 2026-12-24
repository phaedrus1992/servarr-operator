//! The `Set-Cookie` reader of the Houndarr clients.

/// Extract the plain value of a cookie from raw `Set-Cookie` header values, e.g.
/// `"houndarr_csrf=abc123; Path=/; SameSite=Lax"` -> `"abc123"`.
///
/// The last header of a name wins (RFC 6265), so a later clearing cookie gives `None`.
pub(super) fn extract_cookie_value(set_cookie_headers: &[&str], name: &str) -> Option<String> {
    set_cookie_headers
        .iter()
        .rev()
        .find_map(|header| {
            let (found, rest) = header.split_once('=')?;
            (found.trim() == name).then(|| rest.split(';').next().unwrap_or(""))
        })
        .filter(|value| has_cookie_value(value))
        .map(str::to_string)
}

/// A clearing cookie has an empty value. Python servers send it as two quote characters.
fn has_cookie_value(value: &str) -> bool {
    !value.trim_matches('"').is_empty()
}
