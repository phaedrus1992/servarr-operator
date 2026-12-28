//! Deployment update decisions the API server cannot express in one SSA patch.

use k8s_openapi::api::apps::v1::Deployment;

/// Return true when the live Deployment must be deleted before the desired one is applied.
///
/// `spec.selector` is immutable, so a new selector makes the patch fail forever.
pub(super) fn must_recreate(live: &Deployment, desired: &Deployment) -> bool {
    let selector = |deployment: &Deployment| {
        deployment
            .spec
            .as_ref()
            .and_then(|s| s.selector.match_labels.clone())
    };
    selector(live) != selector(desired)
}

/// Return true when the live Deployment must change to `Recreate` before the apply.
///
/// SSA cannot remove the `rollingUpdate` field that the API server added, and `Recreate` is
/// invalid while the field is there.
pub(super) fn must_switch_to_recreate(live: &Deployment, desired: &Deployment) -> bool {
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
    use super::{must_recreate, must_switch_to_recreate};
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
    fn a_new_recreate_strategy_is_a_switch_and_not_a_delete() {
        let live = deployment("same", Some("RollingUpdate"));
        let desired = deployment("same", Some("Recreate"));
        assert!(must_switch_to_recreate(&live, &desired));
        assert!(!must_recreate(&live, &desired));
    }

    #[test]
    fn unchanged_recreate_does_not_switch() {
        let same = deployment("same", Some("Recreate"));
        assert!(!must_switch_to_recreate(&same, &same));
        assert!(!must_recreate(&same, &same));
    }

    #[test]
    fn rolling_update_does_not_need_recreate() {
        assert!(!must_recreate(
            &deployment("same", None),
            &deployment("same", Some("RollingUpdate"))
        ));
    }
}
