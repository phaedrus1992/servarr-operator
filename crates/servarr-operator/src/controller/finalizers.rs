//! The Prowlarr and Seerr cleanup finalizers of the Servarr v3 apps.

use super::*;

/// Returns the action that ends the pass when the app is being deleted.
pub(super) async fn reconcile(pass: &Pass<'_>) -> Result<Option<Action>, Error> {
    if !matches!(
        pass.app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr
    ) {
        return Ok(None);
    }
    if pass.app.metadata.deletion_timestamp.is_some() {
        return clean_up(pass).await.map(Some);
    }
    if !has_finalizer(pass.app, PROWLARR_FINALIZER)
        && prowlarr_sync_exists(pass.client, &pass.ns).await
    {
        add_finalizer(pass, PROWLARR_FINALIZER).await?;
    }
    if !has_finalizer(pass.app, SEERR_FINALIZER) && seerr_sync_exists(pass.client, &pass.ns).await {
        add_finalizer(pass, SEERR_FINALIZER).await?;
    }
    Ok(None)
}

fn has_finalizer(app: &ServarrApp, finalizer: &str) -> bool {
    app.finalizers().iter().any(|f| f == finalizer)
}

async fn patch_finalizers(pass: &Pass<'_>, finalizers: &[String]) -> Result<(), Error> {
    let patch = serde_json::json!({
        "metadata": { "finalizers": finalizers }
    });
    Api::<ServarrApp>::namespaced(pass.client.clone(), &pass.ns)
        .patch(&pass.name, &PatchParams::default(), &Patch::Merge(patch))
        .await
        .map_err(Error::Kube)?;
    Ok(())
}

/// The second add of one pass starts from the list that the pass read, so it replaces the first
/// one (#1116).
async fn add_finalizer(pass: &Pass<'_>, finalizer: &str) -> Result<(), Error> {
    let mut finalizers = pass.app.finalizers().to_vec();
    finalizers.push(finalizer.to_string());
    patch_finalizers(pass, &finalizers).await
}

/// Remove the registrations of a deleted app, then the finalizers whose cleanup finished.
///
/// A cleanup finishes when it succeeds, or when it proves that the target is gone. A transient
/// failure keeps its finalizer, and the returned error makes `error_policy` requeue. A finalizer
/// that was never present does not block, even when its cleanup failed.
async fn clean_up(pass: &Pass<'_>) -> Result<Action, Error> {
    let prowlarr = cleanup_prowlarr_registration(
        pass.client,
        pass.app,
        &pass.ns,
        &pass.recorder,
        &pass.obj_ref,
        pass.base_url_override(),
    )
    .await;
    if let Err(ref e) = prowlarr {
        warn!(name = %pass.name, error = %e, "failed to clean up Prowlarr registration");
    }
    let seerr = cleanup_seerr_registration(
        pass.client,
        pass.app,
        &pass.ns,
        &pass.recorder,
        &pass.obj_ref,
        pass.base_url_override(),
    )
    .await;
    if let Err(ref e) = seerr {
        warn!(name = %pass.name, error = %e, "failed to clean up Seerr registration");
    }

    let existing = pass.app.finalizers();
    let finalizers: Vec<String> = existing
        .iter()
        .filter(|x| {
            !(prowlarr.is_ok() && *x == PROWLARR_FINALIZER
                || seerr.is_ok() && *x == SEERR_FINALIZER)
        })
        .cloned()
        .collect();
    if finalizers != existing {
        patch_finalizers(pass, &finalizers).await?;
    }
    let still_pending = finalizers
        .iter()
        .any(|x| x == PROWLARR_FINALIZER || x == SEERR_FINALIZER);
    if still_pending {
        return Err(Error::CleanupPending);
    }
    Ok(Action::await_change())
}
