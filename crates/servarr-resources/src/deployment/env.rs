//! The environment variables of the app container.

use k8s_openapi::api::core::v1::{EnvVar, EnvVarSource, SecretKeySelector};
use kube::ResourceExt;
use servarr_crds::*;

/// Env var names that are reserved for the operator on an SSH bastion. `spec.env` cannot set them.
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
    crate::transmission_pod::whitelist_env(&mut env, app);
    for set in &app.spec.env {
        if env.iter().filter(|var| var.name == set.name).count() > 1 {
            tracing::warn!(env = %set.name, app = %app.name_any(),
                "ignoring a spec.env variable that the operator sets itself");
        }
    }
    keep_last_of_each_name(&mut env);
    env
}

/// The API server refuses two variables of one name (#542). The later one wins, so the
/// credentials of the operator replace a variable of `spec.env`.
fn keep_last_of_each_name(env: &mut Vec<EnvVar>) {
    let mut seen = std::collections::HashSet::new();
    env.reverse();
    env.retain(|var| seen.insert(var.name.clone()));
    env.reverse();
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
    let at_config = |path: &&str| super::config_mount::is_config_path(path);
    let config_path = persistence
        .volumes
        .iter()
        .find(|v| v.name == "config")
        .map(|v| v.mount_path.as_str())
        .or_else(|| {
            let volumes = persistence.volumes.iter().map(|v| v.mount_path.as_str());
            let nfs = persistence.nfs_mounts.iter().map(|m| m.mount_path.as_str());
            volumes.chain(nfs).find(at_config)
        });
    if config_path.is_none() && !persistence.volumes.is_empty() {
        tracing::warn!(
            app = %app.spec.app,
            "no persistence volume named 'config' found; \
             defaulting DATA_DIR=/opt/data — set DATA_DIR via spec.env to override"
        );
    }
    let data_dir = config_path.unwrap_or("/opt/data");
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
    // `appConfig.transmission.auth` has no effect on another app type.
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

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn each_name_appears_once_and_keeps_its_last_value(
            names in proptest::collection::vec("[A-C]", 0..8),
        ) {
            let mut env: Vec<EnvVar> = names
                .iter()
                .enumerate()
                .map(|(i, name)| literal(name, i.to_string()))
                .collect();
            keep_last_of_each_name(&mut env);

            for var in &env {
                let last = names.iter().rposition(|n| *n == var.name).expect("name").to_string();
                prop_assert_eq!(var.value.as_deref(), Some(last.as_str()));
            }
            let unique: std::collections::HashSet<_> = names.iter().collect();
            prop_assert_eq!(env.len(), unique.len());
        }
    }
}
