use servarr_crds::*;

use super::super::testhelpers::minimal_spec;
use super::*;

// ── parse_cpu ──

#[test]
fn parse_cpu_empty_string() {
    assert_eq!(parse_cpu(""), None);
}

#[test]
fn parse_cpu_millicores() {
    assert_eq!(parse_cpu("500m"), Some(500));
}

#[test]
fn parse_cpu_whole_cores() {
    assert_eq!(parse_cpu("1"), Some(1000));
}

#[test]
fn parse_cpu_fractional_cores() {
    assert_eq!(parse_cpu("2.5"), Some(2500));
}

#[test]
fn parse_cpu_quarter_core() {
    assert_eq!(parse_cpu("0.25"), Some(250));
}

#[test]
fn parse_cpu_100m() {
    assert_eq!(parse_cpu("100m"), Some(100));
}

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

// ── parse_memory ──

#[test]
fn parse_memory_empty_string() {
    assert_eq!(parse_memory(""), None);
}

#[test]
fn parse_memory_raw_bytes() {
    assert_eq!(parse_memory("1024"), Some(1024));
}

#[test]
fn parse_memory_ki() {
    assert_eq!(parse_memory("1Ki"), Some(1024));
}

#[test]
fn parse_memory_mi() {
    assert_eq!(parse_memory("1Mi"), Some(1_048_576));
}

#[test]
fn parse_memory_gi() {
    assert_eq!(parse_memory("1Gi"), Some(1_073_741_824));
}

#[test]
fn parse_memory_ti() {
    assert_eq!(parse_memory("1Ti"), Some(1_099_511_627_776));
}

#[test]
fn parse_memory_k_decimal() {
    assert_eq!(parse_memory("1K"), Some(1_000));
}

#[test]
fn parse_memory_m_decimal() {
    assert_eq!(parse_memory("1M"), Some(1_000_000));
}

#[test]
fn parse_memory_g_decimal() {
    assert_eq!(parse_memory("1G"), Some(1_000_000_000));
}

#[test]
fn parse_memory_t_decimal() {
    assert_eq!(parse_memory("1T"), Some(1_000_000_000_000));
}

#[test]
fn parse_memory_512mi() {
    assert_eq!(parse_memory("512Mi"), Some(536_870_912));
}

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

// ── untrusted quantities (#1002) ──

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
    fn parse_cpu_reads_millicores(n in 0u64..=1_000_000) {
        proptest::prop_assert_eq!(parse_cpu(&format!("{n}m")), Some(n));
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
