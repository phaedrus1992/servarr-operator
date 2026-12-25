//! Validation for the cleanup rule types (#980).
//!
//! Cleanuparr parses size and speed strings with `ByteSize.TryParse`
//! (Cleanuparr.Domain/Entities/ByteSize.cs). It accepts only a decimal number
//! followed by KB, MB, or GB, case-insensitive. TB, KiB, bare numbers, and
//! other text are rejected with HTTP 400. The webhook check below matches that
//! shape so a bad value fails at admission, not on every reconcile.

use crate::v1alpha1::cleanuparr_config::check_directory;
use std::collections::BTreeSet;

use super::{
    CleanuparrArrStrikes, CleanuparrDownloadCleaner, CleanuparrFailedImport, CleanuparrPatternMode,
    CleanuparrQueueCleaner, CleanuparrSeedingRule, MAX_ENTRIES, MAX_TEXT, MIN_STRIKES,
};

impl CleanuparrQueueCleaner {
    /// Check the settings. Returns one sentence for each problem.
    #[must_use]
    pub(crate) fn validate(&self, label: &str) -> Vec<String> {
        let mut errors = Vec::new();
        errors.extend(
            self.failed_import
                .validate(&format!("{label}.failedImport")),
        );
        if let Some(why) = strikes_problem(self.downloading_metadata_max_strikes, true) {
            errors.push(format!("{label}.downloadingMetadataMaxStrikes {why}"));
        }
        let stall = self.stall_rules_or_default();
        let slow = self.slow_rules_or_default();
        if stall.len() > MAX_ENTRIES || slow.len() > MAX_ENTRIES {
            errors.push(format!(
                "{label}: at most {MAX_ENTRIES} stall rules and slow rules"
            ));
        }
        let mut names = BTreeSet::new();
        for (index, rule) in stall.iter().enumerate() {
            let at = format!("{label}.stallRules[{index}]");
            errors.extend(rule_common(
                &at,
                &rule.name,
                rule.max_strikes,
                rule.min_completion_percentage,
                rule.max_completion_percentage,
                &mut names,
            ));
            errors.extend(text_problem(
                &at,
                "minimumProgress",
                rule.minimum_progress.as_deref(),
            ));
            errors.extend(size_format_problem(
                &at,
                "minimumProgress",
                rule.minimum_progress.as_deref(),
            ));
        }
        let mut names = BTreeSet::new();
        for (index, rule) in slow.iter().enumerate() {
            let at = format!("{label}.slowRules[{index}]");
            errors.extend(rule_common(
                &at,
                &rule.name,
                rule.max_strikes,
                rule.min_completion_percentage,
                rule.max_completion_percentage,
                &mut names,
            ));
            errors.extend(text_problem(&at, "minSpeed", Some(&rule.min_speed)));
            errors.extend(size_format_problem(&at, "minSpeed", Some(&rule.min_speed)));
            errors.extend(text_problem(
                &at,
                "ignoreAboveSize",
                rule.ignore_above_size.as_deref(),
            ));
            errors.extend(size_format_problem(
                &at,
                "ignoreAboveSize",
                rule.ignore_above_size.as_deref(),
            ));
            if !rule.max_time_hours.is_finite() || rule.max_time_hours < 0.0 {
                errors.push(format!("{at}.maxTimeHours must be 0 or more"));
            } else if rule.min_speed.trim().is_empty() && rule.max_time_hours == 0.0 {
                errors.push(format!("{at} needs minSpeed or maxTimeHours"));
            }
        }
        errors
    }
}

impl CleanuparrFailedImport {
    pub(super) fn validate(&self, label: &str) -> Vec<String> {
        let mut errors = Vec::new();
        if let Some(why) = strikes_problem(self.max_strikes, true) {
            errors.push(format!("{label}.maxStrikes {why}"));
        }
        if self.max_strikes > 0
            && self.pattern_mode == CleanuparrPatternMode::Include
            && self.patterns.is_empty()
        {
            errors.push(format!(
                "{label}.patterns needs one pattern in Include mode"
            ));
        }
        if self.patterns.len() > MAX_ENTRIES {
            errors.push(format!(
                "{label}.patterns holds at most {MAX_ENTRIES} entries"
            ));
        }
        for pattern in &self.patterns {
            if pattern.trim().is_empty() || pattern.len() > MAX_TEXT {
                errors.push(format!("{label}.patterns: a pattern is empty or too long"));
            }
        }
        errors
    }
}

