//! The documented arm64 override of Subgen (#760).

use servarr_crds::ServarrApp;

#[test]
fn the_cpu_image_override_and_the_node_selector_reach_the_pod() {
    let app: ServarrApp = serde_json::from_value(serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "metadata": { "name": "subgen", "namespace": "media", "uid": "uid-subgen" },
        "spec": {
            "app": "Subgen",
            "image": { "repository": "mccloud/subgen", "tag": "cpu" },
            "scheduling": { "nodeSelector": { "kubernetes.io/arch": "arm64" } }
        }
    }))
    .expect("the app must parse");

    let pod = servarr_resources::deployment::build(&app, &std::collections::HashMap::new())
        .expect("the Deployment must build")
        .spec
        .and_then(|s| s.template.spec)
        .expect("pod spec");

    assert_eq!(
        pod.containers[0].image.as_deref(),
        Some("mccloud/subgen:cpu")
    );
    let selector = pod.node_selector.expect("node selector");
    assert_eq!(
        selector.get("kubernetes.io/arch").map(String::as_str),
        Some("arm64")
    );
}
