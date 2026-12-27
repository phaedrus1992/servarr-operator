//! A limits-only `resources` block keeps the default requests in the pod (#1087).

use servarr_crds::ServarrApp;

#[test]
fn the_pod_takes_each_absent_value_from_the_app_default() {
    let app: ServarrApp = serde_json::from_value(serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "metadata": { "name": "sonarr", "namespace": "media", "uid": "uid-sonarr" },
        "spec": { "app": "Sonarr", "resources": { "limits": { "memory": "1Gi" } } }
    }))
    .expect("the app must parse");

    let pod = servarr_resources::deployment::build(&app, &std::collections::HashMap::new())
        .expect("the Deployment must build")
        .spec
        .and_then(|s| s.template.spec)
        .expect("pod spec");

    let resources = serde_json::to_value(&pod.containers[0].resources).expect("JSON");
    assert_eq!(
        resources,
        serde_json::json!({
            "limits": { "cpu": "1", "memory": "1Gi" },
            "requests": { "cpu": "100m", "memory": "256Mi" }
        })
    );
}