impl CleanuparrDownloadCleaner {
    /// Check the settings. Returns one sentence for each problem.
    #[must_use]
    pub(crate) fn validate(&self, label: &str) -> Vec<String> {
        let mut errors = Vec::new();
        let mut seen = BTreeSet::new();
        for (index, rule) in self.seeding_rules.iter().enumerate() {
            let at = format!("{label}.seedingRules[{index}]");
            if !seen.insert((rule.transmission_ref.as_str(), rule.name.to_lowercase())) {
                errors.push(format!(
                    "{at}.name '{}' appears twice for '{}'",
                    rule.name, rule.transmission_ref
                ));
            }
            errors.extend(rule.validate(&at));
        }
        errors.extend(unique_refs(
            label,
            "deadTorrents",
            self.dead_torrents
                .iter()
                .map(|d| d.transmission_ref.as_str()),
        ));
        errors.extend(unique_refs(
            label,
            "unlinked",
            self.unlinked.iter().map(|u| u.transmission_ref.as_str()),
        ));
        for (index, dead) in self.dead_torrents.iter().enumerate() {
            let at = format!("{label}.deadTorrents[{index}]");
            errors.extend(category_problems(
                &at,
                &dead.transmission_ref,
                &dead.categories,
                Some(&dead.target_category),
            ));
            if let Some(why) = strikes_problem(dead.max_strikes, false) {
                errors.push(format!("{at}.maxStrikes {why}"));
            }
        }
        for (index, unlinked) in self.unlinked.iter().enumerate() {
            let at = format!("{label}.unlinked[{index}]");
            errors.extend(category_problems(
                &at,
                &unlinked.transmission_ref,
                &unlinked.categories,
                Some(&unlinked.target_category),
            ));
            if unlinked.ignored_root_dirs.len() > MAX_ENTRIES {
                errors.push(format!(
                    "{at}.ignoredRootDirs holds at most {MAX_ENTRIES} entries"
                ));
            }
            for dir in &unlinked.ignored_root_dirs {
                let too_long = dir.len() > 4096 || has_control(dir);
                let shape = check_directory(dir);
                let reason = if too_long {
                    Some("the path is too long or holds a control character")
                } else {
                    shape.err()
                };
                if let Some(reason) = reason {
                    errors.push(format!("{at}.ignoredRootDirs '{dir}': {reason}"));
                }
            }
        }
        errors
    }
}

impl CleanuparrSeedingRule {
    pub(super) fn validate(&self, at: &str) -> Vec<String> {
        let mut errors = category_problems(at, &self.transmission_ref, &self.categories, None);
        if self.name.trim().is_empty() || self.name.len() > MAX_TEXT || has_control(&self.name) {
            errors.push(format!(
                "{at}.name must hold 1 to {MAX_TEXT} characters, with no control character"
            ));
        }
        errors.extend(padded_name_problem(at, &self.name));
        let ok = |v: f64| v.is_finite() && v >= -1.0;
        if !ok(self.max_ratio)
            || !ok(self.max_seed_time_hours)
            || !self.min_seed_time_hours.is_finite()
            || self.min_seed_time_hours < 0.0
        {
            errors.push(format!("{at}: maxRatio and maxSeedTimeHours are -1 or more, and minSeedTimeHours is 0 or more"));
        } else if self.max_ratio < 0.0 && self.max_seed_time_hours < 0.0 {
            errors.push(format!("{at} needs maxRatio or maxSeedTimeHours"));
        } else if self.max_seed_time_hours >= 0.0
            && self.min_seed_time_hours > self.max_seed_time_hours
        {
            errors.push(format!(
                "{at}.minSeedTimeHours must not exceed maxSeedTimeHours"
            ));
        }
        errors
    }
}

impl CleanuparrArrStrikes {
    /// Check the values. Returns one sentence for each problem.
    #[must_use]
    pub(crate) fn validate(&self, label: &str) -> Vec<String> {
        [
            ("sonarr", self.sonarr),
            ("radarr", self.radarr),
            ("lidarr", self.lidarr),
        ]
        .into_iter()
        .filter_map(|(kind, value)| {
            let bad = matches!(value, Some(v) if v < -1 || (1..3).contains(&v));
            bad.then(|| format!("{label}.{kind} is -1, 0, or at least 3"))
        })
        .collect()
    }
}

/// `None` when the strikes are valid. Zero is valid only when `zero_ok`.
fn strikes_problem(strikes: u16, zero_ok: bool) -> Option<&'static str> {
    match (strikes, zero_ok) {
        (1 | 2, true) => Some("must be 0 or at least 3"),
        (0..=2, false) => Some("must be at least 3"),
        _ => None,
    }
}

