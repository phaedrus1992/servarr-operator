//! The status of an app whose reconcile stops at a Secret that it does not own.

use super::*;

/// Names the refused Secret in a status condition, and marks the app not Ready.
///
/// The reconcile returns before the usual status write, and the next full status write
/// replaces these conditions. The spec is not applied, so `observedGeneration` keeps its
/// value.
pub(super) async fn report(pass: &Pass<'_>, error: &Error) {
    if !matches!(error, Error::SecretNotOwned(_)) {
        return;
    }
    let mut status = pass
        .app
        .status
        .clone()
        .unwrap_or_default()
        .without_rule_record();
    status.ready = false;
    let now = chrono_now();
    for kind in [condition_types::SECRETS_OWNED, condition_types::READY] {
        let mut condition = Condition::fail(
            kind,
            "SecretNotOwned",
            TenantSafeMessage::new(error.public_summary()),
            &now,
        );
        // An unchanged time keeps the patch a no-op, so it starts no new reconcile.
        condition.keep_time(&status.conditions);
        status.set_condition(condition);
    }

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
        warn!(name = %pass.name, ns = %pass.ns, refusal = %error.public_summary(),
            error = %kube_err_summary(&e),
            "cannot write the status condition of a refused Secret");
    }
}
