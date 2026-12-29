//! The init containers write where the app reads.

use k8s_openapi::api::core::v1::{Container, EmptyDirVolumeSource, Volume, VolumeMount};

const CONFIG: &str = "config";
/// The volume that the app and an init container share when nothing else is at their path.
const SCRATCH: &str = "config-scratch";

pub(super) fn is_config_path(path: &str) -> bool {
    path.trim_end_matches('/') == "/config"
}

/// Point each `config` mount of the init containers at what the app mounts at the same path.
///
/// Persistence can drop the `config` volume, mount it elsewhere, or put an NFS mount in its
/// place. When the app mounts nothing at the path, the two share an empty volume that lasts as
/// long as the pod, so the app reads what the init container wrote.
pub(super) fn follow(
    app: &str,
    init: &mut [Container],
    app_mounts: &mut Vec<VolumeMount>,
    volumes: &mut Vec<Volume>,
) {
    let config_mounts = init
        .iter_mut()
        .flat_map(|c| c.volume_mounts.iter_mut().flatten())
        .filter(|m| m.name == CONFIG);
    for mount in config_mounts {
        let same_path = |m: &&VolumeMount| {
            m.mount_path.trim_end_matches('/') == mount.mount_path.trim_end_matches('/')
        };
        if let Some(target) = app_mounts.iter().find(same_path) {
            mount.name.clone_from(&target.name);
            mount.sub_path.clone_from(&target.sub_path);
            continue;
        }
        tracing::warn!(
            %app,
            path = %mount.mount_path,
            "nothing is mounted at this path, so the pod gets an empty volume that it loses"
        );
        volumes.push(Volume {
            name: SCRATCH.into(),
            empty_dir: Some(EmptyDirVolumeSource::default()),
            ..Default::default()
        });
        mount.name = SCRATCH.into();
        app_mounts.push(VolumeMount {
            name: SCRATCH.into(),
            mount_path: mount.mount_path.clone(),
            ..Default::default()
        });
    }
}
