use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::{AppConfig, AppType, ServarrApp};
use std::collections::BTreeMap;

use crate::common;

/// Build an API key Secret for apps whose `apiKeySecret` field is set.
///
/// The caller generates the key (a random hex string) and passes it here.
/// This function only constructs the `Secret` object — it does not check
/// whether the Secret already exists; that gate belongs in the controller.
pub fn build_api_key(app: &ServarrApp, key: &str) -> Option<Secret> {
    let secret_name = app.spec.api_key_secret.as_deref()?;
    Some(Secret {
        metadata: ObjectMeta {
            name: Some(secret_name.to_owned()),
            namespace: Some(common::app_namespace(app)),
            labels: Some(common::labels(app)),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        string_data: Some(BTreeMap::from([("api-key".into(), key.to_owned())])),
        type_: Some("Opaque".into()),
        ..Default::default()
    })
}

/// Build the authorized-keys Secret of an SSH bastion or a file server.
///
/// Each user gets a key in the Secret with their public keys.
pub fn build_authorized_keys(app: &ServarrApp) -> Option<Secret> {
    let users: Vec<(&str, &str)> = match app.spec.app_config {
        Some(AppConfig::SshBastion(ref sc)) if app.spec.app == AppType::SshBastion => {
            crate::ssh_bastion::shell_users(&sc.users)
                .0
                .into_iter()
                .map(|u| (u.name.as_str(), u.public_keys.as_str()))
                .collect()
        }
        Some(AppConfig::FileServer(ref fs)) if app.spec.app == AppType::FileServer => fs
            .users
            .iter()
            .filter(|u| u.is_buildable())
            .map(|u| (u.name.as_str(), u.public_keys.as_str()))
            .collect(),
        _ => return None,
    };

    let mut data = BTreeMap::new();
    for (name, keys) in users {
        if !keys.is_empty() {
            data.insert(name.to_string(), ByteString(keys.as_bytes().to_vec()));
        }
    }

    if data.is_empty() {
        return None;
    }

    Some(Secret {
        metadata: ObjectMeta {
            name: Some(common::child_name(app, "authorized-keys")),
            namespace: Some(common::app_namespace(app)),
            labels: Some(common::labels(app)),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        // Server-side apply keeps a key that `stringData` drops, so a removed public key
        // would stay in the Secret.
        data: Some(data),
        type_: Some("Opaque".into()),
        ..Default::default()
    })
}
