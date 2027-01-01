//! The authorized-keys Secret of an `SshBastion` or a `FileServer`.

use std::collections::BTreeSet;

use k8s_openapi::api::core::v1::Secret;

use super::rpc_password::is_owned_by;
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
    let name = servarr_resources::common::child_name(pass.app, "authorized-keys");
    let api = Api::<Secret>::namespaced(pass.client.clone(), &pass.ns);
    // Read before the apply, which gives any Secret of this name the owner and the labels.
    let live = api.get_opt(&name).await.map_err(failed(&name))?;
    if live.as_ref().is_some_and(|live| !is_ours(live, pass.app)) {
        // A Secret of the same name that a user made keeps its keys.
        return match wanted {
            Some(_) => Err(Error::SecretNotOwned(name)),
            None => Ok(()),
        };
    }
    pass.apply(wanted, WHAT).await?;
    match live {
        Some(live) => remove_stale_keys(&api, &name, &live, &users).await,
        None => Ok(()),
    }
}

/// A restore can drop the `ownerReference` of a Secret and keep its labels. The labels
/// count only for a Secret that no object owns.
fn is_ours(secret: &Secret, app: &ServarrApp) -> bool {
    if !secret.owner_references().is_empty() {
        return is_owned_by(secret, app);
    }
    let labels = servarr_resources::common::labels(app);
    ["app.kubernetes.io/managed-by", "app.kubernetes.io/instance"]
        .iter()
        .all(|key| secret.labels().get(*key) == labels.get(*key))
}

fn failed(name: &str) -> impl FnOnce(kube::Error) -> Error {
    let what = format!("{WHAT} {name}");
    move |source| Error::Apply {
        what,
        source: Box::new(source),
    }
}

async fn remove_stale_keys(
    api: &Api<Secret>,
    name: &str,
    live: &Secret,
    users: &BTreeSet<String>,
) -> Result<(), Error> {
    let stale: serde_json::Map<String, serde_json::Value> = live
        .data
        .iter()
        .flatten()
        .filter(|(user, _)| !users.contains(*user))
        .map(|(user, _)| (user.clone(), serde_json::Value::Null))
        .collect();
    if stale.is_empty() {
        return Ok(());
    }
    let removed: Vec<String> = stale.keys().cloned().collect();
    api.patch(
        name,
        &PatchParams::default(),
        &Patch::Merge(serde_json::json!({ "data": stale })),
    )
    .await
    .map_err(failed(name))?;
    tracing::info!(secret = %name, users = ?removed, "removed public keys");
    Ok(())
}
