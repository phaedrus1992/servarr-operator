//! A Deployment with a config volume never runs two pods at once (#1167).

use k8s_openapi::api::apps::v1::Deployment;
use servarr_crds::{
    AdminCredentialsSpec, AppType, NfsMount, PersistenceSpec, PvcVolume, ServarrApp, ServarrAppSpec,
};

fn strategy(app_type: AppType) -> Option<String> {
    let mut app = ServarrApp::new(
        "app",
        ServarrAppSpec {
            app: app_type,
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-app".into());
    let deployment = servarr_resources::deployment::build(&app, &Default::default())
        .expect("build the deployment");
    deployment.spec?.strategy?.type_
}

#[test]
fn an_app_with_a_config_volume_is_recreated_on_update() {
    for app_type in [AppType::Sonarr, AppType::Bazarr, AppType::Jellyfin] {
        assert_eq!(
            strategy(app_type.clone()).as_deref(),
            Some("Recreate"),
            "{app_type}"
        );
    }
}

/// Sonarr with its default volumes removed and `volumes` or `nfs_mounts` in their place.
fn build_with(app_type: AppType, persistence: PersistenceSpec) -> Result<Deployment, String> {
    let mut app = ServarrApp::new(
        "app",
        ServarrAppSpec {
            app: app_type,
            persistence: Some(persistence),
            admin_credentials: Some(AdminCredentialsSpec {
                secret_name: "admin".into(),
            }),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-app".into());
    servarr_resources::deployment::build(&app, &Default::default())
}

fn without_config_volume(volumes: Vec<PvcVolume>, nfs_mounts: Vec<NfsMount>) -> PersistenceSpec {
    PersistenceSpec {
        volumes,
        nfs_mounts,
        removed_default_volumes: vec!["config".into()],
    }
}

#[test]
fn a_volume_of_another_name_at_config_is_a_config_volume() {
    let volume = PvcVolume {
        name: "state".into(),
        mount_path: "/config/".into(),
        ..Default::default()
    };
    let deployment = build_with(AppType::Sonarr, without_config_volume(vec![volume], vec![]))
        .expect("build the deployment");
    let spec = deployment.spec.expect("spec");
    assert_eq!(
        spec.strategy.and_then(|s| s.type_).as_deref(),
        Some("Recreate")
    );
}

#[test]
fn an_nfs_mount_at_config_is_the_data_directory() {
    let nfs = NfsMount {
        name: "state".into(),
        server: "nas".into(),
        path: "/export".into(),
        mount_path: "/config".into(),
        ..Default::default()
    };
    let deployment = build_with(AppType::Bazarr, without_config_volume(vec![], vec![nfs]))
        .expect("build the deployment");
    let pod = deployment.spec.and_then(|s| s.template.spec).expect("pod");
    let data_dirs: Vec<_> = pod.containers[0]
        .env
        .iter()
        .flatten()
        .filter(|e| e.name == "DATA_DIR")
        .filter_map(|e| e.value.as_deref())
        .collect();
    assert!(data_dirs.iter().all(|d| *d == "/config"), "{data_dirs:?}");
}

#[test]
fn a_login_that_has_no_config_volume_to_go_to_is_refused() {
    let error = build_with(AppType::Tautulli, without_config_volume(vec![], vec![]))
        .expect_err("Tautulli would start with no login");
    assert!(error.contains("/config"), "{error}");
}

#[test]
fn an_app_without_a_login_step_builds_with_no_config_volume() {
    build_with(AppType::Sabnzbd, without_config_volume(vec![], vec![]))
        .expect("build the deployment");
}
