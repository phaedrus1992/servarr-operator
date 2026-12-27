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

fn any_resources() -> impl proptest::strategy::Strategy<Value = ResourceRequirements> {
    use proptest::prelude::*;
    let value = prop_oneof![Just(String::new()), "[0-9]{1,3}m"];
    [value.clone(), value.clone(), value.clone(), value]
        .prop_map(|[lc, lm, rc, rm]| resources(&lc, &lm, &rc, &rm))
}

proptest::proptest! {
    #[test]
    fn a_merge_keeps_each_own_value_and_is_idempotent(
        own in any_resources(),
        base in any_resources(),
    ) {
        let merged = own.merge_with(&base);
        for ((got, own), base) in values(&merged).iter().zip(values(&own)).zip(values(&base)) {
            proptest::prop_assert_eq!(*got, if own.is_empty() { base } else { own });
        }
        let again = merged.merge_with(&base);
        proptest::prop_assert_eq!(values(&again), values(&merged));
    }
}

#[test]
fn a_split4k_tag_override_keeps_the_repository_of_the_app() {
    let app: StackApp = serde_json::from_value(serde_json::json!({
        "app": "Sonarr",
        "split4k": true,
        "image": { "repository": "registry.example/sonarr", "tag": "a" },
        "split4kOverrides": { "image": { "tag": "b" } },
    }))
    .expect("the stack app must parse");
    let children = app
        .expand("media", "ns", None, None)
        .expect("the app must expand");
    let image = children[1].1.image.as_ref().expect("image");
    assert_eq!(
        (image.repository.as_str(), image.tag.as_str()),
        ("registry.example/sonarr", "b")
    );
}
