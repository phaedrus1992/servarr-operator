use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::types::default_true;
use super::{CleanuparrArrStrikes, CleanuparrDownloadCleaner, CleanuparrQueueCleaner};

/// The strict Cleanuparr blocklist. It is the default of `blocklistUrl`.
pub(crate) const CLEANUPARR_BLOCKLIST_STRICT: &str =
    "https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist";
/// The permissive Cleanuparr blocklist.
pub(crate) const CLEANUPARR_BLOCKLIST_PERMISSIVE: &str =
    "https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist_permissive";

/// Cleanuparr rejects an hour count above the largest 32-bit signed integer.
const MAX_HOURS: u32 = i32::MAX.unsigned_abs();

/// Feature settings that the operator manages inside Cleanuparr (#792).
///
/// When `appConfig.cleanuparr` is absent, the operator does not write any Cleanuparr setting.
/// An object that is present, even an empty one, turns on all four features. A field that
/// is set to `false` always wins.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrConfig {
    /// Remove failed, stalled, and slow downloads from the *arr queues.
    #[serde(default = "default_true")]
    pub queue_cleaner_enabled: bool,
    /// Remove finished downloads that the seeding rules release.
    #[serde(default = "default_true")]
    pub download_cleaner_enabled: bool,
    /// Move files that no download claims to a quarantine directory. It needs `orphanedFiles`.
    #[serde(default = "default_true")]
    pub orphaned_files_enabled: bool,
    /// Block downloads that hold malware, with the list in `blocklistUrl`.
    #[serde(default = "default_true")]
    pub content_blocker_enabled: bool,
    /// The blocklist of the content blocker. Only the two Cleanuparr lists are allowed.
    #[serde(default = "default_blocklist_url")]
    pub blocklist_url: String,
    /// The orphaned-files scan of each Transmission download client.
    #[serde(default)]
    pub orphaned_files: Vec<CleanuparrOrphanedFiles>,
    /// What the queue cleaner removes: failed imports, stalled downloads, and slow downloads.
    #[serde(default)]
    pub queue_cleaner: CleanuparrQueueCleaner,
    /// What the download cleaner removes: seeded, dead, and unlinked torrents.
    #[serde(default)]
    pub download_cleaner: CleanuparrDownloadCleaner,
    /// The failed-import strikes of each Arr kind.
    #[serde(default)]
    pub arr_failed_import_max_strikes: CleanuparrArrStrikes,
}

impl Default for CleanuparrConfig {
    fn default() -> Self {
        Self {
            queue_cleaner_enabled: true,
            download_cleaner_enabled: true,
            orphaned_files_enabled: true,
            content_blocker_enabled: true,
            blocklist_url: default_blocklist_url(),
            orphaned_files: Vec::new(),
            queue_cleaner: CleanuparrQueueCleaner::default(),
            download_cleaner: CleanuparrDownloadCleaner::default(),
            arr_failed_import_max_strikes: CleanuparrArrStrikes::default(),
        }
    }
}

/// The orphaned-files scan of one Transmission download client.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrOrphanedFiles {
    /// Name of a Transmission ServarrApp in the namespace of Cleanuparr.
    pub transmission_ref: String,
    /// Absolute directories to scan, under a shared downloads mount.
    #[serde(default)]
    pub scan_directories: Vec<String>,
    /// Absolute directory that receives the orphaned files. It must not hold a scan directory.
    #[serde(default)]
    pub orphaned_directory: String,
    /// Glob patterns of files that the scan skips.
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
    /// A file younger than this many hours is not an orphan.
    #[serde(default = "default_min_file_age_hours")]
    pub min_file_age_hours: u32,
    /// Delete quarantined files after this many hours. Unset keeps them until you remove them.
    #[serde(default)]
    pub purge_after_hours: Option<u32>,
}

fn default_blocklist_url() -> String {
    CLEANUPARR_BLOCKLIST_STRICT.to_string()
}

fn default_min_file_age_hours() -> u32 {
    24
}