fn rule_common(
    at: &str,
    name: &str,
    strikes: u16,
    min: u16,
    max: u16,
    names: &mut BTreeSet<String>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if name.trim().is_empty() || name.len() > MAX_TEXT || has_control(name) {
        errors.push(format!("{at}.name must hold 1 to {MAX_TEXT} characters"));
    } else if let Some(why) = padded_name_problem(at, name) {
        errors.push(why);
    } else if !names.insert(name.to_lowercase()) {
        errors.push(format!("{at}.name '{name}' appears twice"));
    }
    if strikes < MIN_STRIKES {
        errors.push(format!("{at}.maxStrikes must be at least {MIN_STRIKES}"));
    }
    if min > 100 || max == 0 || max > 100 || max < min {
        errors.push(format!("{at}: completion percentages are 0 to 100, and the maximum is above 0 and not below the minimum"));
    }
    errors
}

/// Cleanuparr trims a name, so the saved name would differ from the spec.
fn padded_name_problem(at: &str, name: &str) -> Option<String> {
    (name.trim() != name).then(|| format!("{at}.name '{name}' has a space at its start or end"))
}

fn text_problem(at: &str, field: &str, text: Option<&str>) -> Option<String> {
    let text = text?;
    (text.len() > 32 || text.chars().any(char::is_control))
        .then(|| format!("{at}.{field} is too long or holds a control character"))
}

/// Check the number-and-unit format of a size or speed field.
///
/// Cleanuparr's `ByteSize.TryParse` accepts only a decimal number followed by
/// KB, MB, or GB (case-insensitive). TB, KiB, bare numbers, and other text
/// are rejected. The check below matches that shape: digits with one optional
/// decimal point, optional spaces, then one of the three units.
fn size_format_problem(at: &str, field: &str, text: Option<&str>) -> Option<String> {
    let text = text?.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().any(char::is_control) {
        return None;
    }

    let mut chars = text.chars().peekable();
    let mut number = String::new();
    let mut unit = String::new();

    while let Some(c) = chars.peek() {
        if c.is_ascii_digit() || *c == '.' {
            number.push(*c);
            chars.next();
        } else {
            break;
        }
    }

    for c in chars {
        if c.is_ascii_alphabetic() || c == ' ' {
            unit.push(c);
        } else {
            return Some(format!(
                "{at}.{field} has an invalid format: expected a number and a unit like '10 MB'"
            ));
        }
    }

    if number.is_empty() {
        return Some(format!(
            "{at}.{field} has an invalid format: expected a number and a unit like '10 MB'"
        ));
    }
    if number.matches('.').count() > 1 || number.starts_with('.') || number.ends_with('.') {
        return Some(format!("{at}.{field} has an invalid number: '{number}'"));
    }
    if number.parse::<f64>().is_err() {
        return Some(format!("{at}.{field} has an invalid number: '{number}'"));
    }

    let unit_upper = unit.trim().to_uppercase();
    if !["KB", "MB", "GB"].contains(&unit_upper.as_str()) {
        return Some(format!(
            "{at}.{field} has an invalid unit: '{}'. Cleanuparr accepts KB, MB, and GB only",
            unit.trim()
        ));
    }

    None
}

fn unique_refs<'a>(label: &str, list: &str, refs: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    refs.filter(|r| !seen.insert(*r))
        .map(|r| format!("{label}.{list}: '{r}' appears twice"))
        .collect()
}

fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

fn category_problems(
    at: &str,
    reference: &str,
    categories: &[String],
    target: Option<&str>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if reference.trim().is_empty() || has_control(reference) {
        errors.push(format!("{at}.transmissionRef must not be empty"));
    }
    if categories.is_empty() || categories.len() > MAX_ENTRIES {
        errors.push(format!("{at}.categories needs 1 to {MAX_ENTRIES} entries"));
    }
    if categories
        .iter()
        .any(|c| c.trim().is_empty() || c.len() > MAX_TEXT || has_control(c))
    {
        errors.push(format!("{at}.categories: a category is empty or too long"));
    }
    if let Some(target) = target {
        if target.trim().is_empty() || target.len() > MAX_TEXT || has_control(target) {
            errors.push(format!(
                "{at}.targetCategory must hold 1 to {MAX_TEXT} characters"
            ));
        }
        if categories.iter().any(|c| c.eq_ignore_ascii_case(target)) {
            errors.push(format!(
                "{at}.targetCategory must not be one of the categories"
            ));
        }
    }
    errors
}
