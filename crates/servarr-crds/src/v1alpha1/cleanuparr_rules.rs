//! The cleanup rules of Cleanuparr (#971). Design: docs/designs/971-*.md

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Cleanuparr counts one strike for each run of a job. About one hour at the default schedule.
const DEFAULT_QUEUE_STRIKES: u16 = 12;
/// About two hours at the default schedule of the queue cleaner.
const DEFAULT_RULE_STRIKES: u16 = 24;
/// A rule with fewer strikes than this is refused by Cleanuparr.
const MIN_STRIKES: u16 = 3;
/// The total time above which a download counts as too slow: three days.
const DEFAULT_SLOW_HOURS: f64 = 72.0;
/// The most entries in one list. It keeps the CRD object small.
const MAX_ENTRIES: usize = 50;
/// The longest name, category, or pattern.
const MAX_TEXT: usize = 100;
/// The name of the stall rule that the operator makes when the spec has none.
pub const DEFAULT_STALL_RULE: &str = "operator-stall";
/// The name of the slow rule that the operator makes when the spec has none.
pub const DEFAULT_SLOW_RULE: &str = "operator-slow";

/// Which torrents a rule applies to.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, JsonSchema)]
pub enum CleanuparrPrivacy {
    #[default]
    Public,
    Private,
    Both,
}

/// How the patterns of the failed-import settings select downloads.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, JsonSchema)]
pub enum CleanuparrPatternMode {
    /// Remove every failed import except the ones that match a pattern.
    #[default]
    Exclude,
    /// Remove only the failed imports that match a pattern.
    Include,
}

/// The queue cleaner settings that decide what it removes.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrQueueCleaner {
    #[serde(default)]
    pub failed_import: CleanuparrFailedImport,
    /// Strikes for a download that waits for its metadata. 0 turns it off; else at least 3.
    #[serde(default = "default_queue_strikes")]
    pub downloading_metadata_max_strikes: u16,
    /// Stall rules. Unset gives the rule `operator-stall`. An empty list makes no rule.
    /// The operator never deletes or turns off a rule that it made before.
    #[serde(default)]
    pub stall_rules: Option<Vec<CleanuparrStallRule>>,
    /// Slow rules. Unset gives the rule `operator-slow`. An empty list makes no rule.
    /// The operator never deletes or turns off a rule that it made before.
    #[serde(default)]
    pub slow_rules: Option<Vec<CleanuparrSlowRule>>,
}

impl Default for CleanuparrQueueCleaner {
    fn default() -> Self {
        Self {
            failed_import: CleanuparrFailedImport::default(),
            downloading_metadata_max_strikes: DEFAULT_QUEUE_STRIKES,
            stall_rules: None,
            slow_rules: None,
        }
    }
}

/// What the queue cleaner does with a download that cannot be imported.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrFailedImport {
    /// Strikes before removal. 0 turns it off; else at least 3.
    /// At the default, a failed import of a public torrent is removed after about 1 hour,
    /// unless a pattern protects it (mode `Exclude`).
    #[serde(default = "default_queue_strikes")]
    pub max_strikes: u16,
    #[serde(default)]
    pub pattern_mode: CleanuparrPatternMode,
    /// Status text patterns. Include mode needs at least one.
    #[serde(default)]
    pub patterns: Vec<String>,
    /// Leave private torrents alone.
    #[serde(default = "default_true")]
    pub ignore_private: bool,
    /// Remove a private torrent from the client too.
    #[serde(default)]
    pub delete_private: bool,
    /// Skip a torrent that is not in a registered download client.
    #[serde(default = "default_true")]
    pub skip_if_not_found_in_client: bool,
}

impl Default for CleanuparrFailedImport {
    fn default() -> Self {
        Self {
            max_strikes: DEFAULT_QUEUE_STRIKES,
            pattern_mode: CleanuparrPatternMode::Exclude,
            patterns: Vec::new(),
            ignore_private: true,
            delete_private: false,
            skip_if_not_found_in_client: true,
        }
    }
}

/// A rule for a download that makes no progress.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrStallRule {
    pub name: String,
    #[serde(default = "default_rule_strikes")]
    pub max_strikes: u16,
    #[serde(default)]
    pub privacy_type: CleanuparrPrivacy,
    #[serde(default)]
    pub min_completion_percentage: u16,
    #[serde(default = "default_max_completion")]
    pub max_completion_percentage: u16,
    /// Clear the strikes when the download moves.
    #[serde(default = "default_true")]
    pub reset_strikes_on_progress: bool,
    /// The progress that clears the strikes, such as `10 MB`. Cleanuparr checks the format.
    #[serde(default)]
    pub minimum_progress: Option<String>,
}

/// A rule for a download that is too slow.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrSlowRule {
    pub name: String,
    #[serde(default = "default_rule_strikes")]
    pub max_strikes: u16,
    #[serde(default)]
    pub privacy_type: CleanuparrPrivacy,
    #[serde(default)]
    pub min_completion_percentage: u16,
    #[serde(default = "default_max_completion")]
    pub max_completion_percentage: u16,
    #[serde(default = "default_true")]
    pub reset_strikes_on_progress: bool,
    /// The speed below which a download is slow, such as `100 KB`. Cleanuparr checks the format.
    #[serde(default)]
    pub min_speed: String,
    /// The total time in hours above which a download is slow. 0 turns it off.
    #[serde(default)]
    pub max_time_hours: f64,
    /// A download larger than this is not judged, such as `50 GB`.
    #[serde(default)]
    pub ignore_above_size: Option<String>,
}