impl CleanuparrConfig {
    /// Check the fields that have fixed rules. Returns one sentence for each problem.
    ///
    /// A missing path is not a problem here: the controller reports `ConfigurationRequired`
    /// for it and does not enable the scan.
    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if ![CLEANUPARR_BLOCKLIST_STRICT, CLEANUPARR_BLOCKLIST_PERMISSIVE]
            .contains(&self.blocklist_url.as_str())
        {
            errors.push(format!(
                "appConfig.cleanuparr.blocklistUrl must be {CLEANUPARR_BLOCKLIST_STRICT} or \
                 {CLEANUPARR_BLOCKLIST_PERMISSIVE}"
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for (index, entry) in self.orphaned_files.iter().enumerate() {
            let label = format!("appConfig.cleanuparr.orphanedFiles[{index}]");
            if !seen.insert(entry.transmission_ref.as_str()) {
                errors.push(format!(
                    "{label}.transmissionRef '{}' appears twice",
                    entry.transmission_ref
                ));
            }
            errors.extend(entry.validate(&label));
        }
        let root = "appConfig.cleanuparr";
        errors.extend(self.queue_cleaner.validate(&format!("{root}.queueCleaner")));
        errors.extend(
            self.download_cleaner
                .validate(&format!("{root}.downloadCleaner")),
        );
        errors.extend(
            self.arr_failed_import_max_strikes
                .validate(&format!("{root}.arrFailedImportMaxStrikes")),
        );
        errors
    }
}

impl CleanuparrOrphanedFiles {
    /// Check one entry. `label` prefixes each message, such as `orphanedFiles[0]`.
    #[must_use]
    pub fn validate(&self, label: &str) -> Vec<String> {
        let mut errors = Vec::new();
        if self.transmission_ref.trim().is_empty() {
            errors.push(format!("{label}.transmissionRef must not be empty"));
        }
        for dir in &self.scan_directories {
            if let Err(why) = check_directory(dir) {
                errors.push(format!("{label}.scanDirectories '{dir}': {why}"));
            }
        }
        if !self.orphaned_directory.is_empty() {
            match check_directory(&self.orphaned_directory) {
                Err(why) => errors.push(format!("{label}.orphanedDirectory: {why}")),
                Ok(()) => errors.extend(self.overlap_errors(label)),
            }
        }
        if self.min_file_age_hours > MAX_HOURS {
            errors.push(format!("{label}.minFileAgeHours is too large"));
        }
        if let Some(hours) = self.purge_after_hours
            && !(1..=MAX_HOURS).contains(&hours)
        {
            errors.push(format!(
                "{label}.purgeAfterHours must be at least 1; leave it unset to keep the files"
            ));
        }
        errors
    }

    /// The quarantine directory must not be a scan root, inside one, or hold one.
    fn overlap_errors(&self, label: &str) -> Vec<String> {
        let quarantine = Path::new(&self.orphaned_directory);
        self.scan_directories
            .iter()
            .filter(|dir| check_directory(dir).is_ok())
            .filter(|dir| {
                let root = Path::new(dir.as_str());
                quarantine.starts_with(root) || root.starts_with(quarantine)
            })
            .map(|dir| {
                format!(
                    "{label}.orphanedDirectory must not equal, hold, or sit inside the scan \
                     directory '{dir}'"
                )
            })
            .collect()
    }
}

/// A directory must be absolute, hold no `.` or `..` part, and not be the root.
///
/// # Errors
///
/// Returns why the path is refused.
pub fn check_directory(dir: &str) -> Result<(), &'static str> {
    let Some(rest) = dir.strip_prefix('/') else {
        return Err("the path must be absolute");
    };
    // `Path::components` drops a `.` inside a path, so the check reads the raw segments.
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() {
        return Err("the path must not be the root directory");
    }
    if rest.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err("the path must not hold an empty part, '.', or '..'");
    }
    Ok(())
}

#[cfg(test)]
#[path = "cleanuparr_config_tests.rs"]
mod tests;
