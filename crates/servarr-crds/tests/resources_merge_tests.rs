//! A partial `resources` block takes the missing values from the next layer (#1087).

use servarr_crds::*;

fn resources(lc: &str, lm: &str, rc: &str, rm: &str) -> ResourceRequirements {
    ResourceRequirements {
        limits: ResourceList {
            cpu: lc.into(),
            memory: lm.into(),
        },
        requests: ResourceList {
            cpu: rc.into(),
            memory: rm.into(),
        },
    }
}

fn values(r: &ResourceRequirements) -> [&str; 4] {
    [
        &r.limits.cpu,
        &r.limits.memory,
        &r.requests.cpu,
        &r.requests.memory,
    ]
}

#[test]
fn a_set_value_beats_the_base_and_an_empty_one_inherits() {
    let base = resources("1", "512Mi", "100m", "128Mi");
    let merged = resources("", "2Gi", "250m", "").merge_with(&base);
    assert_eq!(values(&merged), ["1", "2Gi", "250m", "128Mi"]);
}

fn stack_app(own: ResourceRequirements, four_k: ResourceRequirements) -> StackApp {
    serde_json::from_value(serde_json::json!({
        "app": "Sonarr",
        "split4k": true,
        "resources": own,
        "split4kOverrides": { "resources": four_k },
    }))
    .expect("the stack app must parse")
}

#[test]
fn a_stack_app_merges_split4k_over_app_over_stack() {
    let defaults = StackDefaults {
        resources: Some(resources("4", "4Gi", "1", "1Gi")),
        ..Default::default()
    };
    let app = stack_app(
        resources("", "2Gi", "500m", ""),
        resources("", "", "750m", ""),
    );
    let children = app
        .expand("media", "ns", Some(&defaults), None)
        .expect("the app must expand");
    let got: Vec<[&str; 4]> = children
        .iter()
        .map(|(_, spec)| values(spec.resources.as_ref().expect("resources")))
        .collect();
    assert_eq!(
        got,
        [["4", "2Gi", "500m", "1Gi"], ["4", "2Gi", "750m", "1Gi"]]
    );
}
