//! The init containers follow the volume that holds `/config`.

use k8s_openapi::api::core::v1::{Container, VolumeMount};

const CONFIG: &str = "config";

/// An init container that writes the login of the app. Without it the app starts open.
const WRITES_LOGIN: &str = "tautulli-credentials";

pub(super) fn is_config_path(path: &str) -> bool {
    path.trim_end_matches('/') == "/config"
}

/// Point the `config` mount of each init container at what the app mounts at `/config`.
///
/// Persistence can drop the `config` volume and put an NFS mount there. With nothing at
/// `/config`, a container that writes the config has nothing to write to.
///
/// # Errors
///
/// Nothing is mounted at `/config`, and an init container has to write the login there.
pub(super) fn follow(init: &mut Vec<Container>, app_mounts: &[VolumeMount]) -> Result<(), String> {
    if app_mounts.iter().any(|m| m.name == CONFIG) {
        return Ok(());
    }
    let uses_config = |c: &Container| c.volume_mounts.iter().flatten().any(|m| m.name == CONFIG);
    let Some(target) = app_mounts.iter().find(|m| is_config_path(&m.mount_path)) else {
        if init
            .iter()
            .any(|c| c.name == WRITES_LOGIN && uses_config(c))
        {
            return Err(
                "adminCredentials needs a volume at /config, and the app has none there. Keep \
                 the config volume, or mount another volume at /config"
                    .to_string(),
            );
        }
        for container in init.iter().filter(|c| uses_config(c)) {
            tracing::warn!(
                container = %container.name,
                "nothing is mounted at /config, so the init container does not run"
            );
        }
        init.retain(|c| !uses_config(c));
        return Ok(());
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
    Ok(())
}
