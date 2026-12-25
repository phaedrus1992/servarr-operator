use std::str::FromStr;

use servarr_crds::{AppConfig, AppType, ServarrAppSpec};
use servarr_resources::seerr_migration;

use crate::controller::normalize_backup_schedule;

pub(super) fn validate_admin_credentials(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(ref ac) = spec.admin_credentials
        && ac.secret_name.is_empty()
    {
        errors.push(
            "adminCredentials.secretName must be non-empty when adminCredentials is set"
                .to_string(),
        );
    }
}

/// The generic `adminCredentials.secretName` and the legacy
/// `houndarrSync.adminCredentialsSecret` must name the same Secret when both are
/// set (#786). A mismatch would leave sync and bootstrap reading different
/// credentials, so admission rejects it.
pub(super) fn validate_houndarr_admin_credentials(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let generic = spec
        .admin_credentials
        .as_ref()
        .map(|credentials| credentials.secret_name.as_str());
    let legacy = spec
        .houndarr_sync
        .as_ref()
        .and_then(|sync| sync.admin_credentials_secret.as_deref());
    if let (Some(generic), Some(legacy)) = (generic, legacy)
        && generic != legacy
    {
        errors.push(format!(
            "adminCredentials.secretName '{}' and houndarrSync.adminCredentialsSecret '{}' \
             must name the same Secret",
            generic, legacy
        ));
    }
}

/// A Transmission app gets a derived Secret named `<app>-rpc-password`. If the admin Secret has
/// that name, the operator would hash its own hash on each reconcile and lose the password.
pub(super) fn validate_admin_secret_not_derived(
    spec: &ServarrAppSpec,
    app_name: Option<&str>,
    errors: &mut Vec<String>,
) {
    let (Some(ac), Some(app_name)) = (spec.admin_credentials.as_ref(), app_name) else {
        return;
    };
    let derived = format!(
        "{app_name}-{}",
        servarr_resources::common::RPC_PASSWORD_SECRET_SUFFIX
    );
    if spec.app == AppType::Transmission && ac.secret_name == derived {
        errors.push(format!(
            "adminCredentials.secretName must not be '{derived}': the operator uses that name \
             for the Secret that it derives for Transmission"
        ));
    }
}

pub(super) fn validate_backup_schedule(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(ref backup) = spec.backup
        && !backup.schedule.trim().is_empty()
    {
        let normalized = normalize_backup_schedule(&backup.schedule);
        match cron::Schedule::from_str(&normalized) {
            Ok(_) => {}
            Err(e) => {
                errors.push(format!(
                    "backup.schedule '{}' is not a valid cron expression: {}",
                    backup.schedule.trim(),
                    e
                ));
            }
        }
    }
}

pub(super) fn validate_cleanuparr_config(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(AppConfig::Cleanuparr(ref config)) = spec.app_config {
        errors.extend(config.validate());
    }
}

pub(super) fn validate_app_config_match(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(ref config) = spec.app_config {
        let valid = matches!(
            (&spec.app, config),
            (AppType::Transmission, AppConfig::Transmission(_))
                | (AppType::Sabnzbd, AppConfig::Sabnzbd(_))
                | (AppType::Prowlarr, AppConfig::Prowlarr(_))
                | (AppType::SshBastion, AppConfig::SshBastion(_))
                | (AppType::Seerr, AppConfig::Seerr(_))
                | (AppType::Lidarr, AppConfig::Lidarr(_))
                | (AppType::Unpackerr, AppConfig::Unpackerr(_))
                | (AppType::Cleanuparr, AppConfig::Cleanuparr(_))
                | (AppType::FileServer, AppConfig::FileServer(_))
        );
        if !valid {
            errors.push(format!(
                "appConfig variant does not match app type '{}'",
                spec.app
            ));
        }
    }
}

/// The ownership migration runs as root, so admission refuses it beside any setting that
/// changes the user or the volume that it would act on (#547).
pub(super) fn validate_seerr_migration(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if !seerr_migration::requested(spec) {
        return;
    }
    let conflicts = seerr_migration::blockers(spec);
    if !conflicts.is_empty() {
        errors.push(format!(
            "appConfig.seerr.migrateConfigOwnership cannot be used with: {}",
            conflicts.join(", ")
        ));
    }
}

pub(super) fn validate_download_loop_detection(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let enabled = spec
        .download_loop_detection
        .as_ref()
        .is_some_and(|d| d.enabled);
    let supported = matches!(
        spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr
    );
    if enabled && !supported {
        errors.push(format!(
            "downloadLoopDetection works only for Sonarr, Radarr, and Lidarr, not '{}'",
            spec.app
        ));
    }
    if enabled && supported && spec.api_key_secret.is_none() {
        errors.push("downloadLoopDetection needs apiKeySecret to read the history".into());
    }
}

/// Keys in Transmission settings.json that are managed by the operator and
/// must not be overridden via the raw `settings` field.
const TRANSMISSION_MANAGED_KEYS: &[&str] = &[
    "rpc-authentication-required",
    "rpc-username",
    "rpc-password",
    "rpc-bind-address",
    "peer-port",
    "peer-port-random-on-start",
    "peer-port-random-low",
    "peer-port-random-high",
    "watch-dir",
    "watch-dir-enabled",
];

pub(super) fn validate_transmission_settings(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(AppConfig::Transmission(ref tc)) = spec.app_config
        && let serde_json::Value::Object(ref map) = tc.settings
    {
        for key in TRANSMISSION_MANAGED_KEYS {
            if map.contains_key(*key) {
                errors.push(format!(
                    "appConfig.transmission.settings must not contain operator-managed key '{key}'"
                ));
            }
        }
    }
}

pub(super) fn validate_backup_retention(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(ref backup) = spec.backup
        && backup.enabled
        && backup.retention_count == 0
    {
        errors.push("backup.retentionCount must be >= 1 when backups are enabled".into());
    }
}

pub(super) fn validate_indexer_definition_names(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(AppConfig::Prowlarr(ref pc)) = spec.app_config {
        for def in &pc.custom_definitions {
            if !def
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
                || def.name.is_empty()
            {
                errors.push(format!(
                    "appConfig.prowlarr.customDefinitions[].name '{}' must be non-empty and contain only alphanumeric characters or hyphens",
                    def.name
                ));
            }
        }
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "admin_secret_tests.rs"]
mod admin_secret_tests;
