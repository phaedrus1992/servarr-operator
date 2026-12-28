//! A Deployment with a config volume never runs two pods at once (#1167).

use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::Container;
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

/// An app of `app_type` with the given persistence and an admin account.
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
    let deployment = build_with(
        AppType::Maintainerr,
        without_config_volume(vec![], vec![nfs]),
    )
    .expect("build the deployment");
    let pod = deployment.spec.and_then(|s| s.template.spec).expect("pod");
    let data_dirs: Vec<_> = pod.containers[0]
        .env
        .iter()
        .flatten()
        .filter(|e| e.name == "DATA_DIR")
        .filter_map(|e| e.value.as_deref())
        .collect();
    assert_eq!(data_dirs, ["/config"]);
}

/// The volume that `path` is mounted from, in the app and in the init container `init`.
fn volumes_at(deployment: Deployment, init: &str, path: &str) -> (String, String) {
    let pod = deployment.spec.and_then(|s| s.template.spec).expect("pod");
    let at_path = |c: &Container| {
        let mounts = c.volume_mounts.iter().flatten();
        let mut names = mounts.filter(|m| m.mount_path.trim_end_matches('/') == path);
        let name = names.next().expect("a mount at the path").name.clone();
        assert!(names.next().is_none(), "one mount at {path}");
        name
    };
    let init = pod
        .init_containers
        .iter()
        .flatten()
        .find(|c| c.name == init)
        .expect("the init container");
    let found = (at_path(&pod.containers[0]), at_path(init));
    let volumes = pod.volumes.iter().flatten();
    assert_eq!(volumes.filter(|v| v.name == found.1).count(), 1);
    found
}

#[test]
fn an_init_step_and_the_app_share_an_empty_volume_when_nothing_is_at_config() {
    for (app_type, init) in [
        (AppType::Tautulli, "tautulli-credentials"),
        (AppType::Bazarr, "bazarr-init"),
        (AppType::Sabnzbd, "apply-whitelist"),
    ] {
        let deployment = build_with(app_type, without_config_volume(vec![], vec![]))
            .expect("build the deployment");
        let (app, step) = volumes_at(deployment, init, "/config");
        assert_eq!(
            (app.as_str(), step.as_str()),
            ("config-scratch", "config-scratch")
        );
    }
}

#[test]
fn a_config_volume_at_another_path_does_not_hide_the_login() {
    let elsewhere = PvcVolume {
        name: "config".into(),
        mount_path: "/data".into(),
        ..Default::default()
    };
    let deployment = build_with(
        AppType::Tautulli,
        PersistenceSpec {
            volumes: vec![elsewhere],
            ..Default::default()
        },
    )
    .expect("build the deployment");
    let (app, step) = volumes_at(deployment, "tautulli-credentials", "/config");
    assert_eq!(app, step);
    assert_eq!(step, "config-scratch");
}
