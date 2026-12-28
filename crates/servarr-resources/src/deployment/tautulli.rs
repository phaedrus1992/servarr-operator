//! The init container that writes the admin login of Tautulli.

use k8s_openapi::api::core::v1::{
    Container, EnvVar, EnvVarSource, SecretKeySelector, SecurityContext, VolumeMount,
};

fn secret_env(name: &str, secret: &str, key: &str) -> EnvVar {
    EnvVar {
        name: name.into(),
        value_from: Some(EnvVarSource {
            secret_key_ref: Some(SecretKeySelector {
                name: secret.into(),
                key: key.into(),
                optional: Some(false),
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn mount(name: &str, path: &str, read_only: bool) -> VolumeMount {
    VolumeMount {
        name: name.into(),
        mount_path: path.into(),
        read_only: Some(read_only),
        ..Default::default()
    }
}

/// Run the script of the `tautulli-scripts` volume with the image of Tautulli, which holds the
/// hash module that the script uses.
pub(super) fn credentials_init(
    image: &str,
    secret: &str,
    security_context: SecurityContext,
) -> Container {
    Container {
        name: "tautulli-credentials".into(),
        image: Some(image.to_string()),
        command: Some(vec![
            "python3".into(),
            "-B".into(),
            "/tautulli-scripts/tautulli-credentials.py".into(),
        ]),
        env: Some(vec![
            secret_env("TAUTULLI_USERNAME", secret, "username"),
            secret_env("TAUTULLI_PASSWORD", secret, "password"),
        ]),
        security_context: Some(security_context),
        volume_mounts: Some(vec![
            mount("config", "/config", false),
            mount("tautulli-scripts", "/tautulli-scripts", true),
        ]),
        ..Default::default()
    }
}
