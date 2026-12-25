//! The Deployment of an app.

use super::*;

/// Apply `deployment`, and apply it again when the live pod template differs.
///
/// Returns the action that ends the pass when the drift check cannot serialize a template.
pub(super) async fn apply(
    pass: &Pass<'_>,
    deployment: &Deployment,
) -> Result<Option<Action>, Error> {
    let api = Api::<Deployment>::namespaced(pass.client.clone(), &pass.ns);
    delete_on_selector_change(pass, &api, deployment).await?;
    patch(pass, &api, deployment).await?;

    tracing::debug!(name = %pass.name, "getting Deployment for drift check");
    let applied = api.get(&pass.name).await.map_err(Error::Kube)?;
    match drift(&pass.name, deployment, &applied) {
        Drift::Unknown => return Ok(Some(Action::requeue(Duration::from_secs(300)))),
        Drift::None => {}
        Drift::Found => correct_drift(pass, &api, deployment).await?,
    }
    Ok(None)
}

async fn patch(
    pass: &Pass<'_>,
    api: &Api<Deployment>,
    deployment: &Deployment,
) -> Result<(), Error> {
    tracing::debug!(name = %pass.name, "SSA: applying Deployment");
    api.patch(&pass.name, &pass.pp, &Patch::Apply(deployment))
        .await
        .map_err(Error::Kube)?;
    Ok(())
}

/// `spec.selector.matchLabels` is immutable, and an `AppType` rename changes it (#44).
///
/// The PVCs belong to the ServarrApp, so a delete of the Deployment keeps the data. A Deployment
/// that this app does not own stays, and the apply reports the conflict.
async fn delete_on_selector_change(
    pass: &Pass<'_>,
    api: &Api<Deployment>,
    desired: &Deployment,
) -> Result<(), Error> {
    let existing = match api.get(&pass.name).await {
        Ok(existing) => existing,
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => return Ok(()),
        Err(e) => return Err(Error::Kube(e)),
    };
    let owned = existing
        .owner_references()
        .iter()
        .any(|r| Some(r.uid.as_str()) == pass.app.metadata.uid.as_deref());
    if owned && selector(&existing) != selector(desired) {
        warn!(
            name = %pass.name,
            "Deployment selector changed (immutable field) — deleting to recreate"
        );
        api.delete(&pass.name, &DeleteParams::default())
            .await
            .map_err(Error::Kube)?;
    }
    Ok(())
}

fn selector(deployment: &Deployment) -> Option<&std::collections::BTreeMap<String, String>> {
    deployment.spec.as_ref()?.selector.match_labels.as_ref()
}

enum Drift {
    None,
    Found,
    /// A template did not serialize.
    Unknown,
}

/// Kubernetes adds defaults to a pod template, so the desired fields must be a subset of the
/// live fields.
fn drift(name: &str, desired: &Deployment, live: &Deployment) -> Drift {
    let (Some(desired), Some(live)) = (desired.spec.as_ref(), live.spec.as_ref()) else {
        return Drift::None;
    };
    let templates = serde_json::to_value(&desired.template)
        .and_then(|d| Ok((d, serde_json::to_value(&live.template)?)));
    let (desired, live) = match templates {
        Ok(templates) => templates,
        Err(e) => {
            warn!(%name, error = %e, "drift check: failed to serialize a template, skipping");
            return Drift::Unknown;
        }
    };
    if json_is_subset(&desired, &live) {
        return Drift::None;
    }
    let diff = json_diff_paths(&desired, &live, "".to_string());
    warn!(%name, "deployment drift detected, re-applying");
    tracing::debug!(%name, ?diff, "drift details");
    Drift::Found
}

async fn correct_drift(
    pass: &Pass<'_>,
    api: &Api<Deployment>,
    deployment: &Deployment,
) -> Result<(), Error> {
    pass.publish(TenantEvent {
        type_: EventType::Warning,
        reason: "DriftDetected",
        note: TenantSafeMessage::new("Deployment pod template differs from desired state"),
        action: "DriftCheck",
    })
    .await;
    increment_drift_corrections(pass.app.spec.app.as_str(), &pass.ns, "Deployment");
    patch(pass, api, deployment).await
}
