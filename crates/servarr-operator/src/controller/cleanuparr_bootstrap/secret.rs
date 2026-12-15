//! The API key Secret of a Cleanuparr app: how the operator reads it and writes it.

use k8s_openapi::api::core::v1::Secret;
use kube::api::{Api, Patch, PatchParams, PostParams};
use kube::{Client, ResourceExt};
use servarr_crds::ServarrApp;

use super::{RETRY_LATER, RETRY_SOON, Stop, stop};
use crate::controller::kube_err_public_summary;

const API_KEY_FIELD: &str = "api-key";

/// The key Secret as found in the cluster.
pub(super) struct Stored {
    pub exists: bool,
    pub owned: bool,
    pub key: Option<String>,
    pub resource_version: Option<String>,
}

pub(super) async fn read_stored(
    client: &Client,
    app: &ServarrApp,
    name: &str,
) -> Result<Stored, Stop> {
    let ns = servarr_resources::common::app_namespace(app);
    let api = Api::<Secret>::namespaced(client.clone(), &ns);
    match api.get(name).await {
        Ok(secret) => Ok(stored_from(app, &secret)),
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => Ok(Stored {
            exists: false,
            owned: false,
            key: None,
            resource_version: None,
        }),
        Err(e) => Err(stop(
            "ApiKeySecretUnreadable",
            &format!(
                "Cannot read the apiKeySecret Secret: {}",
                kube_err_public_summary(&e)
            ),
            RETRY_SOON,
        )),
    }
}

fn stored_from(app: &ServarrApp, secret: &Secret) -> Stored {
    let uid = app.uid();
    let owned = secret
        .owner_references()
        .iter()
        .any(|o| uid.as_deref() == Some(o.uid.as_str()));
    let key = secret
        .data
        .as_ref()
        .and_then(|data| data.get(API_KEY_FIELD))
        // A key that is not UTF-8 is a rejected key, not a missing one.
        .map(|bytes| String::from_utf8_lossy(&bytes.0).into_owned())
        .filter(|key| !key.trim().is_empty());
    Stored {
        exists: true,
        owned,
        key,
        resource_version: secret.resource_version(),
    }
}

pub(super) async fn store_key(
    client: &Client,
    app: &ServarrApp,
    name: &str,
    stored: &Stored,
    key: &str,
) -> Result<(), Stop> {
    let ns = servarr_resources::common::app_namespace(app);
    let api = Api::<Secret>::namespaced(client.clone(), &ns);
    let write = if stored.exists {
        // The resourceVersion makes the patch fail when another writer changed the Secret.
        let body = serde_json::json!({
            "metadata": { "resourceVersion": stored.resource_version },
            "stringData": { API_KEY_FIELD: key },
        });
        api.patch(name, &PatchParams::default(), &Patch::Merge(&body))
            .await
            .map(drop)
    } else {
        let Some(secret) = servarr_resources::secret::build_api_key(app, key) else {
            return Err(stop(
                "ApiKeySecretWriteFailed",
                "Cannot build the apiKeySecret Secret; the account is intact",
                RETRY_LATER,
            ));
        };
        api.create(&PostParams::default(), &secret).await.map(drop)
    };
    write.map_err(|e| {
        let reason = if is_conflict(&e) {
            "ApiKeySecretConflict"
        } else {
            "ApiKeySecretWriteFailed"
        };
        stop(
            reason,
            &format!(
                "Cannot save the Cleanuparr API key: {}; the account is intact",
                kube_err_public_summary(&e)
            ),
            RETRY_SOON,
        )
    })
}

fn is_conflict(error: &kube::Error) -> bool {
    matches!(error, kube::Error::Api(status) if status.code == 409)
}
