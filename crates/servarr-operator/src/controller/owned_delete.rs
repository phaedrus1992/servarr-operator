//! Delete an object that the operator no longer wants, when the app owns it.

use std::fmt::Debug;

use kube::api::{Api, DeleteParams};
use kube::{Resource, ResourceExt};
use serde::de::DeserializeOwned;
use servarr_api::k8s::is_kube_not_found;
use servarr_crds::ServarrApp;

/// Returns `true` when it deleted the object. An object with the same name that another
/// app or a person made stays. The read also keeps a delete request out of each reconcile.
pub(super) async fn delete_if_owned<K>(
    api: &Api<K>,
    name: &str,
    app: &ServarrApp,
) -> Result<bool, kube::Error>
where
    K: Resource + Clone + DeserializeOwned + Debug,
{
    let existing = match api.get(name).await {
        Ok(existing) => existing,
        Err(e) if is_kube_not_found(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    let owned = existing
        .meta()
        .owner_references
        .iter()
        .flatten()
        .any(|owner| Some(&owner.uid) == app.uid().as_ref());
    if !owned {
        return Ok(false);
    }
    match api.delete(name, &DeleteParams::default()).await {
        Ok(_) => {
            tracing::info!(%name, "deleted an object that the spec no longer asks for");
            Ok(true)
        }
        Err(e) if is_kube_not_found(&e) => Ok(false),
        Err(e) => Err(e),
    }
}
