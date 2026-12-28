//! A cluster-wide operator reaches the app through its NetworkPolicy (#1150).

use servarr_crds::ServarrApp;

#[test]
fn the_policy_admits_the_operator_pods_of_its_namespace() {
    let app: ServarrApp = serde_json::from_value(serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "metadata": { "name": "sonarr", "namespace": "media", "uid": "uid-sonarr" },
        "spec": { "app": "Sonarr" }
    }))
    .expect("the app must parse");

    let policy =
        servarr_resources::networkpolicy::build(&app, Some("ops")).expect("the policy must build");

    let ingress = serde_json::to_value(policy.spec.expect("spec").ingress).expect("JSON");
    assert_eq!(
        ingress[0]["from"][0],
        serde_json::json!({
            "namespaceSelector": { "matchLabels": { "kubernetes.io/metadata.name": "ops" } },
            "podSelector": { "matchLabels": { "app.kubernetes.io/name": "servarr-operator" } }
        })
    );
    assert_eq!(ingress[0]["ports"][0]["port"], 8989);
}

#[test]
fn a_custom_egress_rule_that_does_not_parse_is_left_out() {
    let build = |rules: serde_json::Value| {
        let app: ServarrApp = serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1",
            "kind": "ServarrApp",
            "metadata": { "name": "sonarr", "namespace": "media", "uid": "uid-sonarr" },
            "spec": { "app": "Sonarr", "networkPolicyConfig": { "customEgressRules": rules } }
        }))
        .expect("the app must parse");
        servarr_resources::networkpolicy::build(&app, None)
            .expect("the policy must build")
            .spec
            .and_then(|s| s.egress)
            .expect("egress")
    };

    assert_eq!(
        build(serde_json::json!([{ "ports": "not a list" }])),
        build(serde_json::json!([]))
    );
}
