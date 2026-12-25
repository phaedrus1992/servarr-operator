//! The NetworkPolicy of an app: apply it, or delete it when the app turns it off.

use k8s_openapi::api::networking::v1::NetworkPolicy;
use kube::Client;
use kube::api::{Api, Patch, PatchParams};
use kube::runtime::events::EventType;
use servarr_api::TenantSafeMessage;
use servarr_crds::ServarrApp;

use super::owned_delete::delete_if_owned;
use super::{Error, TenantEvent, admin_account};

/// Bring the NetworkPolicy of `app` to the spec, and return the Events to publish.
/// `networkPolicyConfig` wins over the `networkPolicy` flag, which is on by default.
pub(super) async fn reconcile(
    client: &Client,
    app: &ServarrApp,
    operator_namespace: Option<&str>,
    params: &PatchParams,
) -> Result<Vec<TenantEvent>, Error> {
    let namespace = servarr_resources::common::app_namespace(app);
    let name = servarr_resources::common::app_name(app);
    let api = Api::<NetworkPolicy>::namespaced(client.clone(), &namespace);
    let enabled =
        app.spec.network_policy_config.is_some() || app.spec.network_policy.unwrap_or(true);
    let mut events = Vec::new();
    if enabled {
        let policy = servarr_resources::networkpolicy::build(app, operator_namespace)
            .map_err(Error::AppDefaults)?;
        tracing::debug!(%name, "SSA: applying NetworkPolicy");
        api.patch(&name, params, &Patch::Apply(&policy))
            .await
            .map_err(Error::Kube)?;
    } else if let Err(error) = delete_if_owned(&api, &name, app).await {
        tracing::warn!(%name, %namespace, %error, "Cannot check or delete the old NetworkPolicy");
        // A leftover policy can still restrict the routes, so the open-routes warning
        // could be false here.
        return Ok(vec![stale_policy_event(&name)]);
    }
    events.extend(admin_account::open_first_run_warning(
        app,
        enabled,
        operator_namespace,
    ));
    Ok(events)
}

fn stale_policy_event(name: &str) -> TenantEvent {
    TenantEvent {
        type_: EventType::Warning,
        reason: "StaleNetworkPolicyNotDeleted",
        note: TenantSafeMessage::new(format!(
            "Cannot check or delete the NetworkPolicy {name}. If it exists, it still \
             restricts the app, so delete it by hand. If it does not exist, the app is not \
             restricted. The operator needs get and delete on networkpolicies."
        )),
        action: "DeleteNetworkPolicy",
    }
}

#[cfg(test)]
#[path = "network_policy_tests.rs"]
mod tests;
