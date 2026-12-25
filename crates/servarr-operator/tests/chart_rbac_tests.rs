//! The chart roles hold each verb that the operator needs to delete its old objects.

/// Each verb that the operator needs for the removed wrapper ConfigMap is in both roles.
#[test]
fn chart_roles_let_the_operator_delete_a_configmap() {
    let chart = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../charts/servarr-operator/templates");
    for role in ["role.yaml", "clusterrole.yaml"] {
        let text = std::fs::read_to_string(chart.join(role)).expect("role template");
        let rule = text
            .split("resources: [\"configmaps\"]")
            .nth(1)
            .and_then(|rest| rest.lines().find(|line| line.trim().starts_with("verbs:")))
            .expect("configmaps verbs");
        for verb in ["\"get\"", "\"delete\""] {
            assert!(rule.contains(verb), "{role} lacks {verb}: {rule}");
        }
    }
}

#[test]
fn chart_roles_let_the_operator_delete_a_tcproute() {
    let chart = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../charts/servarr-operator/templates");
    for role in ["role.yaml", "clusterrole.yaml"] {
        let text = std::fs::read_to_string(chart.join(role)).expect("role template");
        let deletes = text
            .split("resources: [\"tcproutes\"]")
            .nth(1)
            .and_then(|rest| rest.lines().find(|line| line.trim().starts_with("verbs:")))
            .is_some_and(|verbs| verbs.contains("\"get\"") && verbs.contains("\"delete\""));
        assert!(deletes, "{role} lacks get or delete on tcproutes");
    }
}
