use servarr_crds::ServarrAppSpec;

use super::*;

// ── untrusted quantities (#1002) ──

#[test]
fn parse_cpu_negative_is_rejected() {
    assert_eq!(parse_cpu("-1"), None);
    assert_eq!(parse_cpu("-0.5"), None);
}

#[test]
fn parse_cpu_non_finite_is_rejected() {
    assert_eq!(parse_cpu("NaN"), None);
    assert_eq!(parse_cpu("inf"), None);
    assert_eq!(parse_cpu("-inf"), None);
}

#[test]
fn is_negative_or_non_finite_matches_only_bad_values() {
    for value in ["-1", "-100m", "NaN", "inf"] {
        assert!(is_negative_or_non_finite(value), "{value}");
    }
    for value in ["", "0", "500m", "1.5", "100u"] {
        assert!(!is_negative_or_non_finite(value), "{value}");
    }
}

#[test]
fn parse_memory_overflow_is_none() {
    assert_eq!(parse_memory("18446744073709551615Ki"), None);
    assert_eq!(parse_memory("16Ei"), None);
}

#[test]
fn parse_memory_reads_every_kubernetes_suffix() {
    for (value, bytes) in [
        ("1k", 1_000),
        ("1P", 1_000_000_000_000_000),
        ("1E", 1_000_000_000_000_000_000),
        ("1Pi", 1 << 50),
        ("1Ei", 1 << 60),
    ] {
        assert_eq!(parse_memory(value), Some(bytes), "{value}");
    }
}

proptest::proptest! {
    #[test]
    fn parse_cpu_never_panics(value in ".*") {
        let _ = parse_cpu(&value);
    }

    #[test]
    fn parse_memory_never_panics(value in "[0-9]{0,25}(k|K|M|G|T|P|E|Ki|Mi|Gi|Ti|Pi|Ei)?|.*") {
        let _ = parse_memory(&value);
    }

    #[test]
    fn parse_cpu_millicores_agree_with_cores(n in 0u64..=1_000) {
        proptest::prop_assert_eq!(parse_cpu(&format!("{n}")), parse_cpu(&format!("{}m", n * 1000)));
    }

    #[test]
    fn parse_memory_binary_units_agree_with_bytes(n in 0u64..=1_000_000) {
        proptest::prop_assert_eq!(parse_memory(&format!("{n}Ki")), parse_memory(&format!("{}", n * 1024)));
    }
}

fn bounds_errors(cpu: (&str, &str), memory: (&str, &str)) -> Vec<String> {
    let spec: ServarrAppSpec = serde_json::from_value(serde_json::json!({
        "app": "Sonarr",
        "resources": {
            "limits": { "cpu": cpu.0, "memory": memory.0 },
            "requests": { "cpu": cpu.1, "memory": memory.1 },
        },
    }))
    .unwrap();
    let mut errors = Vec::new();
    validate_resource_bounds(&spec, &mut errors);
    errors
}

#[test]
fn a_bad_cpu_quantity_is_a_validation_error() {
    for (limit, request, field) in [("-1", "500m", "limits"), ("1", "NaN", "requests")] {
        let errors = bounds_errors((limit, request), ("1Gi", "1Gi"));
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains(&format!("resources.{field}.cpu")),
            "{errors:?}"
        );
    }
}

#[test]
fn a_new_memory_suffix_reaches_the_bounds_comparison() {
    let errors = bounds_errors(("1", "1"), ("1k", "1Pi"));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("resources.limits.memory"), "{errors:?}");
}
