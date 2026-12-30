use servarr_crds::*;

/// Kubernetes rejects CRDs where `nullable: true` appears inside `anyOf`
/// or `oneOf` blocks. This test catches schema regressions that would only
/// surface during smoke tests on a real cluster.
#[test]
fn test_crd_schema_structural_validity() {
    use kube::CustomResourceExt;

    let crd = ServarrApp::crd();
    let json = serde_json::to_value(&crd).unwrap();

    // Walk the entire schema tree looking for structural violations
    let mut violations = Vec::new();
    check_no_nullable_in_any_of(&json, "$", &mut violations);

    assert!(
        violations.is_empty(),
        "CRD schema has Kubernetes structural violations:\n{}",
        violations.join("\n")
    );
}

/// Recursively check that no `nullable: true` appears inside `anyOf` or `oneOf` items.
fn check_no_nullable_in_any_of(
    value: &serde_json::Value,
    path: &str,
    violations: &mut Vec<String>,
) {
    let obj = match value.as_object() {
        Some(o) => o,
        None => return,
    };

    for keyword in ["anyOf", "oneOf"] {
        if let Some(variants) = obj.get(keyword).and_then(|v| v.as_array()) {
            for (i, variant) in variants.iter().enumerate() {
                let variant_path = format!("{path}.{keyword}[{i}]");
                if variant.get("nullable").and_then(|v| v.as_bool()) == Some(true) {
                    violations.push(format!(
                        "{variant_path}: nullable must not appear inside {keyword}"
                    ));
                }
                check_no_nullable_in_any_of(variant, &variant_path, violations);
            }
        }
    }

    // Recurse into properties, items, additionalProperties
    if let Some(props) = obj.get("properties").and_then(|v| v.as_object()) {
        for (key, val) in props {
            check_no_nullable_in_any_of(val, &format!("{path}.properties.{key}"), violations);
        }
    }
    if let Some(items) = obj.get("items") {
        check_no_nullable_in_any_of(items, &format!("{path}.items"), violations);
    }
    if let Some(additional) = obj.get("additionalProperties") {
        check_no_nullable_in_any_of(
            additional,
            &format!("{path}.additionalProperties"),
            violations,
        );
    }

    // Recurse into spec versions
    if let Some(versions) = obj.get("versions").and_then(|v| v.as_array()) {
        for (i, ver) in versions.iter().enumerate() {
            if let Some(schema) = ver.get("schema") {
                check_no_nullable_in_any_of(
                    schema,
                    &format!("{path}.versions[{i}].schema"),
                    violations,
                );
            }
        }
    }
    if let Some(schema) = obj.get("openAPIV3Schema") {
        check_no_nullable_in_any_of(schema, &format!("{path}.openAPIV3Schema"), violations);
    }
}

/// Kubernetes 1.37 rejects a CRD whose schema default holds a null for a
/// property with an `enum` (`Unsupported value: null`), so no default may (#1207).
#[test]
fn crd_schema_defaults_hold_no_null_enum_member() {
    use kube::CustomResourceExt;

    for crd in [
        serde_json::to_value(ServarrApp::crd()).unwrap(),
        serde_json::to_value(MediaStack::crd()).unwrap(),
    ] {
        let mut violations = Vec::new();
        null_enum_defaults(&crd, "$", &mut violations);
        assert!(
            violations.is_empty(),
            "null enum members in schema defaults:\n{}",
            violations.join("\n")
        );
    }
}

fn null_enum_defaults(value: &serde_json::Value, path: &str, violations: &mut Vec<String>) {
    if let Some(default) = value.get("default") {
        null_enum_members(default, value, &format!("{path}.default"), violations);
    }
    match value {
        serde_json::Value::Object(object) => {
            for (key, member) in object {
                null_enum_defaults(member, &format!("{path}.{key}"), violations);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                null_enum_defaults(item, &format!("{path}[{index}]"), violations);
            }
        }
        _ => {}
    }
}

/// Walk a default value together with its schema, at every depth.
fn null_enum_members(
    default: &serde_json::Value,
    schema: &serde_json::Value,
    path: &str,
    violations: &mut Vec<String>,
) {
    match default {
        serde_json::Value::Null if schema.get("enum").is_some() => violations.push(path.into()),
        serde_json::Value::Object(object) => {
            for (key, member) in object {
                let child = schema
                    .get("properties")
                    .and_then(|properties| properties.get(key))
                    .or_else(|| schema.get("additionalProperties"));
                if let Some(child) = child {
                    null_enum_members(member, child, &format!("{path}.{key}"), violations);
                }
            }
        }
        serde_json::Value::Array(items) => {
            if let Some(child) = schema.get("items") {
                for (index, item) in items.iter().enumerate() {
                    null_enum_members(item, child, &format!("{path}[{index}]"), violations);
                }
            }
        }
        _ => {}
    }
}
