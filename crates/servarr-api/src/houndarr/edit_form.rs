//! Parse and encode the Houndarr instance edit form (#924).
//!
//! Houndarr has no JSON API for instance settings. The operator reads the
//! edit form with `GET /settings/instances/{id}/edit` and writes it back
//! with `POST /settings/instances/{id}`. Both routes were verified against
//! the Houndarr v1.13.3 source (`routes/settings/instances.py`,
//! `templates/partials/instance_form.html`, `templates/_macros/forms.html`):
//!
//! - The edit form has 36 named controls, all unique. The operator models
//!   only the three search-mode booleans (`missing_enabled`,
//!   `cutoff_enabled`, `upgrade_enabled`). Every other control is preserved
//!   as-is, so an update never resets a setting the operator does not model.
//! - A checkbox submits its `value` attribute (`"on"`) only when checked.
//!   The server reads `field == "on"` as true and anything else as false, so
//!   an unchecked box is left out of the body entirely.
//! - `api_key` accepts the sentinel `__UNCHANGED__` to keep the stored key
//!   (`services/instance_submit.py`). The operator never sends a real key.
//! - `connection_verified` must be `"true"`, or the server rejects the save
//!   with 422 ("Test connection successfully before saving changes.").
//! - The form posts to `/settings/instances/{id}` through the HTMX `hx-post`
//!   attribute. A form that posts somewhere else is not the expected form.
//!
//! This module never logs a form payload, an API key, a password, a cookie,
//! or a CSRF value (design #794).

use scraper::{ElementRef, Html, Selector};

use crate::client::ApiError;

/// The sentinel the edit form uses for "keep the stored API key".
const API_KEY_UNCHANGED: &str = "__UNCHANGED__";

/// The three search-mode booleans the operator manages (#924).
///
/// Batch size, hourly cap, and Sonarr search mode are deferred optional
/// scope (design #794), so the update path changes only these three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchModeFlags {
    /// The missing-item search pass.
    pub missing: bool,
    /// The cutoff search pass.
    pub cutoff: bool,
    /// The upgrade search pass.
    pub upgrade: bool,
}

/// A parsed and validated Houndarr instance edit form.
#[derive(Debug, Clone)]
pub struct InstanceForm {
    /// The instance the form edits, from the hidden `instance_id` field.
    instance_id: i64,
    /// The name, type, and URL the form reports.
    name: String,
    kind: String,
    url: String,
    /// The three search modes the form currently reports.
    modes: SearchModeFlags,
    /// Every submitted control in document order, as (name, value).
    /// A checked checkbox carries its value; an unchecked one is absent.
    controls: Vec<(String, String)>,
}

impl InstanceForm {
    /// The instance the form edits.
    #[must_use]
    pub fn instance_id(&self) -> i64 {
        self.instance_id
    }

    /// The name, type, and URL the form reports.
    #[must_use]
    pub fn identity(&self) -> (&str, &str, &str) {
        (&self.name, &self.kind, &self.url)
    }

    /// The three search modes the form currently reports.
    #[must_use]
    pub fn modes(&self) -> SearchModeFlags {
        self.modes
    }

    /// Build the POST body that changes only the three search modes.
    ///
    /// Every unmodeled control is preserved as the form reports it. The API
    /// key is forced to the unchanged sentinel, so the stored key survives
    /// and no key crosses the wire. `connection_verified` is forced to
    /// `"true"`, because the server rejects a save without it. A mode the
    /// caller wants on is sent as `"on"`; a mode the caller wants off is left
    /// out, which the server reads as false.
    ///
    /// A mode the form reports as off is not a submitted control, so the body
    /// adds the field when the caller wants it on. Without this, a mode that
    /// is off could never be turned on.
    #[must_use]
    pub fn update_body(&self, desired: SearchModeFlags) -> Vec<(String, String)> {
        let owned = [
            ("missing_enabled", desired.missing),
            ("cutoff_enabled", desired.cutoff),
            ("upgrade_enabled", desired.upgrade),
        ];
        let mut body: Vec<(String, String)> = self
            .controls
            .iter()
            .filter_map(|(name, value)| {
                let mode = owned.iter().find(|(mode_name, _)| mode_name == name);
                if let Some((_, on)) = mode {
                    return on.then(|| (name.clone(), "on".to_string()));
                }
                match name.as_str() {
                    "api_key" => Some((name.clone(), API_KEY_UNCHANGED.to_string())),
                    "connection_verified" => Some((name.clone(), "true".to_string())),
                    _ => Some((name.clone(), value.clone())),
                }
            })
            .collect();
        // An unchecked checkbox is absent from the controls, so a desired-on
        // mode that the form reports as off needs the field added here.
        for (name, on) in owned {
            if on && !has_control(&self.controls, name) {
                body.push((name.to_string(), "on".to_string()));
            }
        }
        body
    }
}

