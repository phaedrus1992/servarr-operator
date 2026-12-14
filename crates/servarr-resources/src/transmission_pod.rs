//! The Transmission parts of the pod: the watch folder and the start script.

use k8s_openapi::api::core::v1::VolumeMount;
use servarr_crds::{AppConfig, AppType, ServarrApp};

/// The `appConfig.transmission.settings` that the user wrote, when there are any.
pub(crate) fn user_settings(
    app: &ServarrApp,
) -> Option<&serde_json::Map<String, serde_json::Value>> {
    match app.spec.app_config {
        Some(AppConfig::Transmission(ref tc)) => tc.settings.as_object().filter(|m| !m.is_empty()),
        _ => None,
    }
}

fn read_only_file(volume: &str, path: &str, sub_path: &str) -> VolumeMount {
    VolumeMount {
        name: volume.into(),
        mount_path: path.into(),
        sub_path: Some(sub_path.into()),
        read_only: Some(true),
        ..Default::default()
    }
}

pub(crate) fn volume_mounts(app: &ServarrApp) -> Vec<VolumeMount> {
    if !matches!(app.spec.app, AppType::Transmission) {
        return Vec::new();
    }
    let mut mounts = vec![VolumeMount {
        name: "watch".into(),
        mount_path: "/watch".into(),
        ..Default::default()
    }];
    let has_user_settings = user_settings(app).is_some();
    if app.spec.admin_credentials.is_some() {
        // The init container and the start script both read the credentials.
        mounts.push(VolumeMount {
            name: "admin-credentials".into(),
            mount_path: "/run/secrets/admin".into(),
            read_only: Some(true),
            ..Default::default()
        });
    }
    if has_user_settings {
        mounts.push(read_only_file(
            "scripts",
            "/run/servarr/settings-user.json",
            "settings-user.json",
        ));
    }
    if has_user_settings || app.spec.admin_credentials.is_some() {
        // The image runs custom-cont-init.d after it writes its own settings.
        mounts.push(read_only_file(
            "scripts",
            "/custom-cont-init.d/99-transmission-auth.sh",
            "99-transmission-auth.sh",
        ));
    }
    mounts
}
