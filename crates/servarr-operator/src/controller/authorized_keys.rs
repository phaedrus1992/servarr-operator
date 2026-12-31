//! The authorized-keys Secret of an `SshBastion` or a `FileServer`.

use std::collections::BTreeSet;

use k8s_openapi::api::core::v1::Secret;

use super::*;

const WHAT: &str = "authorized-keys Secret";

/// Applies the Secret, then removes the keys that no user of the app has now.
///
/// Server-side apply removes only the keys that it owns. It does not own a key that an
/// older version wrote with `stringData`, and it applies nothing when no user has a key.
pub(super) async fn apply(pass: &Pass<'_>) -> Result<(), Error> {
    if !matches!(pass.app.spec.app, AppType::SshBastion | AppType::FileServer) {
        return Ok(());
    }
    let wanted = servarr_resources::secret::build_authorized_keys(pass.app);
    let users: BTreeSet<String> = wanted
        .iter()
        .flat_map(|secret| secret.data.iter().flatten())
        .map(|(user, _)| user.clone())
        .collect();
    pass.apply(wanted, WHAT).await?;
    remove_stale_keys(pass, &users).await
}

async fn remove_stale_keys(pass: &Pass<'_>, users: &BTreeSet<String>) -> Result<(), Error> {
    let name = servarr_resources::common::child_name(pass.app, "authorized-keys");
    let api = Api::<Secret>::namespaced(pass.client.clone(), &pass.ns);
    let Some(live) = api.get_opt(&name).await.map_err(Error::Kube)? else {
        return Ok(());
    };
    // A Secret of the same name that a user made keeps its keys.
    let owned = live
        .owner_references()
        .iter()
        .any(|r| Some(&r.uid) == pass.app.metadata.uid.as_ref());
    let stale: serde_json::Map<String, serde_json::Value> = live
        .data
        .iter()
        .flatten()
        .filter(|(user, _)| owned && !users.contains(*user))
        .map(|(user, _)| (user.clone(), serde_json::Value::Null))
        .collect();
    if stale.is_empty() {
        return Ok(());
    }
    api.patch(
        &name,
        &PatchParams::default(),
        &Patch::Merge(serde_json::json!({ "data": stale })),
    )
    .await
    .map_err(Error::Kube)?;
    Ok(())
}