/// Parse and validate the edit-form HTML for the instance `expected_id`.
///
/// # Errors
///
/// Returns [`ApiError::UnexpectedPage`] when the page holds no edit form,
/// the form posts to an unexpected URL, the hidden `instance_id` disagrees,
/// a control name repeats, or a required control is missing. The message
/// names a missing required control, and it never holds page content.
pub fn parse_edit_form(html: &str, expected_id: i64) -> Result<InstanceForm, ApiError> {
    let document = Html::parse_document(html);
    let form = edit_form(&document, expected_id)?;

    let mut controls: Vec<(String, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for control in form.select(&control_selector()?) {
        let Some(name) = control.value().attr("name") else {
            continue;
        };
        let Some(value) = control_value(&control) else {
            continue;
        };
        if !seen.insert(name) {
            return Err(unexpected_form("a control name appears twice"));
        }
        controls.push((name.to_string(), value));
    }

    require_controls(&controls)?;
    let modes = SearchModeFlags {
        missing: has_control(&controls, "missing_enabled"),
        cutoff: has_control(&controls, "cutoff_enabled"),
        upgrade: has_control(&controls, "upgrade_enabled"),
    };
    let (name, kind, url) = (
        control_value_of(&controls, "name"),
        control_value_of(&controls, "type"),
        control_value_of(&controls, "url"),
    );
    let instance_id = controls
        .iter()
        .find(|(n, _)| n == "instance_id")
        .map(|(_, v)| v.parse::<i64>())
        .transpose()
        .map_err(|_| unexpected_form("the hidden instance_id is not a number"))?
        .unwrap_or(expected_id);
    if instance_id != expected_id {
        return Err(unexpected_form(
            "the hidden instance_id disagrees with the URL",
        ));
    }

    Ok(InstanceForm {
        instance_id,
        name,
        kind,
        url,
        modes,
        controls,
    })
}

/// The controls that must appear in the parsed set.
///
/// The three mode checkboxes are absent from this list: an unchecked checkbox
/// is not a submitted control, so a mode that is off is legitimately missing.
/// The operator reads the three modes from control presence, not from this
/// list.
const REQUIRED_CONTROLS: &[&str] = &["name", "type", "url", "api_key", "connection_verified"];

fn unexpected_form(detail: &str) -> ApiError {
    ApiError::UnexpectedPage(format!(
        "the Houndarr edit form is not the expected form: {detail}"
    ))
}

fn has_control(controls: &[(String, String)], name: &str) -> bool {
    controls.iter().any(|(n, _)| n == name)
}

fn control_value_of(controls: &[(String, String)], name: &str) -> String {
    controls
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn require_controls(controls: &[(String, String)]) -> Result<(), ApiError> {
    for required in REQUIRED_CONTROLS {
        if !has_control(controls, required) {
            return Err(unexpected_form(&format!(
                "the control \"{required}\" is missing"
            )));
        }
    }
    Ok(())
}

fn control_selector() -> Result<Selector, ApiError> {
    Selector::parse("input, select, textarea").map_err(|error| ApiError::OperationFailed {
        message: format!("the edit-form control selector is invalid: {error}"),
    })
}

fn option_selector() -> Result<Selector, ApiError> {
    Selector::parse("option").map_err(|error| ApiError::OperationFailed {
        message: format!("the edit-form option selector is invalid: {error}"),
    })
}

/// The single edit form on the page, checked against the expected instance.
fn edit_form<'a>(document: &'a Html, expected_id: i64) -> Result<ElementRef<'a>, ApiError> {
    let selector = Selector::parse("form[data-form-mode='edit']").map_err(|error| {
        ApiError::OperationFailed {
            message: format!("the edit-form selector is invalid: {error}"),
        }
    })?;
    let forms: Vec<ElementRef<'a>> = document.select(&selector).collect();
    let [form] = forms.as_slice() else {
        return Err(unexpected_form(&format!(
            "the page holds {} edit forms, expected one",
            forms.len()
        )));
    };
    let expected_post = format!("/settings/instances/{expected_id}");
    let post = form.value().attr("hx-post").unwrap_or("");
    if post != expected_post {
        return Err(unexpected_form("the form posts to an unexpected URL"));
    }
    Ok(*form)
}

