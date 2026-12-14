//! Storage-class resolution for protected config claims (#820).

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::{AppType, PvcVolume, ServarrApp, ServarrAppSpec};

fn app_with_volume(app_type: AppType, vol: PvcVolume) -> ServarrApp {
    let mut app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("media-cleanuparr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-820".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: app_type,
            ..Default::default()
        },
        status: None,
    };
    app.spec.persistence = Some(servarr_crds::PersistenceSpec {
        volumes: vec![vol],
        ..Default::default()
    });
    app
}

fn config_volume() -> PvcVolume {
    PvcVolume {
        name: "config".into(),
        mount_path: "/config".into(),
        size: "1Gi".into(),
        ..Default::default()
    }
}

#[test]
fn explicit_class_wins_over_operator_default() {
    let mut vol = config_volume();
    vol.storage_class = "fast-local".into();
    let app = app_with_volume(AppType::Cleanuparr, vol);

    let plan = servarr_resources::pvc::build_all(&app, Some("default-local")).unwrap();

    assert_eq!(
        plan.claims[0]
            .spec
            .as_ref()
            .unwrap()
            .storage_class_name
            .as_deref(),
        Some("fast-local")
    );
    assert!(plan.blocked_config_claims.is_empty());
}

#[test]
fn operator_default_fills_a_protected_config_volume() {
    let app = app_with_volume(AppType::Cleanuparr, config_volume());

    let plan = servarr_resources::pvc::build_all(&app, Some("openebs-hostpath")).unwrap();

    assert_eq!(
        plan.claims[0]
            .spec
            .as_ref()
            .unwrap()
            .storage_class_name
            .as_deref(),
        Some("openebs-hostpath")
    );
}

#[test]
fn protected_config_volume_is_refused_without_a_class() {
    let app = app_with_volume(AppType::Houndarr, config_volume());

    let plan = servarr_resources::pvc::build_all(&app, None).unwrap();

    assert!(plan.claims.is_empty(), "no claim may be created");
    assert_eq!(
        plan.blocked_config_claims,
        vec![("config".to_string(), "media-cleanuparr-config".to_string())]
    );
}

#[test]
fn allow_cluster_default_opts_a_protected_volume_in() {
    let mut vol = config_volume();
    vol.allow_cluster_default = true;
    let app = app_with_volume(AppType::Unpackerr, vol);

    let plan = servarr_resources::pvc::build_all(&app, None).unwrap();

    assert!(plan.blocked_config_claims.is_empty());
    assert_eq!(
        plan.claims[0].spec.as_ref().unwrap().storage_class_name,
        None
    );
}

#[test]
fn unprotected_volume_keeps_the_cluster_default() {
    let vol = PvcVolume {
        name: "downloads".into(),
        mount_path: "/downloads".into(),
        ..Default::default()
    };
    let app = app_with_volume(AppType::Sabnzbd, vol);

    let plan = servarr_resources::pvc::build_all(&app, Some("openebs-hostpath")).unwrap();

    assert_eq!(
        plan.claims[0].spec.as_ref().unwrap().storage_class_name,
        None
    );
    assert!(plan.protected_claims.is_empty());
}

#[test]
fn existing_claim_skips_creation_and_resolution() {
    let mut vol = config_volume();
    vol.existing_claim_name = Some("my-old-config".into());
    let app = app_with_volume(AppType::Cleanuparr, vol);

    let plan = servarr_resources::pvc::build_all(&app, None).unwrap();

    let names: Vec<&str> = plan
        .claims
        .iter()
        .filter_map(|c| c.metadata.name.as_deref())
        .collect();
    assert!(
        !names.contains(&"media-cleanuparr-config"),
        "an existing claim must not be created again: {names:?}"
    );
    assert!(plan.blocked_config_claims.is_empty());
    assert!(plan.protected_claims.is_empty());
}

#[test]
fn a_refused_config_claim_is_still_named_for_orphan_cleanup() {
    // Orphan cleanup detaches ownerReferences by name before it deletes a child. A refused
    // claim must appear there, or the API server garbage-collects the config data (#820).
    let app = app_with_volume(AppType::Cleanuparr, config_volume());

    let plan = servarr_resources::pvc::build_all(&app, None).unwrap();

    assert_eq!(
        plan.blocked_config_claims,
        vec![("config".to_string(), "media-cleanuparr-config".to_string())]
    );
    assert!(
        plan.claim_names
            .contains(&"media-cleanuparr-config".to_string()),
        "claim_names must hold the refused claim: {:?}",
        plan.claim_names
    );
}

#[test]
fn houndarr_config_mounted_at_data_is_still_protected() {
    // Houndarr mounts its config at /data (#606); classification follows the volume name.
    let vol = PvcVolume {
        name: "config".into(),
        mount_path: "/data".into(),
        size: "1Gi".into(),
        ..Default::default()
    };
    let app = app_with_volume(AppType::Houndarr, vol);

    let plan = servarr_resources::pvc::build_all(&app, None).unwrap();

    assert_eq!(
        plan.blocked_config_claims,
        vec![("config".to_string(), "media-cleanuparr-config".to_string())]
    );
}

#[test]
fn ssh_home_claims_are_in_claim_names() {
    // Orphan cleanup detaches every name here; a missing one is garbage-collected with the
    // child, and a shell user's ~/.ssh is real state (#820).
    let mut app = app_with_volume(
        AppType::SshBastion,
        PvcVolume {
            name: "host-keys".into(),
            mount_path: "/etc/ssh/keys".into(),
            ..Default::default()
        },
    );
    app.spec.app_config = Some(servarr_crds::AppConfig::SshBastion(
        servarr_crds::SshBastionConfig {
            users: vec![servarr_crds::SshUser {
                name: "ranger".into(),
                uid: 1000,
                gid: 1000,
                mode: servarr_crds::SshMode::Shell,
                restricted_rsync: None,
                public_keys: String::new(),
                shell: None,
            }],
            ..Default::default()
        },
    ));

    let plan = servarr_resources::pvc::build_all(&app, None).unwrap();

    assert!(
        plan.claim_names
            .contains(&"media-cleanuparr-ssh-home-ranger".to_string())
            || plan
                .claim_names
                .iter()
                .any(|n| n.contains("ssh-home-ranger")),
        "ssh-home claim missing from claim_names: {:?}",
        plan.claim_names
    );
}
