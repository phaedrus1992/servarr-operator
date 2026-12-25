//! The environment variables of the app container.

use k8s_openapi::api::core::v1::{EnvVar, EnvVarSource, SecretKeySelector};
use kube::ResourceExt;
use servarr_crds::*;

/// Env var names that the operator sets for SSH bastion security. `spec.env` cannot set them.
const SSH_MANAGED_ENV: &[&str] = &[
    "SSH_USERS",
    "SSH_ENABLE_PASSWORD_AUTH",
    "TCP_FORWARDING",
    "GATEWAY_PORTS",
    "SFTP_MODE",
    "SFTP_CHROOT",
];

pub(super) fn build_env_vars(
    app: &ServarrApp,
    defaults: &AppDefaults,
    uid: i64,
    gid: i64,
    persistence: &PersistenceSpec,
) -> Vec<EnvVar> {
    let security = app.spec.security.as_ref().unwrap_or(&defaults.security);
    let mut env = Vec::new();
    if matches!(security.profile_type, SecurityProfileType::LinuxServer) {
        env.push(literal("PUID", uid.to_string()));
        env.push(literal("PGID", gid.to_string()));
    }
    env.extend(
        defaults
            .env
            .iter()
            .map(|e| literal(&e.name, e.value.clone())),
    );
    // Before the user env, so spec.env can override DATA_DIR.
    if matches!(app.spec.app, AppType::Maintainerr) {
        set_data_dir(&mut env, app, persistence);
    }
    apply_user_env(&mut env, app);
    ssh_bastion_env(&mut env, app);
    api_key_env(&mut env, app);
    transmission_auth_env(&mut env, app);
    env
}

fn literal(name: &str, value: impl Into<String>) -> EnvVar {
    EnvVar {
        name: name.into(),
        value: Some(value.into()),
        ..Default::default()
    }
}

fn from_secret(name: &str, secret_name: &str, key: &str) -> EnvVar {
    EnvVar {
        name: name.into(),
        value_from: Some(EnvVarSource {
            secret_key_ref: Some(SecretKeySelector {
                name: secret_name.into(),
                key: key.into(),
                optional: Some(false),
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn set_data_dir(env: &mut Vec<EnvVar>, app: &ServarrApp, persistence: &PersistenceSpec) {
    let config_vol = persistence.volumes.iter().find(|v| v.name == "config");
    if config_vol.is_none() && !persistence.volumes.is_empty() {
        tracing::warn!(
            app = %app.spec.app,
            "no persistence volume named 'config' found; \
             defaulting DATA_DIR=/opt/data — set DATA_DIR via spec.env to override"
        );
    }
    let data_dir = config_vol.map_or("/opt/data", |v| v.mount_path.as_str());
    env.retain(|e| e.name != "DATA_DIR");
    env.push(literal("DATA_DIR", data_dir));
}

/// A user variable replaces a default of the same name.
fn apply_user_env(env: &mut Vec<EnvVar>, app: &ServarrApp) {
    for e in &app.spec.env {
        if matches!(app.spec.app, AppType::SshBastion) && SSH_MANAGED_ENV.contains(&e.name.as_str())
        {
            tracing::warn!(
                env = %e.name,
                app = %app.spec.app,
                "ignoring user env var that conflicts with operator-managed SSH setting"
            );
            continue;
        }
        env.retain(|existing| existing.name != e.name);
        env.push(literal(&e.name, e.value.clone()));
    }
}

fn ssh_bastion_env(env: &mut Vec<EnvVar>, app: &ServarrApp) {
    let Some(AppConfig::SshBastion(ref sc)) = app.spec.app_config else {
        return;
    };
    // SSH_USERS: user1:uid1:gid1:shell,user2:uid2:gid2:shell
    let users: Vec<String> = sc
        .users
        .iter()
        .map(crate::ssh_bastion::ssh_users_entry)
        .collect();
    env.push(literal("SSH_USERS", users.join(",")));
    if !sc.enable_password_auth {
        env.push(literal("SSH_ENABLE_PASSWORD_AUTH", "false"));
    }
    env.push(literal("TCP_FORWARDING", "true"));
    if sc.gateway_ports {
        env.push(literal("GATEWAY_PORTS", "true"));
    }
    if !sc.motd.is_empty() {
        env.push(literal("MOTD", sc.motd.clone()));
    }
}

/// The .NET *arr apps take their API key from the Secret at the first start, through the
/// double-underscore override of ASP.NET Core.
fn api_key_env(env: &mut Vec<EnvVar>, app: &ServarrApp) {
    let Some(ref secret_name) = app.spec.api_key_secret else {
        return;
    };
    let name = match app.spec.app {
        AppType::Sonarr => "SONARR__AUTH__APIKEY",
        AppType::Radarr => "RADARR__AUTH__APIKEY",
        AppType::Lidarr => "LIDARR__AUTH__APIKEY",
        AppType::Prowlarr => "PROWLARR__AUTH__APIKEY",
        _ => return,
    };
    env.push(from_secret(name, secret_name, "api-key"));
}

/// `adminCredentials` outranks the legacy `appConfig.transmission.auth` block. Both at once give
/// duplicate `USER` and `PASS` variables, and the API server rejects the apply (#542).
fn transmission_auth_env(env: &mut Vec<EnvVar>, app: &ServarrApp) {
    // Both blocks check the app type, so a CR whose `app` and `appConfig` disagree, which only a
    // cluster without the webhook accepts, keeps one of them.
    if !matches!(app.spec.app, AppType::Transmission) {
        return;
    }
    let legacy = match app.spec.app_config {
        Some(AppConfig::Transmission(ref tc)) => tc.auth.as_ref(),
        _ => None,
    };
    if let Some(ref ac) = app.spec.admin_credentials {
        // LSIO's init-envfile reads the FILE__ paths into the s6 environment. A secretKeyRef
        // variable does not reach it, because s6 overwrites USER. The USER and PASS variables
        // serve the exec probe. `build_volumes` adds the volume.
        env.push(literal("FILE__USER", "/run/secrets/admin/username"));
        env.push(literal("FILE__PASS", "/run/secrets/admin/password"));
        env.push(from_secret("USER", &ac.secret_name, "username"));
        env.push(from_secret("PASS", &ac.secret_name, "password"));
        if legacy.is_some() {
            tracing::warn!(
                app = %app.name_any(),
                "appConfig.transmission.auth is deprecated since v1.3; spec.adminCredentials \
                 takes precedence — skipping legacy auth block (adminCredentials already \
                 provides USER/PASS)"
            );
        }
    } else if let Some(auth) = legacy {
        env.push(from_secret("USER", &auth.secret_name, "USER"));
        env.push(from_secret("PASS", &auth.secret_name, "PASS"));
    }
}