/// The value a control submits, or `None` when the browser would not submit it.
///
/// An unchecked checkbox or radio is not submitted. A button is not a data
/// field. A select submits its selected option, or its first option when none
/// is marked selected, which is what a browser does.
fn control_value(control: &ElementRef<'_>) -> Option<String> {
    match control.value().name() {
        "input" => input_value(control),
        "select" => select_value(control),
        "textarea" => Some(control.text().collect::<String>()),
        _ => None,
    }
}

fn input_value(control: &ElementRef<'_>) -> Option<String> {
    match control.attr("type").unwrap_or("text") {
        "checkbox" | "radio" => {
            if control.attr("checked").is_some() {
                Some(control.attr("value").unwrap_or("on").to_string())
            } else {
                None
            }
        }
        "submit" | "button" | "reset" | "image" => None,
        _ => Some(control.attr("value").unwrap_or("").to_string()),
    }
}

fn select_value(control: &ElementRef<'_>) -> Option<String> {
    let options = option_selector().ok()?;
    let mut first = None;
    for option in control.select(&options) {
        let value = option_value(&option);
        if option.attr("selected").is_some() {
            return value;
        }
        if first.is_none() {
            first = value;
        }
    }
    first
}

/// The value an option submits: its `value` attribute, or its text content with the
/// white space stripped and collapsed when the attribute is absent (HTML spec).
fn option_value(option: &ElementRef<'_>) -> Option<String> {
    match option.attr("value") {
        Some(value) => Some(value.to_string()),
        None => {
            let text = option.text().collect::<String>();
            Some(text.split_ascii_whitespace().collect::<Vec<_>>().join(" "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal edit form that matches the Houndarr v1.13.3 shape: the three
    /// checkboxes, the connection fields, and a few unmodeled controls.
    fn form_html(missing: bool, cutoff: bool, upgrade: bool) -> String {
        let checkbox = |name: &str, checked: bool| {
            if checked {
                format!(r#"<input type="checkbox" name="{name}" value="on" checked />"#)
            } else {
                format!(r#"<input type="checkbox" name="{name}" value="on" />"#)
            }
        };
        format!(
            r##"<div id="edit-instance-form-shell-7">
  <form id="edit-form-7" data-form-mode="edit" data-instance-name="My Sonarr"
        hx-post="/settings/instances/7" hx-target="#instance-row-7" hx-swap="outerHTML">
    <input type="hidden" id="instance-connection-verified" name="connection_verified" value="false" />
    <input id="f-name" name="name" type="text" required value="My Sonarr" />
    <select id="f-type" name="type" required>
      <option value="radarr">Radarr</option>
      <option value="sonarr" selected>Sonarr</option>
    </select>
    <input id="f-url" name="url" type="url" required value="http://sonarr:8989" />
    <input id="f-api-key" name="api_key" type="password" required value="__UNCHANGED__" />
    {}
    {}
    {}
    <input type="number" name="batch_size" value="10" />
    <input type="number" name="hourly_cap" value="4" />
    <select name="search_order">
      <option value="release">Release</option>
      <option value="quality">Quality</option>
    </select>
    <input type="hidden" name="instance_id" value="7" />
    <button type="button" id="instance-test-connection-btn">Test Connection</button>
    <button id="instance-submit-btn" type="submit">Save Changes</button>
  </form>
</div>"##,
            checkbox("missing_enabled", missing),
            checkbox("cutoff_enabled", cutoff),
            checkbox("upgrade_enabled", upgrade),
        )
    }

    #[test]
    fn reads_the_three_modes_from_the_checkboxes() {
        let all_on = parse_edit_form(&form_html(true, true, true), 7).expect("form");
        assert_eq!(
            all_on.modes(),
            SearchModeFlags {
                missing: true,
                cutoff: true,
                upgrade: true
            }
        );

        let all_off = parse_edit_form(&form_html(false, false, false), 7).expect("form");
        assert_eq!(all_off.modes(), SearchModeFlags::default());

        let mixed = parse_edit_form(&form_html(true, false, true), 7).expect("form");
        assert_eq!(
            mixed.modes(),
            SearchModeFlags {
                missing: true,
                cutoff: false,
                upgrade: true
            }
        );
    }

    #[test]
    fn reads_the_identity_from_the_form() {
        let form = parse_edit_form(&form_html(true, true, true), 7).expect("form");
        assert_eq!(form.instance_id(), 7);
        assert_eq!(
            form.identity(),
            ("My Sonarr", "sonarr", "http://sonarr:8989")
        );
    }

    #[test]
    fn the_update_body_changes_only_the_three_modes() {
        // Start from a form with all three modes on, so every mode field is a
        // submitted control and the update can turn each one on or off.
        let form = parse_edit_form(&form_html(true, true, true), 7).expect("form");
        let body = form.update_body(SearchModeFlags {
            missing: true,
            cutoff: false,
            upgrade: true,
        });

        // The two modes the caller wants on are present; the one it wants off
        // is left out, which the server reads as false.
        assert!(body.contains(&("missing_enabled".to_string(), "on".to_string())));
        assert!(body.contains(&("upgrade_enabled".to_string(), "on".to_string())));
        assert!(!body.iter().any(|(n, _)| n == "cutoff_enabled"));

        // The API key stays the sentinel and the connection flag is forced on.
        assert!(body.contains(&("api_key".to_string(), API_KEY_UNCHANGED.to_string())));
        assert!(body.contains(&("connection_verified".to_string(), "true".to_string())));

        // An unmodeled control keeps the value the form reported.
        assert!(body.contains(&("batch_size".to_string(), "10".to_string())));
        assert!(body.contains(&("hourly_cap".to_string(), "4".to_string())));
        assert!(body.contains(&("search_order".to_string(), "release".to_string())));
        assert!(body.contains(&("instance_id".to_string(), "7".to_string())));
    }

    #[test]
    fn the_update_body_sends_an_empty_option_as_an_empty_value() {
        let html = form_html(true, true, true).replace(
            r#"<option value="release">Release</option>"#,
            "<option selected></option>",
        );
        let body = parse_edit_form(&html, 7)
            .expect("form")
            .update_body(SearchModeFlags::default());

        assert!(
            body.contains(&("search_order".to_string(), String::new())),
            "{body:?}"
        );
    }

    #[test]
    fn the_update_body_can_turn_every_mode_off() {
        let form = parse_edit_form(&form_html(true, true, true), 7).expect("form");
        let body = form.update_body(SearchModeFlags::default());
        for mode in ["missing_enabled", "cutoff_enabled", "upgrade_enabled"] {
            assert!(!body.iter().any(|(n, _)| n == mode), "{body:?}");
        }
    }

    #[test]
    fn the_update_body_never_sends_a_real_api_key() {
        // A form that leaked the stored key must still send only the sentinel.
        let leaked = form_html(true, true, true).replace("__UNCHANGED__", "leaked-key");
        let form = parse_edit_form(&leaked, 7).expect("form");
        let body = form.update_body(SearchModeFlags::default());
        assert!(body.contains(&("api_key".to_string(), API_KEY_UNCHANGED.to_string())));
        assert!(!body.iter().any(|(_, v)| v == "leaked-key"));
    }

    #[test]
    fn a_form_that_posts_elsewhere_is_refused() {
        let wrong =
            form_html(true, true, true).replace("/settings/instances/7", "/settings/instances/8");
        let error = parse_edit_form(&wrong, 7).expect_err("refused");
        assert!(error.to_string().contains("unexpected URL"));
    }

    #[test]
    fn a_disagreeing_hidden_instance_id_is_refused() {
        let wrong = form_html(true, true, true).replace(r#"value="7""#, r#"value="9""#);
        let error = parse_edit_form(&wrong, 7).expect_err("refused");
        assert!(error.to_string().contains("instance_id disagrees"));
    }

    #[test]
    fn a_missing_required_control_is_refused() {
        let missing = form_html(true, true, true).replace(
            r#"<input id="f-url" name="url" type="url" required value="http://sonarr:8989" />"#,
            "",
        );
        let error = parse_edit_form(&missing, 7).expect_err("refused");
        assert!(error.to_string().contains("\"url\" is missing"));
    }

    #[test]
    fn a_duplicate_control_is_refused() {
        let duplicate = form_html(true, true, true).replace(
            r#"<input type="number" name="hourly_cap" value="4" />"#,
            r#"<input type="number" name="hourly_cap" value="4" /><input type="number" name="hourly_cap" value="99" />"#,
        );
        let error = parse_edit_form(&duplicate, 7).expect_err("refused");
        assert!(error.to_string().contains("appears twice"));
    }

    #[test]
    fn a_page_with_no_edit_form_is_refused() {
        let error = parse_edit_form("<div><form data-form-mode=\"add\"></form></div>", 7)
            .expect_err("refused");
        assert!(error.to_string().contains("0 edit forms"));
    }

    #[test]
    fn an_unchecked_checkbox_is_not_a_control_value() {
        // The parser only records submitted controls, so an unchecked box is
        // absent from the controls and reads as false.
        let form = parse_edit_form(&form_html(false, true, false), 7).expect("form");
        assert!(!form.controls.iter().any(|(n, _)| n == "missing_enabled"));
        assert!(form.controls.iter().any(|(n, _)| n == "cutoff_enabled"));
    }

    #[test]
    fn a_select_option_without_a_value_submits_its_text() {
        // HTML: an option with no value attribute submits its text content.
        let html = form_html(true, true, true).replace(
            r#"<select name="search_order">
      <option value="release">Release</option>
      <option value="quality">Quality</option>
    </select>"#,
            r#"<select name="search_order">
      <option>Release</option>
      <option>Quality</option>
    </select>"#,
        );
        let form = parse_edit_form(&html, 7).expect("form");
        assert!(
            form.controls
                .iter()
                .any(|(n, v)| n == "search_order" && v == "Release")
        );
    }

    proptest::proptest! {
        #[test]
        fn any_page_gives_a_result(html in ".{0,200}", id in proptest::num::i64::ANY) {
            let _ = parse_edit_form(&html, id);
        }

        #[test]
        fn the_modes_survive_the_parse(
            missing: bool,
            cutoff: bool,
            upgrade: bool,
        ) {
            let form = parse_edit_form(&form_html(missing, cutoff, upgrade), 7).expect("form");
            let expected = SearchModeFlags { missing, cutoff, upgrade };
            proptest::prop_assert_eq!(form.modes(), expected);
        }
    }

    #[test]
    fn an_empty_option_without_a_value_submits_an_empty_string() {
        let html = scraper::Html::parse_fragment("<select><option></option></select>");
        let selector = scraper::Selector::parse("option").expect("selector");
        let option = html.select(&selector).next().expect("option");
        assert_eq!(option_value(&option).as_deref(), Some(""));
    }
}

#[cfg(test)]
mod option_text_properties {
    use super::*;
    use proptest::prelude::*;

    fn selected_value(option: &str) -> Option<String> {
        let html = Html::parse_fragment(&format!("<select><option>a</option>{option}</select>"));
        let selector = Selector::parse("select").expect("selector");
        select_value(&html.select(&selector).next().expect("select"))
    }

    proptest! {
        #[test]
        fn text_is_stripped_and_collapsed(
            words in proptest::collection::vec("[a-z]{1,6}", 1..4),
            gap in "[ \t\n]{1,3}",
        ) {
            let text = format!("{gap}{}{gap}", words.join(&gap));
            let value = selected_value(&format!("<option selected>{text}</option>"));
            prop_assert_eq!(value, Some(words.join(" ")));
        }

        #[test]
        fn a_value_attribute_wins_over_the_text(value in "[a-z ]{0,8}", text in "[a-z ]{0,8}") {
            let option = format!("<option selected value=\"{value}\">{text}</option>");
            prop_assert_eq!(selected_value(&option), Some(value));
        }
    }
}
