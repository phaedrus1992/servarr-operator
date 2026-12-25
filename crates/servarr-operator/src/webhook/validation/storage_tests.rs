use servarr_crds::PersistenceSpec;
use servarr_crds::*;

use super::super::testhelpers::minimal_spec;
use super::*;

// ── require_defaults (#716) ──

#[test]
fn require_defaults_ok_returns_defaults_no_error() {
    let mut errors = Vec::new();
    let defaults = AppDefaults::try_for_app(&AppType::Sonarr).unwrap();
    let result = require_defaults(Ok(defaults), &AppType::Sonarr, "persistence", &mut errors);
    assert!(result.is_some());
    assert!(errors.is_empty());
}

#[test]
fn require_defaults_err_pushes_error_and_returns_none() {
    let mut errors = Vec::new();
    let result = require_defaults(
        Err("no image defaults for app: bogus".to_string()),
        &AppType::Sonarr,
        "persistence",
        &mut errors,
    );
    assert!(result.is_none());
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("persistence"), "got: {}", errors[0]);
    assert!(
        errors[0].contains(&AppType::Sonarr.to_string()),
        "got: {}",
        errors[0]
    );
}

// ── validate_persistence_collisions ──

#[test]
fn persistence_collisions_unique_names_and_paths_ok() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![
            PvcVolume {
                name: "config".into(),
                mount_path: "/config".into(),
                ..Default::default()
            },
            PvcVolume {
                name: "data".into(),
                mount_path: "/data".into(),
                ..Default::default()
            },
        ],
        nfs_mounts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_persistence_collisions(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn persistence_collisions_duplicate_volume_name_rejected() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![
            PvcVolume {
                name: "config".into(),
                mount_path: "/config".into(),
                ..Default::default()
            },
            PvcVolume {
                name: "config".into(),
                mount_path: "/config2".into(),
                ..Default::default()
            },
        ],
        nfs_mounts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_persistence_collisions(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("duplicate volume name: 'config'"));
}

#[test]
fn persistence_collisions_duplicate_nfs_name_rejected() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![],
        nfs_mounts: vec![
            NfsMount {
                name: "media".into(),
                server: "nas".into(),
                path: "/media".into(),
                mount_path: "/media".into(),
                ..Default::default()
            },
            NfsMount {
                name: "media".into(),
                server: "nas".into(),
                path: "/media2".into(),
                mount_path: "/media2".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_persistence_collisions(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("duplicate nfsMount name"));
}

/// A volume *name* matching one the operator reserves for itself must be rejected at
/// admission time, not only surfaced later as a reconcile-time error (#485, #486).
#[test]
fn persistence_collisions_reserved_volume_name_rejected() {
    let mut spec = minimal_spec(AppType::Transmission);
    spec.admin_credentials = Some(AdminCredentialsSpec {
        secret_name: "transmission-admin".into(),
    });
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "admin-credentials".into(),
            mount_path: "/unrelated".into(),
            ..Default::default()
        }],
        nfs_mounts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_persistence_collisions(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("reserved by the operator"));
}

/// A mountPath colliding with an operator-reserved mount must be rejected at admission
/// time — previously this only surfaced at reconcile time (#486).
#[test]
fn persistence_collisions_reserved_mount_path_rejected() {
    let mut spec = minimal_spec(AppType::Transmission);
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "override".into(),
            mount_path: "/watch".into(),
            ..Default::default()
        }],
        nfs_mounts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_persistence_collisions(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("reserved by the operator"));
}

/// A `..` segment in a mountPath must be rejected at admission time, matching the
/// reconcile-time behavior added by #487.
#[test]
fn persistence_collisions_parent_segment_rejected() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "scratch".into(),
            mount_path: "/config/../scratch".into(),
            ..Default::default()
        }],
        nfs_mounts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_persistence_collisions(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("must not contain '.' or '..'"));
}

// ── validate_removed_default_volumes ──

