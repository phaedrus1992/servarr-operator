//! The cleanup rules of Cleanuparr (#971). Design: docs/designs/971-*.md

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::types::default_true;

mod validate;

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
pub(crate) const DEFAULT_STALL_RULE: &str = "operator-stall";
/// The name of the slow rule that the operator makes when the spec has none.
pub(crate) const DEFAULT_SLOW_RULE: &str = "operator-slow";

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
    /// The operator turns off, and does not delete, a rule that it made when the rule leaves
    /// the spec.
    #[serde(default)]
    pub(crate) stall_rules: Option<Vec<CleanuparrStallRule>>,
    /// Slow rules. Unset gives the rule `operator-slow`. An empty list makes no rule.
    /// The operator turns off, and does not delete, a rule that it made when the rule leaves
    /// the spec.
    #[serde(default)]
    pub(crate) slow_rules: Option<Vec<CleanuparrSlowRule>>,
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
}

#[cfg(test)]
mod tests;
