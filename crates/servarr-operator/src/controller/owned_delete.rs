//! Delete an object that the operator no longer wants, when the app owns it.

use std::fmt::Debug;

use kube::api::{Api, DeleteParams};
use kube::{Resource, ResourceExt};
use serde::de::DeserializeOwned;
use servarr_api::k8s::is_kube_not_found;
use servarr_crds::ServarrApp;

/// An object with the same name that another app or a person made stays. The read also
/// keeps a delete request out of each reconcile.
///
/// Returns `true` when such an object stays.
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
        tracing::warn!(
            %name,
            namespace = existing.meta().namespace.as_deref().unwrap_or_default(),
            kind = std::any::type_name::<K>(),
            app = %app.name_any(),
            "keeping an object that this app does not own"
        );
        return Ok(true);
    }
    match api.delete(name, &DeleteParams::default()).await {
        Ok(_) => {
            tracing::info!(%name, "deleted an object that the spec no longer asks for");
            Ok(false)
        }
        Err(e) if is_kube_not_found(&e) => Ok(false),
        Err(e) => Err(e),
    }
}
