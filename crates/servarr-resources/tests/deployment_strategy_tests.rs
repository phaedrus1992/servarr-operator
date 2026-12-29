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

#[test]
fn the_name_of_the_scratch_volume_is_reserved() {
    let app = ServarrAppSpec {
        app: AppType::Sabnzbd,
        ..Default::default()
    };
    let reserved = servarr_crds::operator_reserved_volume_names(&app);
    assert!(reserved.contains(&"config-scratch"), "{reserved:?}");
}

#[test]
fn a_root_migration_does_not_run_on_a_volume_of_the_user() {
    let claim = PvcVolume {
        name: "state".into(),
        mount_path: "/app/config/".into(),
        existing_claim_name: Some("theirs".into()),
        ..Default::default()
    };
    let nfs = NfsMount {
        name: "share".into(),
        server: "nas".into(),
        path: "/export".into(),
        mount_path: "/app/config".into(),
        ..Default::default()
    };
    for persistence in [
        without_config_volume(vec![claim], vec![]),
        without_config_volume(vec![], vec![nfs]),
    ] {
        let spec = ServarrAppSpec {
            app: AppType::Seerr,
            persistence: Some(persistence),
            ..Default::default()
        };
        assert!(!servarr_resources::seerr_migration::blockers(&spec).is_empty());
    }
}

proptest::proptest! {
    #[test]
    fn each_mount_has_one_volume_and_each_path_one_mount(
        app_type in proptest::sample::select(vec![
            AppType::Bazarr, AppType::Sabnzbd, AppType::Tautulli, AppType::Transmission,
        ]),
        config_at in proptest::option::of(proptest::sample::select(vec![
            "/config", "/config/", "/data",
        ])),
        other in proptest::option::of(proptest::sample::select(vec!["/config", "/media"])),
    ) {
        let volume = |name: &str, path: &str| PvcVolume {
            name: name.into(),
            mount_path: path.into(),
            ..Default::default()
        };
        let volumes: Vec<PvcVolume> = config_at
            .map(|path| volume("config", path))
            .into_iter()
            .chain(other.filter(|p| !config_at.is_some_and(|c| c.starts_with(p)))
                .map(|path| volume("other", path)))
            .collect();
        let persistence = PersistenceSpec {
            removed_default_volumes: vec!["config".into(), "downloads".into()],
            volumes,
            nfs_mounts: vec![],
        };
        let deployment = build_with(app_type, persistence).expect("build the deployment");
        let pod = deployment.spec.and_then(|s| s.template.spec).expect("pod");
        let volumes: Vec<&str> = pod.volumes.iter().flatten().map(|v| v.name.as_str()).collect();
        for name in &volumes {
            proptest::prop_assert_eq!(volumes.iter().filter(|n| *n == name).count(), 1);
        }
        for container in pod.containers.iter().chain(pod.init_containers.iter().flatten()) {
            let mounts: Vec<_> = container.volume_mounts.iter().flatten().collect();
            for mount in &mounts {
                proptest::prop_assert!(volumes.contains(&mount.name.as_str()), "{}", mount.name);
                let path = mount.mount_path.trim_end_matches('/');
                let same = mounts.iter().filter(|m| m.mount_path.trim_end_matches('/') == path);
                proptest::prop_assert_eq!(same.count(), 1, "{}", path);
            }
        }
    }
}
