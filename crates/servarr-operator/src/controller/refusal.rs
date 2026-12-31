//! The status of an app whose reconcile stops at a Secret that it does not own.

use super::*;

/// Names the refused Secret in a status condition. The reconcile returns before the usual
/// status write, and the next full status write drops the condition.
pub(super) async fn report(pass: &Pass<'_>, error: &Error) {
    if !matches!(error, Error::SecretNotOwned(_)) {
        return;
    }
    let prior = pass.app.status.clone().unwrap_or_default();
    let mut status = prior.clone();
    status.observed_generation = pass.app.metadata.generation.unwrap_or(0);
    // Its own field manager writes it, so this apply must not claim it.
    status.cleanuparr_rule_record = None;
    let mut condition = Condition::fail(
        condition_types::SECRETS_OWNED,
        "SecretNotOwned",
        TenantSafeMessage::new(error.public_summary()),
        &chrono_now(),
    );
    // An unchanged time keeps the patch a no-op, so it starts no new reconcile.
    condition.keep_time(&prior.conditions);
    status.set_condition(condition);

    let patch = serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "status": status,
    });
    let apps = Api::<ServarrApp>::namespaced(pass.client.clone(), &pass.ns);
    let params = PatchParams::apply(FIELD_MANAGER).force();
    if let Err(e) = apps
        .patch_status(&pass.name, &params, &Patch::Apply(patch))
        .await
    {
        warn!(name = %pass.name, error = %kube_err_summary(&e),
            "cannot write the status condition of a refused Secret");
    }
}
