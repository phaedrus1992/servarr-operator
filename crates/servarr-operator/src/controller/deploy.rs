//! Deployment update decisions the API server cannot express in one SSA patch.

use k8s_openapi::api::apps::v1::Deployment;

/// Return true when the live Deployment must be deleted before the desired one is applied.
///
/// `spec.selector` is immutable. A `Recreate` strategy is also invalid while the live
/// Deployment has the API-defaulted `rollingUpdate` field, and SSA cannot remove a field
/// it omits. In both cases the patch fails forever, so delete the object and recreate it.
pub(super) fn must_recreate(live: &Deployment, desired: &Deployment) -> bool {
    let live_selector = live
        .spec
        .as_ref()
        .and_then(|s| s.selector.match_labels.as_ref());
    let desired_selector = desired
        .spec
        .as_ref()
        .and_then(|s| s.selector.match_labels.as_ref());
    if live_selector != desired_selector {
        return true;
    }

    strategy_type(desired) == Some("Recreate") && strategy_type(live) != Some("Recreate")
}

fn strategy_type(deployment: &Deployment) -> Option<&str> {
    deployment
        .spec
        .as_ref()?
        .strategy
        .as_ref()?
        .type_
        .as_deref()
}

#[cfg(test)]
mod tests {
    use super::must_recreate;
    use k8s_openapi::api::apps::v1::{Deployment, DeploymentSpec, DeploymentStrategy};
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
    use std::collections::BTreeMap;

    fn deployment(selector: &str, strategy: Option<&str>) -> Deployment {
        Deployment {
            spec: Some(DeploymentSpec {
                selector: LabelSelector {
                    match_labels: Some(BTreeMap::from([("app".to_string(), selector.to_string())])),
                    ..Default::default()
                },
                strategy: strategy.map(|value| DeploymentStrategy {
                    type_: Some(value.to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn selector_change_needs_recreate() {
        assert!(must_recreate(
            &deployment("old", None),
            &deployment("new", None)
        ));
    }

    #[test]
    fn recreate_strategy_needs_recreate() {
        assert!(must_recreate(
            &deployment("same", Some("RollingUpdate")),
            &deployment("same", Some("Recreate"))
        ));
    }

    #[test]
    fn unchanged_recreate_does_not_need_recreate() {
        assert!(!must_recreate(
            &deployment("same", Some("Recreate")),
            &deployment("same", Some("Recreate"))
        ));
    }

    #[test]
    fn rolling_update_does_not_need_recreate() {
        assert!(!must_recreate(
            &deployment("same", None),
            &deployment("same", Some("RollingUpdate"))
        ));
    }
}