/// The settings of the download cleaner that decide what it removes.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrDownloadCleaner {
    #[serde(default)]
    pub seeding_rules: Vec<CleanuparrSeedingRule>,
    #[serde(default)]
    pub dead_torrents: Vec<CleanuparrDeadTorrent>,
    #[serde(default)]
    pub unlinked: Vec<CleanuparrUnlinked>,
}

/// When a seeded torrent of a Transmission client is removed.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrSeedingRule {
    /// Name of a Transmission ServarrApp in the namespace of Cleanuparr.
    pub transmission_ref: String,
    /// The name of the rule. It is unique for the client.
    pub name: String,
    /// The categories of the *arr apps that the rule covers, such as `tv-sonarr`.
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub privacy_type: CleanuparrPrivacy,
    /// Remove at this ratio. -1 turns it off.
    #[serde(default = "default_max_ratio")]
    pub max_ratio: f64,
    /// Seed at least this many hours before the ratio counts.
    #[serde(default)]
    pub min_seed_time_hours: f64,
    /// Remove after this many hours of seeding. -1 turns it off.
    #[serde(default = "default_max_seed_hours")]
    pub max_seed_time_hours: f64,
    /// Delete the files with the torrent.
    #[serde(default = "default_true")]
    pub delete_source_files: bool,
}

/// What happens to a torrent that has no seeders.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrDeadTorrent {
    pub transmission_ref: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default = "default_dead_category")]
    pub target_category: String,
    /// Add a label in place of a category change.
    #[serde(default)]
    pub use_tag: bool,
    /// Runs with no seeders before the torrent moves. At least 3.
    #[serde(default = "default_rule_strikes")]
    pub max_strikes: u16,
}

/// What happens to a download that has no hard link in a library.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrUnlinked {
    pub transmission_ref: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default = "default_unlinked_category")]
    pub target_category: String,
    #[serde(default)]
    pub use_tag: bool,
    /// Absolute directories that Cleanuparr does not check.
    #[serde(default)]
    pub ignored_root_dirs: Vec<String>,
}

/// The failed-import strikes of each *arr kind. Unset leaves the *arr setting alone.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrArrStrikes {
    /// -1 uses the global value, 0 turns it off, and else at least 3.
    #[serde(default)]
    pub sonarr: Option<i16>,
    #[serde(default)]
    pub radarr: Option<i16>,
    #[serde(default)]
    pub lidarr: Option<i16>,
}

fn default_true() -> bool {
    true
}
fn default_queue_strikes() -> u16 {
    DEFAULT_QUEUE_STRIKES
}
fn default_rule_strikes() -> u16 {
    DEFAULT_RULE_STRIKES
}
fn default_max_completion() -> u16 {
    100
}
fn default_max_ratio() -> f64 {
    2.0
}
fn default_max_seed_hours() -> f64 {
    168.0
}
fn default_dead_category() -> String {
    "cleanuparr-dead".into()
}
fn default_unlinked_category() -> String {
    "cleanuparr-unlinked".into()
}

impl CleanuparrQueueCleaner {
    /// The stall rules to apply: the spec, or the one default rule.
    #[must_use]
    pub fn stall_rules_or_default(&self) -> Vec<CleanuparrStallRule> {
        self.stall_rules.clone().unwrap_or_else(|| {
            vec![CleanuparrStallRule {
                name: DEFAULT_STALL_RULE.into(),
                max_strikes: DEFAULT_RULE_STRIKES,
                privacy_type: CleanuparrPrivacy::Public,
                min_completion_percentage: 0,
                max_completion_percentage: 100,
                reset_strikes_on_progress: true,
                minimum_progress: None,
            }]
        })
    }

    /// The slow rules to apply: the spec, or the one default rule.
    #[must_use]
    pub fn slow_rules_or_default(&self) -> Vec<CleanuparrSlowRule> {
        self.slow_rules.clone().unwrap_or_else(|| {
            vec![CleanuparrSlowRule {
                name: DEFAULT_SLOW_RULE.into(),
                max_strikes: DEFAULT_RULE_STRIKES,
                privacy_type: CleanuparrPrivacy::Public,
                min_completion_percentage: 0,
                max_completion_percentage: 100,
                reset_strikes_on_progress: true,
                min_speed: String::new(),
                max_time_hours: DEFAULT_SLOW_HOURS,
                ignore_above_size: None,
            }]
        })
    }

    /// Check the settings. Returns one sentence for each problem.
    #[must_use]
    pub fn validate(&self, label: &str) -> Vec<String> {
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
            errors.extend(text_problem(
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
    fn validate(&self, label: &str) -> Vec<String> {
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
    pub fn validate(&self, label: &str) -> Vec<String> {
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
                if !dir.starts_with('/')
                    || dir.split('/').any(|p| p == "..")
                    || dir.len() > 4096
                    || has_control(dir)
                {
                    errors.push(format!(
                        "{at}.ignoredRootDirs '{dir}': the path must be absolute and hold no '..'"
                    ));
                }
            }
        }
        errors
    }
}

impl CleanuparrSeedingRule {
    fn validate(&self, at: &str) -> Vec<String> {
        let mut errors = category_problems(at, &self.transmission_ref, &self.categories, None);
        if self.name.trim().is_empty() || self.name.len() > MAX_TEXT || has_control(&self.name) {
            errors.push(format!(
                "{at}.name must hold 1 to {MAX_TEXT} characters, with no control character"
            ));
        }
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
    pub fn validate(&self, label: &str) -> Vec<String> {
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
        (0, true) => None,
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

fn text_problem(at: &str, field: &str, text: Option<&str>) -> Option<String> {
    let text = text?;
    (text.len() > 32 || text.chars().any(char::is_control))
        .then(|| format!("{at}.{field} is too long or holds a control character"))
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

#[cfg(test)]
#[path = "cleanuparr_rules_tests.rs"]
mod tests;
