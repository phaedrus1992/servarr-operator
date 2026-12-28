//! The Transmission parts of the pod: the watch folder and the start script.

use k8s_openapi::api::core::v1::{EnvVar, VolumeMount};
use servarr_crds::{AppConfig, AppType, ServarrApp};

/// The source addresses that may call the RPC of an app with no credentials.
pub(crate) const RPC_WHITELIST: &str = "127.0.0.1,::1,10.*,172.*,192.168.*";

/// The image turns the RPC whitelist off unless `WHITELIST` is set. An app with no
/// credentials has no other restriction, so it keeps the whitelist (#891).
pub(crate) fn whitelist_env(env: &mut Vec<EnvVar>, app: &ServarrApp) {
    if !matches!(app.spec.app, AppType::Transmission) || env.iter().any(|v| v.name == "WHITELIST") {
        return;
    }
    let legacy_auth = matches!(
        app.spec.app_config,
        Some(AppConfig::Transmission(ref tc)) if tc.auth.is_some()
    );
    if app.spec.admin_credentials.is_none() && !legacy_auth {
        env.push(EnvVar {
            name: "WHITELIST".into(),
            value: Some(RPC_WHITELIST.into()),
            ..Default::default()
        });
    }
}

/// The `appConfig.transmission.settings` that the user wrote, when there are any.
fn user_settings(app: &ServarrApp) -> Option<&serde_json::Map<String, serde_json::Value>> {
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

/// The user keys as the daemon gets them. The health probe calls from the loopback address,
/// so a whitelist of the user keeps that address.
pub fn effective_user_settings(app: &ServarrApp) -> serde_json::Map<String, serde_json::Value> {
    let mut settings = user_settings(app).cloned().unwrap_or_default();
    if let Some(serde_json::Value::String(list)) = settings.get_mut("rpc-whitelist")
        && !list.split(',').any(|entry| entry.trim() == "127.0.0.1")
    {
        *list = format!("127.0.0.1,::1,{list}");
    }
    settings
}

/// The `settings.json` keys of `appConfig.transmission.peerPort`.
pub(crate) fn peer_port_settings(app: &ServarrApp) -> serde_json::Map<String, serde_json::Value> {
    let mut settings = serde_json::Map::new();
    if let Some(AppConfig::Transmission(ref tc)) = app.spec.app_config
        && let Some(ref peer) = tc.peer_port
    {
        settings.insert("peer-port".into(), peer.port.into());
        settings.insert(
            "peer-port-random-on-start".into(),
            peer.random_on_start.into(),
        );
        if peer.random_on_start {
            settings.insert("peer-port-random-low".into(), peer.random_low.into());
            settings.insert("peer-port-random-high".into(), peer.random_high.into());
        }
    }
    settings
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
        // init-transmission-config has no s6-rc dependency on init-envfile, so the two run
        // in parallel. It can then miss FILE__USER and FILE__PASS and write
        // rpc-authentication-required=false, which the start script fixes only after the
        // daemon may have read the file. This marker makes the order explicit.
        mounts.push(read_only_file(
            "scripts",
            "/etc/s6-overlay/s6-rc.d/init-transmission-config/dependencies.d/init-envfile",
            "init-envfile-dep",
        ));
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

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use servarr_crds::{ServarrAppSpec, TransmissionConfig};

    fn with_whitelist(list: &str) -> ServarrApp {
        ServarrApp::new(
            "tx",
            ServarrAppSpec {
                app: AppType::Transmission,
                app_config: Some(AppConfig::Transmission(TransmissionConfig {
                    settings: serde_json::json!({ "rpc-whitelist": list }),
                    ..Default::default()
                })),
                ..Default::default()
            },
        )
    }

    proptest! {
        #[test]
        fn the_whitelist_keeps_loopback_and_does_not_change_twice(list in "[0-9.*, :]{0,40}") {
            let once = effective_user_settings(&with_whitelist(&list));
            let text = once["rpc-whitelist"].as_str().unwrap_or_default().to_string();
            prop_assert!(text.split(',').any(|entry| entry.trim() == "127.0.0.1"));
            prop_assert!(text.ends_with(&list));
            prop_assert_eq!(effective_user_settings(&with_whitelist(&text)), once);
        }
    }
}
