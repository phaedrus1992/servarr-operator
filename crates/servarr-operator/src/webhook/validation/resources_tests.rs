use super::super::quantity::{Amount, parse_quantity};
use servarr_crds::*;

use super::super::testhelpers::minimal_spec;
use super::*;

// ── validate_port_ranges ──

#[test]
fn port_ranges_valid_port() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.service = Some(ServiceSpec {
        ports: vec![ServicePort {
            name: "http".into(),
            port: 8080,
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_port_ranges(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn port_ranges_port_zero() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.service = Some(ServiceSpec {
        ports: vec![ServicePort {
            name: "http".into(),
            port: 0,
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_port_ranges(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("out of range"));
}

#[test]
fn port_ranges_port_65536() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.service = Some(ServiceSpec {
        ports: vec![ServicePort {
            name: "http".into(),
            port: 65536,
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_port_ranges(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("out of range"));
}

#[test]
fn port_ranges_container_port_out_of_range() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.service = Some(ServiceSpec {
        ports: vec![ServicePort {
            name: "http".into(),
            port: 80,
            container_port: Some(70000),
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_port_ranges(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("containerPort"));
}

#[test]
fn port_ranges_host_port_out_of_range() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.service = Some(ServiceSpec {
        ports: vec![ServicePort {
            name: "http".into(),
            port: 80,
            host_port: Some(-1),
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_port_ranges(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("hostPort"));
}

#[test]
fn port_ranges_transmission_peer_port_out_of_range() {
    let mut spec = minimal_spec(AppType::Transmission);
    spec.app_config = Some(AppConfig::Transmission(TransmissionConfig {
        peer_port: Some(PeerPortConfig {
            port: 0,
            ..Default::default()
        }),
        ..Default::default()
    }));
    let mut errors = Vec::new();
    validate_port_ranges(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("peerPort"));
}

// ── validate_resource_bounds ──

#[test]
fn resource_bounds_no_resources() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_resource_bounds(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn resource_bounds_cpu_limit_gte_request() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.resources = Some(ResourceRequirements {
        limits: ResourceList {
            cpu: "1".into(),
            memory: "".into(),
        },
        requests: ResourceList {
            cpu: "500m".into(),
            memory: "".into(),
        },
    });
    let mut errors = Vec::new();
    validate_resource_bounds(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn resource_bounds_cpu_limit_lt_request() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.resources = Some(ResourceRequirements {
        limits: ResourceList {
            cpu: "250m".into(),
            memory: "".into(),
        },
        requests: ResourceList {
            cpu: "500m".into(),
            memory: "".into(),
        },
    });
    let mut errors = Vec::new();
    validate_resource_bounds(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("limits.cpu"));
}

#[test]
fn resource_bounds_memory_limit_lt_request() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.resources = Some(ResourceRequirements {
        limits: ResourceList {
            cpu: "".into(),
            memory: "256Mi".into(),
        },
        requests: ResourceList {
            cpu: "".into(),
            memory: "512Mi".into(),
        },
    });
    let mut errors = Vec::new();
    validate_resource_bounds(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("limits.memory"));
}

#[test]
fn resource_bounds_empty_cpu_no_error() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.resources = Some(ResourceRequirements {
        limits: ResourceList {
            cpu: "".into(),
            memory: "".into(),
        },
        requests: ResourceList {
            cpu: "".into(),
            memory: "".into(),
        },
    });
    let mut errors = Vec::new();
    validate_resource_bounds(&spec, &mut errors);
    assert!(errors.is_empty());
}

// ── validate_gateway_hosts ──

#[test]
fn gateway_hosts_disabled() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.gateway = Some(GatewaySpec {
        enabled: Some(false),
        hosts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_gateway_hosts(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn gateway_hosts_enabled_with_hosts() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.gateway = Some(GatewaySpec {
        enabled: Some(true),
        hosts: vec!["sonarr.example.com".into()],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_gateway_hosts(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn gateway_hosts_enabled_empty_hosts() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.gateway = Some(GatewaySpec {
        enabled: Some(true),
        hosts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_gateway_hosts(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("non-empty"));
}

#[test]
fn gateway_hosts_tcp_route_empty_hosts_ok() {
    // SshBastion is always TCP; empty hosts must pass (TCPRoute has no hostname field).
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.gateway = Some(GatewaySpec {
        enabled: Some(true),
        hosts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_gateway_hosts(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn gateway_hosts_tcp_route_non_empty_hosts_rejected() {
    // Non-empty hosts on a TCP route are silently discarded by the Gateway API —
    // surface that as a validation error rather than silently accepting bad config.
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.gateway = Some(GatewaySpec {
        enabled: Some(true),
        hosts: vec!["bastion.example.com".into()],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_gateway_hosts(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("TCP"));
}

// ── untrusted quantities (#1002, #1023) ──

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
fn a_new_memory_suffix_reaches_the_bounds_comparison() {
    let errors = bounds_errors(("1", "1"), ("1k", "1Pi"));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("resources.limits.memory"), "{errors:?}");
}

#[test]
fn every_kubernetes_quantity_form_is_accepted() {
    for cpu in ["500m", "1", "1.5", ".5", "0.5m", "100u", "1e3", "+2", "0"] {
        let errors = bounds_errors((cpu, cpu), ("", ""));
        assert!(errors.is_empty(), "cpu {cpu}: {errors:?}");
    }
    for memory in [
        "128974848",
        "129e6",
        "129M",
        "123Mi",
        "1.5Gi",
        "1k",
        "1Ei",
        "0",
    ] {
        let errors = bounds_errors(("", ""), (memory, memory));
        assert!(errors.is_empty(), "memory {memory}: {errors:?}");
    }
}

#[test]
fn an_invalid_quantity_is_a_validation_error() {
    for bad in [
        "abc", "-1", "-1Gi", "NaN", "inf", "1 Gi", "1gb", "16Ei", "1e30",
    ] {
        for (cpu, memory, field) in [
            ((bad, ""), ("", ""), "resources.limits.cpu"),
            (("", bad), ("", ""), "resources.requests.cpu"),
            (("", ""), (bad, ""), "resources.limits.memory"),
            (("", ""), ("", bad), "resources.requests.memory"),
        ] {
            let errors = bounds_errors(cpu, memory);
            assert_eq!(errors.len(), 1, "{field} {bad}: {errors:?}");
            assert!(errors[0].contains(field), "{field} {bad}: {errors:?}");
        }
    }
}

#[test]
fn fractional_values_reach_the_bounds_comparison() {
    for (cpu, memory, field) in [
        (("", ""), ("1Gi", "1.5Gi"), "resources.limits.memory"),
        (("", ""), ("1G", "1Gi"), "resources.limits.memory"),
        (("0.5m", "1m"), ("", ""), "resources.limits.cpu"),
        (("100u", "1m"), ("", ""), "resources.limits.cpu"),
    ] {
        let errors = bounds_errors(cpu, memory);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains(field), "{errors:?}");
    }
}

proptest::proptest! {
    #[test]
    fn any_quantity_text_is_handled_without_a_panic(value in "[-+.0-9eEikKMGTPmun ]{0,30}|.*") {
        let _ = bounds_errors((&value, &value), (&value, &value));
    }
}

/// The amount of a text that must parse.
fn amount(text: &str) -> Amount {
    parse_quantity(text).unwrap_or_else(|reason| panic!("{text} {reason}"))
}

#[test]
fn the_edges_of_the_grammar_give_the_expected_reason() {
    // A part below one billionth rounds up, however small it is.
    assert_eq!(amount("123e-100"), amount("1n"));
    assert_eq!(amount("1e-100"), amount("1n"));
    assert_eq!(amount("-0"), amount("0"));
    assert_eq!(amount("+0"), amount("0"));
    assert_eq!(
        parse_quantity("1e99999999999"),
        Err("is not a Kubernetes quantity")
    );
    assert_eq!(
        parse_quantity("1.0000000000000000000000000000000000000001"),
        Err("has too many digits")
    );
}

proptest::proptest! {
    #[test]
    fn amounts_order_as_their_numbers_across_suffixes(
        a in 0u64..=1_000_000, b in 0u64..=1_000_000,
    ) {
        let kibi = amount(&format!("{a}Ki"));
        let units = amount(&format!("{b}"));
        proptest::prop_assert_eq!(kibi.cmp(&units), (a * 1024).cmp(&b));
    }

    #[test]
    fn forms_of_one_number_are_equal(n in 0u64..=1_000_000) {
        let whole = amount(&format!("{n}"));
        proptest::prop_assert_eq!(amount(&format!("{n}000m")), whole);
        proptest::prop_assert_eq!(amount(&format!("{n}k")), amount(&format!("{n}e3")));
    }

    #[test]
    fn a_long_fraction_rounds_up_to_a_billionth(billionths in 0u64..1_000_000_000, rest in 1u64..1_000) {
        let text = format!("0.{billionths:09}{rest:03}");
        let up = format!("{}n", billionths + 1);
        proptest::prop_assert_eq!(amount(&text), amount(&up));
    }

    #[test]
    fn a_value_above_the_largest_is_too_large(extra in 1u64..1_000_000) {
        let text = format!("{}", i64::MAX as u128 + u128::from(extra));
        proptest::prop_assert_eq!(parse_quantity(&text), Err("is too large"));
    }
}

#[test]
fn a_service_with_no_port_is_refused() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.service = Some(ServiceSpec {
        ports: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();

    validate_port_ranges(&spec, &mut errors);

    assert_eq!(
        errors,
        ["service.ports: give at least one port, or omit service"]
    );
}

#[test]
fn a_limit_below_the_default_request_is_rejected() {
    let mut spec = minimal_spec(AppType::Sonarr);
    spec.resources = Some(ResourceRequirements {
        limits: ResourceList {
            cpu: "50m".into(),
            memory: String::new(),
        },
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_resource_bounds(&spec, &mut errors);
    assert_eq!(
        errors,
        [
            "resources.limits.cpu (50m) must be >= resources.requests.cpu (100m). \
          An empty value takes the built-in default of the app"
        ]
    );
}
