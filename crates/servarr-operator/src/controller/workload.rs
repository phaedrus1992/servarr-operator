//! The Deployment of an app.

use super::deploy;
use super::*;
use crate::apply_error::apply_error;

/// Apply `deployment`, and apply it again when the live pod template differs.
///
/// Returns the action that ends the pass when the drift check cannot serialize a template.
pub(super) async fn apply(
    pass: &Pass<'_>,
    deployment: &Deployment,
) -> Result<Option<Action>, Error> {
    let api = Api::<Deployment>::namespaced(pass.client.clone(), &pass.ns);
    if delete_before_apply(pass, &api, deployment).await? {
        return Ok(Some(Action::requeue(Duration::from_secs(10))));
    }
    subgen_sync::release_sync_env(&api, pass.app).await?;
    patch(pass, &api, deployment).await?;

    tracing::debug!(name = %pass.name, "getting Deployment for drift check");
    let mut applied = api.get(&pass.name).await.map_err(Error::Kube)?;
    // The Subgen sync owns variables that the desired template never has.
    subgen_sync::take_sync_env(pass.app, &mut applied);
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
        .map_err(apply_error(format!("Deployment {}", pass.name)))?;
    Ok(())
}

/// Pods stop well inside this time, unless something holds them.
const STUCK_AFTER_SECS: i64 = 300;

/// Delete a Deployment that the apply cannot change. `deploy::must_recreate` gives the cases.
///
/// The PVCs belong to the ServarrApp, so a delete of the Deployment keeps the data. A Deployment
/// that this app does not own stays, and the apply reports the conflict.
async fn delete_before_apply(
    pass: &Pass<'_>,
    api: &Api<Deployment>,
    desired: &Deployment,
) -> Result<bool, Error> {
    let existing = match api.get(&pass.name).await {
        Ok(existing) => existing,
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => return Ok(false),
        Err(e) => return Err(Error::Kube(e)),
    };
    let owned = existing
        .owner_references()
        .iter()
        .any(|r| Some(r.uid.as_str()) == pass.app.metadata.uid.as_deref());
    if owned && deploy::must_recreate(&existing, desired) {
        if let Some(deleted) = &existing.metadata.deletion_timestamp {
            let waited = deleted
                .0
                .duration_until(k8s_openapi::jiff::Timestamp::now());
            if waited.as_secs() > STUCK_AFTER_SECS {
                pass.publish(TenantEvent {
                    type_: EventType::Warning,
                    reason: "WaitingForDelete",
                    note: TenantSafeMessage::new(
                        "The old Deployment is not gone yet. A pod of it may be stuck",
                    ),
                    action: "Delete",
                })
                .await;
            }
            return Ok(true);
        }
        warn!(
            name = %pass.name,
            "the selector of the Deployment changed, deleting it to create it again"
        );
        // Foreground: the object stays until its pods are gone.
        api.delete(&pass.name, &DeleteParams::foreground())
            .await
            .map_err(apply_error(format!(
                "Deployment {} (the delete before it is created again)",
                pass.name
            )))?;
        return Ok(true);
    } else if owned && deploy::must_switch_to_recreate(&existing, desired) {
        let strategy = serde_json::json!({
            "spec": { "strategy": { "type": "Recreate", "rollingUpdate": null } }
        });
        api.patch(&pass.name, &PatchParams::default(), &Patch::Merge(strategy))
            .await
            .map_err(apply_error(format!(
                "Deployment {} (the change to the Recreate strategy)",
                pass.name
            )))?;
    }
    Ok(false)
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
    let value = |side: &str, template| {
        serde_json::to_value(template)
            .inspect_err(|e| {
                warn!(%name, %side, error = %e, "drift check: failed to serialize a template, ending this pass to retry later");
            })
            .ok()
    };
    let (Some(desired), Some(live)) = (
        value("desired", &desired.template),
        value("live", &live.template),
    ) else {
        return Drift::Unknown;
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

/// Return true if `v` is a Kubernetes zero/default value that the API server
/// omits when serialising resources (false, 0, "", null).  A field absent from
/// `actual` but present as a zero value in `desired` is not real drift.
fn is_zero_value(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Bool(false) | serde_json::Value::Null => true,
        serde_json::Value::Number(n) => n.as_i64() == Some(0) || n.as_f64() == Some(0.0),
        serde_json::Value::String(s) => s.is_empty(),
        _ => false,
    }
}

/// Return paths where `desired` differs from `actual` for debugging drift.
pub(super) fn json_diff_paths(
    desired: &serde_json::Value,
    actual: &serde_json::Value,
    path: String,
) -> Vec<String> {
    use serde_json::Value;
    match (desired, actual) {
        (Value::Object(d), Value::Object(a)) => d
            .iter()
            .flat_map(|(k, dv)| {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                match a.get(k) {
                    Some(av) => json_diff_paths(dv, av, p),
                    // Kubernetes omits zero-value fields; treat as non-diff.
                    None if is_zero_value(dv) => vec![],
                    None => vec![format!("{p}: missing in actual")],
                }
            })
            .collect(),
        (Value::Array(d), Value::Array(a)) if d.len() == a.len() => d
            .iter()
            .zip(a.iter())
            .enumerate()
            .flat_map(|(i, (dv, av))| json_diff_paths(dv, av, format!("{path}[{i}]")))
            .collect(),
        (Value::Array(d), Value::Array(a)) => {
            vec![format!("{path}: array length {0} vs {1}", d.len(), a.len())]
        }
        _ if desired == actual => vec![],
        _ => vec![format!("{path}: {desired} vs {actual}")],
    }
}

/// Check that every field in `desired` exists with the same value in `actual`.
/// Extra fields in `actual` (e.g. Kubernetes defaults) are ignored.
/// Fields absent from `actual` but present as zero values in `desired` are
/// not considered drift — Kubernetes omits zero-value fields on read.
pub(super) fn json_is_subset(desired: &serde_json::Value, actual: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (desired, actual) {
        (Value::Object(d), Value::Object(a)) => d.iter().all(|(k, dv)| match a.get(k) {
            Some(av) => json_is_subset(dv, av),
            None => is_zero_value(dv),
        }),
        (Value::Array(d), Value::Array(a)) => {
            d.len() == a.len()
                && d.iter()
                    .zip(a.iter())
                    .all(|(dv, av)| json_is_subset(dv, av))
        }
        // Leaf values: exact match
        _ => desired == actual,
    }
}