#[test]
fn removed_default_volumes_valid_name_ok() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.persistence = Some(PersistenceSpec {
        removed_default_volumes: vec!["downloads".into()],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_removed_default_volumes(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn removed_default_volumes_typo_rejected() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.persistence = Some(PersistenceSpec {
        removed_default_volumes: vec!["download".into()],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_removed_default_volumes(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("download"));
}

#[test]
fn removed_default_volumes_empty_ok() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_removed_default_volumes(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn a_claim_size_that_is_no_quantity_is_refused() {
    let persistence: PersistenceSpec = serde_json::from_value(serde_json::json!({
        "volumes": [
            { "name": "config", "mountPath": "/config", "size": "ten" },
            { "name": "data", "mountPath": "/data", "size": "10Gi" },
            { "name": "unset", "mountPath": "/unset" }
        ]
    }))
    .expect("persistence");
    let mut errors = Vec::new();

    validate_volume_sizes(Some(&persistence), &mut errors);

    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("'config'"), "{errors:?}");
}

#[test]
fn an_nfs_path_with_an_empty_or_dot_part_is_refused() {
    for (path, refused) in [
        ("/", false),
        ("/volume1/tv/", false),
        ("/volume1//tv", true),
        ("/volume1/../tv", true),
        ("/volume1/./tv", true),
    ] {
        let persistence: PersistenceSpec = serde_json::from_value(serde_json::json!({
            "nfsMounts": [{ "name": "tv", "server": "nas", "path": path, "mountPath": "/tv" }]
        }))
        .expect("persistence");
        let mut errors = Vec::new();

        validate_nfs_paths(Some(&persistence), &mut errors);

        assert_eq!(!errors.is_empty(), refused, "{path}: {errors:?}");
    }
}

#[test]
fn a_claim_size_that_is_empty_or_not_above_zero_is_refused() {
    for size in ["", "0", "0Gi", "-1Gi"] {
        let mut errors = Vec::new();
        check_size("size", size, &mut errors);
        assert_eq!(errors.len(), 1, "{size:?}");
    }
}

#[test]
fn an_nfs_path_that_is_relative_is_refused() {
    for path in ["", "tv", "volume1/tv"] {
        let persistence = PersistenceSpec {
            nfs_mounts: vec![NfsMount {
                name: "tv".into(),
                path: path.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut errors = Vec::new();
        validate_nfs_paths(Some(&persistence), &mut errors);
        assert!(
            errors[0].contains("must be absolute"),
            "{path:?}: {errors:?}"
        );
    }
}

proptest::proptest! {
    #[test]
    fn a_claim_size_passes_only_above_zero(
        amount in 0_u32..1000,
        suffix in proptest::sample::select(vec!["", "m", "k", "Mi", "Gi", "Ti"]),
    ) {
        let mut errors = Vec::new();
        check_size("size", &format!("{amount}{suffix}"), &mut errors);
        proptest::prop_assert_eq!(errors.is_empty(), amount > 0, "{:?}", errors);
    }
}

#[test]
fn a_stored_mount_path_with_an_empty_segment_stays() {
    let spec = |paths: &[&str]| -> ServarrAppSpec {
        let volumes: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(i, path)| serde_json::json!({ "name": format!("v{i}"), "mountPath": path }))
            .collect();
        serde_json::from_value(serde_json::json!({
            "app": "Radarr", "persistence": { "volumes": volumes }
        }))
        .expect("spec")
    };
    let mut errors = Vec::new();

    validate_empty_segments(
        &spec(&["/a//b", "/c//d"]),
        Some(&spec(&["/a//b"])),
        &mut errors,
    );

    assert_eq!(errors, ["mountPath '/c//d' must not hold an empty segment"]);
}

proptest::proptest! {
    #[test]
    fn only_the_external_root_may_be_empty(path in "(/|[a-z.]{0,3}){0,4}") {
        let nfs: NfsServerSpec = serde_json::from_value(serde_json::json!({
            "externalServer": "nas", "externalPath": path, "moviesPath": path
        }))
        .expect("nfs");
        let mut errors = Vec::new();

        check_nfs_spec(&nfs, &mut errors);

        let allowed = path == "/" || servarr_crds::check_directory(&path).is_ok();
        let refused = |field: &str| errors.iter().any(|e| e.starts_with(field));
        proptest::prop_assert_eq!(refused("spec.nfs.moviesPath"), !allowed);
        proptest::prop_assert_eq!(
            refused("spec.nfs.externalPath"),
            !allowed && !path.is_empty()
        );
    }
}
