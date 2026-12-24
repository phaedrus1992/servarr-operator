//! The pod of a `FileServer`: one `sshd` settings file, and one read-only mount for
//! each folder of each user.
//! Design: docs/superpowers/specs/2026-12-24-ssh-file-server-design.md

use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::{
    ConfigMap, ConfigMapVolumeSource, EnvVar, PodSpec, SecretVolumeSource, Volume, VolumeMount,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::{
    AppConfig, AppDefaults, AppType, FILE_SERVER_SFTP_PORT, FileUser, HOST_KEYS_VOLUME,
    PersistenceSpec, ServarrApp, folder_segments,
};

use crate::common;

const CONF_KEY: &str = "10-servarr-files.conf";
/// The image includes this directory at the start of `sshd_config`, and the first value
/// of a setting wins.
const CONF_PATH: &str = "/etc/ssh/sshd_config.d/10-servarr-files.conf";
const CONF_VOLUME: &str = "file-server-config";
const KEYS_VOLUME: &str = "authorized-keys";
const RSYNC_PORT: i32 = 2222;

fn users(app: &ServarrApp) -> Vec<&FileUser> {
    match app.spec.app_config {
        Some(AppConfig::FileServer(ref config)) => {
            config.users.iter().filter(|u| u.is_buildable()).collect()
        }
        _ => Vec::new(),
    }
}

/// The users and folders that get nothing, each as `name` or `name:folder`.
pub fn skipped(app: &ServarrApp) -> Vec<String> {
    let Some(AppConfig::FileServer(ref config)) = app.spec.app_config else {
        return Vec::new();
    };
    let persistence = app.spec.persistence.clone().unwrap_or_default();
    let library = library(&persistence);
    let mut skipped = Vec::new();
    for user in &config.users {
        // With no key a user cannot log in. With no library, `allFolders` gives nothing.
        let empty = user.all_folders && library.is_empty();
        if !user.is_buildable() || user.public_keys.is_empty() || empty {
            skipped.push(user.name.clone());
            continue;
        }
        let refused = user
            .folders
            .iter()
            .filter(|folder| folder_mount(user, folder, &library).is_none());
        skipped.extend(refused.map(|folder| format!("{}:{folder}", user.name)));
    }
    skipped
}

/// The `rsync` and SFTP ports. `sshd` matches a user by the port that it listens on.
pub(crate) fn ports(app: &ServarrApp) -> (i32, i32) {
    let defaults = AppDefaults::try_for_app(&AppType::FileServer).ok();
    let service = app
        .spec
        .service
        .as_ref()
        .or(defaults.as_ref().map(|d| &d.service));
    let port = |index: usize, default: i32| {
        service
            .and_then(|s| s.ports.get(index))
            .map_or(default, |p| p.port)
    };
    (port(0, RSYNC_PORT), port(1, FILE_SERVER_SFTP_PORT))
}

fn sshd_conf(users: &[&FileUser], (rsync, sftp): (i32, i32)) -> String {
    let allowed = if users.is_empty() {
        "DenyUsers *".to_string()
    } else {
        let names: Vec<&str> = users.iter().map(|u| u.name.as_str()).collect();
        format!("AllowUsers {}", names.join(" "))
    };
    let blocks: String = users
        .iter()
        .map(|user| {
            let name = &user.name;
            format!(
                "Match User {name} LocalPort {rsync}\n  \
                 ForceCommand /usr/bin/rrsync -ro /srv/users/{name}\n\
                 Match User {name} LocalPort {sftp}\n  \
                 ChrootDirectory /srv/users/{name}\n  \
                 ForceCommand internal-sftp -R\n"
            )
        })
        .collect();
    format!(
        "PasswordAuthentication no\nPermitRootLogin no\nDisableForwarding yes\nPermitTTY no\n\
         PermitUserRC no\n{allowed}\n{blocks}"
    )
}

/// The ConfigMap of the `sshd` settings.
pub fn build_config(app: &ServarrApp) -> Option<ConfigMap> {
    if app.spec.app != AppType::FileServer {
        return None;
    }
    let data = BTreeMap::from([(CONF_KEY.to_string(), sshd_conf(&users(app), ports(app)))]);
    Some(ConfigMap {
        metadata: ObjectMeta {
            name: Some(common::child_name(app, "file-server")),
            namespace: Some(common::app_namespace(app)),
            labels: Some(common::labels(app)),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        data: Some(data),
        ..Default::default()
    })
}

/// The pod volume names of the library, by the name that a folder starts with.
fn library(persistence: &PersistenceSpec) -> BTreeMap<&str, String> {
    let volumes = persistence
        .volumes
        .iter()
        .filter(|v| v.name != HOST_KEYS_VOLUME)
        .map(|v| (v.name.as_str(), v.name.clone()));
    let nfs = persistence
        .nfs_mounts
        .iter()
        .map(|n| (n.name.as_str(), format!("nfs-{}", n.name)));
    volumes.chain(nfs).collect()
}

fn read_only_mount(volume: &str, path: String, sub_path: Option<String>) -> VolumeMount {
    VolumeMount {
        name: volume.to_string(),
        mount_path: path,
        sub_path,
        read_only: Some(true),
        ..Default::default()
    }
}

/// `None` for a folder that is not a plain path below a library volume.
fn folder_mount(
    user: &FileUser,
    folder: &str,
    library: &BTreeMap<&str, String>,
) -> Option<VolumeMount> {
    let segments = folder_segments(folder)?;
    let (first, rest) = segments.split_first()?;
    let rest = rest.join("/");
    Some(read_only_mount(
        library.get(first)?,
        format!("/srv/users/{}/{folder}", user.name),
        (!rest.is_empty()).then_some(rest),
    ))
}

/// One mount for each folder of each user. The list of mounts is the only per-user limit.
fn folder_mounts(users: &[&FileUser], library: &BTreeMap<&str, String>) -> Vec<VolumeMount> {
    let mut mounts = Vec::new();
    for user in users {
        let folders: Vec<&str> = if user.all_folders {
            library.keys().copied().collect()
        } else {
            user.folders.iter().map(String::as_str).collect()
        };
        mounts.extend(
            folders
                .into_iter()
                .filter_map(|folder| folder_mount(user, folder, library)),
        );
    }
    mounts
}

/// The settings file, and one key file for each user. A whole Secret volume has a
/// folder that all users can write, which `sshd` refuses for a key file.
fn file_mounts(users: &[&FileUser]) -> Vec<VolumeMount> {
    let keys = users.iter().filter(|u| !u.public_keys.is_empty()).map(|u| {
        read_only_mount(
            KEYS_VOLUME,
            format!("/etc/authorized_keys/{}", u.name),
            Some(u.name.clone()),
        )
    });
    std::iter::once(read_only_mount(
        CONF_VOLUME,
        CONF_PATH.into(),
        Some(CONF_KEY.into()),
    ))
    .chain(keys)
    .collect()
}

fn file_volumes(app: &ServarrApp, users: &[&FileUser]) -> Vec<Volume> {
    let mut volumes = vec![Volume {
        name: CONF_VOLUME.into(),
        config_map: Some(ConfigMapVolumeSource {
            name: common::child_name(app, "file-server"),
            ..Default::default()
        }),
        ..Default::default()
    }];
    if users.iter().any(|u| !u.public_keys.is_empty()) {
        volumes.push(Volume {
            name: KEYS_VOLUME.into(),
            secret: Some(SecretVolumeSource {
                secret_name: Some(common::child_name(app, "authorized-keys")),
                default_mode: Some(0o644),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    volumes
}

/// Turns the generic pod into the file server pod. The library volumes are mounted only
/// below the folder of each user, never at their own `mountPath`.
pub(crate) fn customize(app: &ServarrApp, persistence: &PersistenceSpec, pod: &mut PodSpec) {
    if app.spec.app != AppType::FileServer {
        return;
    }
    let users = users(app);
    let library = library(persistence);
    pod.volumes
        .get_or_insert_default()
        .extend(file_volumes(app, &users));
    let Some(container) = pod.containers.first_mut() else {
        return;
    };
    let (rsync, sftp) = ports(app);
    container.args = Some(crate::ssh_bastion::sshd_args(&[rsync, sftp]));
    let mounts = container.volume_mounts.get_or_insert_default();
    mounts.retain(|m| !library.values().any(|volume| *volume == m.name));
    mounts.extend(folder_mounts(&users, &library));
    mounts.extend(file_mounts(&users));

    let accounts: Vec<String> = users
        .iter()
        .map(|u| format!("{}:{}:{}:/bin/sh", u.name, u.uid, u.gid))
        .collect();
    let env = container.env.get_or_insert_default();
    env.retain(|e| e.name != "SSH_USERS" && e.name != "SSH_GROUPS");
    env.push(EnvVar {
        name: "SSH_USERS".into(),
        value: Some(accounts.join(",")),
        ..Default::default()
    });
}
