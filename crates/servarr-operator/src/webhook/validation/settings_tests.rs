use servarr_crds::*;

use super::super::testhelpers::minimal_spec;
use super::*;

// ── validate_app_config_match ──

#[test]
fn app_config_match_no_config() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_transmission_ok() {
    let mut spec = minimal_spec(AppType::Transmission);
    spec.app_config = Some(AppConfig::Transmission(TransmissionConfig::default()));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_sabnzbd_ok() {
    let mut spec = minimal_spec(AppType::Sabnzbd);
    spec.app_config = Some(AppConfig::Sabnzbd(SabnzbdConfig::default()));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_prowlarr_ok() {
    let mut spec = minimal_spec(AppType::Prowlarr);
    spec.app_config = Some(AppConfig::Prowlarr(ProwlarrConfig::default()));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_seerr_ok() {
    let mut spec = minimal_spec(AppType::Seerr);
    spec.app_config = Some(AppConfig::Seerr(Box::default()));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_ssh_bastion_ok() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_lidarr_ok() {
    let mut spec = minimal_spec(AppType::Lidarr);
    spec.app_config = Some(AppConfig::Lidarr(LidarrConfig::default()));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_cleanuparr_ok_and_other_apps_rejected() {
    let mut spec = minimal_spec(AppType::Cleanuparr);
    spec.app_config = Some(AppConfig::Cleanuparr(
        servarr_crds::CleanuparrConfig::default(),
    ));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());

    spec.app = AppType::Sonarr;
    validate_app_config_match(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn cleanuparr_config_rejects_an_arbitrary_blocklist_url() {
    let mut spec = minimal_spec(AppType::Cleanuparr);
    let config = servarr_crds::CleanuparrConfig {
        blocklist_url: "https://internal.example/list".into(),
        ..Default::default()
    };
    spec.app_config = Some(AppConfig::Cleanuparr(config));
    let mut errors = Vec::new();
    validate_cleanuparr_config(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("blocklistUrl"));

    spec.app_config = Some(AppConfig::Cleanuparr(
        servarr_crds::CleanuparrConfig::default(),
    ));
    errors.clear();
    validate_cleanuparr_config(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_unpackerr_ok() {
    let mut spec = minimal_spec(AppType::Unpackerr);
    spec.app_config = Some(AppConfig::Unpackerr(UnpackerrConfig::default()));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn app_config_match_mismatch() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.app_config = Some(AppConfig::Transmission(TransmissionConfig::default()));
    let mut errors = Vec::new();
    validate_app_config_match(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("does not match app type"));
}

/// #466 drift guard: `validate_app_config_match` hardcodes the valid
/// `(AppType, AppConfig)` pairs with no compile-time link to the `AppConfig`
/// enum, so a new variant or a changed match arm can drift silently. This test
/// pins every valid pair (accepted) and checks that a non-matching app type is
/// rejected for each config.
#[test]
fn app_config_match_drift_guard() {
    let valid_pairs: Vec<(AppType, AppConfig)> = vec![
        (
            AppType::Transmission,
            AppConfig::Transmission(TransmissionConfig::default()),
        ),
        (
            AppType::Sabnzbd,
            AppConfig::Sabnzbd(SabnzbdConfig::default()),
        ),
        (
            AppType::Prowlarr,
            AppConfig::Prowlarr(ProwlarrConfig::default()),
        ),
        (
            AppType::SshBastion,
            AppConfig::SshBastion(SshBastionConfig::default()),
        ),
        (AppType::Seerr, AppConfig::Seerr(Box::default())),
        (AppType::Lidarr, AppConfig::Lidarr(LidarrConfig::default())),
        (
            AppType::Unpackerr,
            AppConfig::Unpackerr(UnpackerrConfig::default()),
        ),
        (
            AppType::Cleanuparr,
            AppConfig::Cleanuparr(CleanuparrConfig::default()),
        ),
    ];

    // Each valid pair is accepted with no error.
    for (app_type, config) in &valid_pairs {
        let mut spec = minimal_spec(app_type.clone());
        spec.app_config = Some(config.clone());
        let mut errors = Vec::new();
        validate_app_config_match(&spec, &mut errors);
        assert!(
            errors.is_empty(),
            "valid pair ({:?}, {}) was rejected: {:?}",
            app_type,
            config_variant_name(config),
            errors
        );
    }

    // Sonarr matches no AppConfig variant, so every config is a mismatch.
    for (app_type, config) in &valid_pairs {
        let mut spec = minimal_spec(AppType::Sonarr);
        spec.app_config = Some(config.clone());
        let mut errors = Vec::new();
        validate_app_config_match(&spec, &mut errors);
        assert_eq!(
            errors.len(),
            1,
            "mismatch ({:?}, {}) was not rejected",
            app_type,
            config_variant_name(config)
        );
    }
}

/// A stable name for the active `AppConfig` variant, for drift-guard failure
/// messages. A free function, because the orphan rule blocks an inherent impl
/// on a type from another crate.
fn config_variant_name(config: &AppConfig) -> &'static str {
    match config {
        AppConfig::Transmission(_) => "Transmission",
        AppConfig::Sabnzbd(_) => "Sabnzbd",
        AppConfig::Prowlarr(_) => "Prowlarr",
        AppConfig::SshBastion(_) => "SshBastion",
        AppConfig::Seerr(_) => "Seerr",
        AppConfig::Lidarr(_) => "Lidarr",
        AppConfig::Unpackerr(_) => "Unpackerr",
        AppConfig::Cleanuparr(_) => "Cleanuparr",
    }
}

// ── validate_admin_secret_not_derived ──

fn spec_with_admin_secret(app: AppType, secret_name: &str) -> ServarrAppSpec {
    let mut spec = minimal_spec(app);
    spec.admin_credentials = Some(AdminCredentialsSpec {
        secret_name: secret_name.into(),
    });
    spec
}

/// The operator writes `<app>-rpc-password` for a Transmission app. An admin Secret with that
/// name would be overwritten with a hash of its own hash (#848).
#[test]
fn admin_secret_named_like_the_derived_secret_is_rejected_for_transmission() {
    let spec = spec_with_admin_secret(AppType::Transmission, "tx-rpc-password");
    let mut errors = Vec::new();
    validate_admin_secret_not_derived(&spec, Some("tx"), &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("tx-rpc-password"), "got {errors:?}");
}

#[test]
fn other_admin_secret_names_apps_and_missing_names_are_accepted() {
    let mut errors = Vec::new();
    let ok = spec_with_admin_secret(AppType::Transmission, "tx-admin");
    validate_admin_secret_not_derived(&ok, Some("tx"), &mut errors);
    let other_app = spec_with_admin_secret(AppType::Sonarr, "tx-rpc-password");
    validate_admin_secret_not_derived(&other_app, Some("tx"), &mut errors);
    let reserved = spec_with_admin_secret(AppType::Transmission, "tx-rpc-password");
    validate_admin_secret_not_derived(&reserved, None, &mut errors);
    validate_admin_secret_not_derived(
        &minimal_spec(AppType::Transmission),
        Some("tx"),
        &mut errors,
    );
    assert!(errors.is_empty(), "got {errors:?}");
}

// ── validate_houndarr_admin_credentials ──

fn spec_with_houndarr_refs(generic: Option<&str>, legacy: Option<&str>) -> ServarrAppSpec {
    let mut spec = minimal_spec(AppType::Houndarr);
    spec.admin_credentials = generic.map(|name| AdminCredentialsSpec {
        secret_name: name.into(),
    });
    spec.houndarr_sync = Some(HoundarrSyncSpec {
        admin_credentials_secret: legacy.map(str::to_owned),
        ..Default::default()
    });
    spec
}

/// The generic and legacy Houndarr admin references must name the same Secret
/// when both are set (#786). A mismatch would leave sync and bootstrap reading
/// different credentials.
#[test]
fn houndarr_admin_refs_must_agree_when_both_set() {
    let mut errors = Vec::new();
    validate_houndarr_admin_credentials(
        &spec_with_houndarr_refs(Some("houndarr-admin"), Some("old-houndarr-admin")),
        &mut errors,
    );
    assert_eq!(errors.len(), 1, "got {errors:?}");
    assert!(errors[0].contains("houndarr-admin"), "got {errors:?}");
    assert!(errors[0].contains("old-houndarr-admin"), "got {errors:?}");
}

#[test]
fn houndarr_admin_refs_agree_or_single_reference_is_accepted() {
    let mut errors = Vec::new();
    // Both set to the same name.
    validate_houndarr_admin_credentials(
        &spec_with_houndarr_refs(Some("houndarr-admin"), Some("houndarr-admin")),
        &mut errors,
    );
    // Only the generic reference.
    validate_houndarr_admin_credentials(
        &spec_with_houndarr_refs(Some("houndarr-admin"), None),
        &mut errors,
    );
    // Only the legacy reference.
    validate_houndarr_admin_credentials(
        &spec_with_houndarr_refs(None, Some("old-houndarr-admin")),
        &mut errors,
    );
    // Neither reference.
    validate_houndarr_admin_credentials(&spec_with_houndarr_refs(None, None), &mut errors);
    assert!(errors.is_empty(), "got {errors:?}");
}

// ── validate_transmission_settings ──

#[test]
fn transmission_settings_no_config() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_transmission_settings(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn transmission_settings_no_managed_keys() {
    let mut spec = minimal_spec(AppType::Transmission);
    spec.app_config = Some(AppConfig::Transmission(TransmissionConfig {
        settings: serde_json::json!({"speed-limit-down": 100}),
        ..Default::default()
    }));
    let mut errors = Vec::new();
    validate_transmission_settings(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn transmission_settings_with_managed_key() {
    let mut spec = minimal_spec(AppType::Transmission);
    spec.app_config = Some(AppConfig::Transmission(TransmissionConfig {
        settings: serde_json::json!({"rpc-password": "hunter2"}),
        ..Default::default()
    }));
    let mut errors = Vec::new();
    validate_transmission_settings(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("rpc-password"));
}

// ── validate_backup_retention ──

#[test]
fn backup_retention_no_backup() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_backup_retention(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn backup_retention_enabled_positive() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.backup = Some(BackupSpec {
        enabled: true,
        retention_count: 5,
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_backup_retention(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn backup_retention_enabled_zero() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.backup = Some(BackupSpec {
        enabled: true,
        retention_count: 0,
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_backup_retention(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("retentionCount"));
}

// ── validate_indexer_definition_names ──

#[test]
fn indexer_names_no_prowlarr() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_indexer_definition_names(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn indexer_names_valid() {
    let mut spec = minimal_spec(AppType::Prowlarr);
    spec.app_config = Some(AppConfig::Prowlarr(ProwlarrConfig {
        custom_definitions: vec![IndexerDefinition {
            name: "my-indexer".into(),
            content: "yaml: here".into(),
        }],
    }));
    let mut errors = Vec::new();
    validate_indexer_definition_names(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn indexer_names_empty() {
    let mut spec = minimal_spec(AppType::Prowlarr);
    spec.app_config = Some(AppConfig::Prowlarr(ProwlarrConfig {
        custom_definitions: vec![IndexerDefinition {
            name: "".into(),
            content: "yaml: here".into(),
        }],
    }));
    let mut errors = Vec::new();
    validate_indexer_definition_names(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("non-empty"));
}

#[test]
fn indexer_names_special_chars() {
    let mut spec = minimal_spec(AppType::Prowlarr);
    spec.app_config = Some(AppConfig::Prowlarr(ProwlarrConfig {
        custom_definitions: vec![IndexerDefinition {
            name: "my indexer!".into(),
            content: "yaml: here".into(),
        }],
    }));
    let mut errors = Vec::new();
    validate_indexer_definition_names(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("alphanumeric"));
}

// ── validate_backup_schedule ──

#[test]
fn backup_schedule_no_backup_config() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_backup_schedule(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn backup_schedule_empty_string() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.backup = Some(BackupSpec {
        enabled: true,
        schedule: "".into(),
        retention_count: 5,
    });
    let mut errors = Vec::new();
    validate_backup_schedule(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn backup_schedule_whitespace_only() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.backup = Some(BackupSpec {
        enabled: true,
        schedule: "   ".into(),
        retention_count: 5,
    });
    let mut errors = Vec::new();
    validate_backup_schedule(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn backup_schedule_valid_six_field_cron() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.backup = Some(BackupSpec {
        enabled: true,
        schedule: "0 3 * * * *".into(),
        retention_count: 5,
    });
    let mut errors = Vec::new();
    validate_backup_schedule(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn backup_schedule_valid_five_field_cron() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.backup = Some(BackupSpec {
        enabled: true,
        schedule: "0 3 * * *".into(),
        retention_count: 5,
    });
    let mut errors = Vec::new();
    validate_backup_schedule(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn backup_schedule_invalid_cron() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.backup = Some(BackupSpec {
        enabled: true,
        schedule: "not a cron expression".into(),
        retention_count: 5,
    });
    let mut errors = Vec::new();
    validate_backup_schedule(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("valid cron"));
    assert!(errors[0].contains("not a cron expression"));
}

#[test]
fn backup_schedule_invalid_numeric_cron() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.backup = Some(BackupSpec {
        enabled: true,
        schedule: "99 99 99 99 99".into(),
        retention_count: 5,
    });
    let mut errors = Vec::new();
    validate_backup_schedule(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("valid cron"));
}

// ── validate_seerr_migration ──

proptest::proptest! {
    /// Every mix of overrides: admission names exactly the ones that are set.
    #[test]
    fn seerr_migration_names_exactly_the_set_overrides(
        requested in proptest::bool::ANY,
        uid in proptest::bool::ANY,
        gid in proptest::bool::ANY,
        security in proptest::bool::ANY,
        claim in proptest::bool::ANY,
    ) {
        let mut value = serde_json::json!({
            "app": "Seerr",
            "appConfig": { "seerr": { "migrateConfigOwnership": requested } },
        });
        if uid {
            value["uid"] = 2000.into();
        }
        if gid {
            value["gid"] = 2000.into();
        }
        if security {
            value["security"] = serde_json::json!({});
        }
        if claim {
            value["persistence"] = serde_json::json!({ "volumes": [{
                "name": "config", "mountPath": "/app/config", "existingClaimName": "c",
            }]});
        }
        let spec: ServarrAppSpec = serde_json::from_value(value).unwrap();
        let mut errors = Vec::new();
        validate_seerr_migration(&spec, &mut errors);

        let set: Vec<&str> = [
            ("uid", uid),
            ("gid", gid),
            ("security", security),
            ("persistence.volumes[config].existingClaimName", claim),
        ]
        .into_iter()
        .filter_map(|(field, on)| on.then_some(field))
        .collect();
        let expected: Vec<String> = (requested && !set.is_empty())
            .then(|| format!(
                "appConfig.seerr.migrateConfigOwnership cannot be used with: {}",
                set.join(", ")
            ))
            .into_iter()
            .collect();
        proptest::prop_assert_eq!(errors, expected);
    }
}

#[test]
fn download_loop_detection_is_refused_for_an_app_without_history() {
    let spec: ServarrAppSpec = serde_json::from_value(serde_json::json!({
        "app": "Prowlarr",
        "downloadLoopDetection": { "enabled": true },
    }))
    .unwrap();
    let mut errors = Vec::new();
    validate_download_loop_detection(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn seerr_migration_is_refused_beside_an_override() {
    let spec: ServarrAppSpec = serde_json::from_value(serde_json::json!({
        "app": "Seerr",
        "uid": 2000,
        "appConfig": { "seerr": { "migrateConfigOwnership": true } },
    }))
    .unwrap();
    let mut errors = Vec::new();
    validate_seerr_migration(&spec, &mut errors);
    assert_eq!(
        errors,
        ["appConfig.seerr.migrateConfigOwnership cannot be used with: uid"]
    );

    let plain: ServarrAppSpec = serde_json::from_value(serde_json::json!({
        "app": "Seerr",
        "appConfig": { "seerr": { "migrateConfigOwnership": true } },
    }))
    .unwrap();
    errors.clear();
    validate_seerr_migration(&plain, &mut errors);
    assert!(errors.is_empty());
}
