//! The init containers follow the volume that holds `/config`.

use k8s_openapi::api::core::v1::{Container, VolumeMount};

const CONFIG: &str = "config";

/// Point the `config` mount of each init container at what the app mounts at `/config`.
///
/// Persistence can drop the `config` volume and put an NFS mount there. With nothing at
/// `/config`, a container that writes the config has nothing to write to.
pub(super) fn follow(init: &mut Vec<Container>, app_mounts: &[VolumeMount]) {
    if app_mounts.iter().any(|m| m.name == CONFIG) {
        return;
    }
    let uses_config = |c: &Container| c.volume_mounts.iter().flatten().any(|m| m.name == CONFIG);
    let Some(target) = app_mounts.iter().find(|m| m.mount_path == "/config") else {
        init.retain(|c| !uses_config(c));
        return;
    };
    for mount in init
        .iter_mut()
        .flat_map(|c| c.volume_mounts.iter_mut().flatten())
    {
        if mount.name == CONFIG {
            mount.name.clone_from(&target.name);
            mount.sub_path.clone_from(&target.sub_path);
        }
    }
}
