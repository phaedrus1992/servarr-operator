//! The NetworkPolicy of an app: apply it, or delete it when the app turns it off.

use crate::apply_error::apply_error;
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
    if enabled {
        let policy = servarr_resources::networkpolicy::build(app, operator_namespace)
            .map_err(Error::AppDefaults)?;
        tracing::debug!(%name, "SSA: applying NetworkPolicy");
        api.patch(&name, params, &Patch::Apply(&policy))
            .await
            .map_err(apply_error(format!("NetworkPolicy {name}")))?;
    } else {
        // A policy that stays can restrict the routes, so the open-routes warning could be
        // false. A pending first run is named either way.
        match delete_if_owned(&api, &name, app).await {
            Ok(false) => {}
            Ok(true) => {
                return Ok(app
                    .bootstrap_pending()
                    .then(|| kept_policy_event(&name))
                    .into_iter()
                    .collect());
            }
            Err(error) => {
                tracing::warn!(%name, %namespace, %error,
                    "Cannot check or delete the old NetworkPolicy");
                return Ok(vec![stale_policy_event(&name, app.bootstrap_pending())]);
            }
        }
    }
    Ok(
        admin_account::open_first_run_warning(app, enabled, operator_namespace)
            .into_iter()
            .collect(),
    )
}

/// A policy of another owner has the name of the app, and the first run is pending.
fn kept_policy_event(name: &str) -> TenantEvent {
    TenantEvent {
        type_: EventType::Warning,
        reason: "FirstRunRoutesUnknown",
        note: TenantSafeMessage::new(format!(
            "The operator has not verified a login yet, and the NetworkPolicy {name} belongs \
             to another owner. If it does not restrict the app, any pod that can reach the Service can \
             make an account. Check the policy, or make the account now"
        )),
        action: "Bootstrap",
    }
}

fn stale_policy_event(name: &str, first_run_pending: bool) -> TenantEvent {
    let risk = if first_run_pending {
        " No login is verified yet, so the first-run routes can be open."
    } else {
        ""
    };
    TenantEvent {
        type_: EventType::Warning,
        reason: "StaleNetworkPolicyNotDeleted",
        note: TenantSafeMessage::new(format!(
            "Cannot check or delete the NetworkPolicy {name}. If it exists, it still \
             restricts the app, so delete it by hand. If it does not exist, the app is not \
             restricted. The operator needs get and delete on networkpolicies.{risk}"
        )),
        action: "DeleteNetworkPolicy",
    }
}

#[cfg(test)]
#[path = "network_policy_tests.rs"]
mod tests;
