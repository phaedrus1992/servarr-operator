//! The admin account that the operator last applied to an app that needs the old password
//! to set a new one.

use super::*;
use crate::apply_error::apply_error;
use servarr_resources::common::metadata;

fn secret_name(app: &ServarrApp) -> String {
    servarr_resources::common::child_name(app, "applied-admin")
}

/// The password that the last pass applied, or `None` before the first one.
///
/// # Errors
///
/// A Secret that exists and cannot be read.
pub(super) async fn applied_password(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
) -> Result<Option<String>, servarr_api::SecretError> {
    match servarr_api::read_secret_key(client, ns, &secret_name(app), "password").await {
        Ok(password) => Ok(Some(password)),
        Err(servarr_api::SecretError::Kube(e)) if servarr_api::k8s::is_kube_not_found(&e) => {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// Keep the applied password. The ServarrApp owns the Secret.
///
/// # Errors
///
/// The API server refuses the write.
pub(super) async fn remember_password(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    password: &str,
) -> Result<(), Error> {
    let name = secret_name(app);
    let secret = Secret {
        metadata: metadata(app, "applied-admin"),
        string_data: Some(std::collections::BTreeMap::from([(
            "password".to_string(),
            password.to_string(),
        )])),
        ..Default::default()
    };
    Api::<Secret>::namespaced(client.clone(), ns)
        .patch(
            &name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&secret),
        )
        .await
        .map_err(apply_error(format!("Secret {name}")))?;
    Ok(())
}
