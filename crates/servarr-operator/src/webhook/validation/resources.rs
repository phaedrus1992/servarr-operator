use servarr_crds::{AppConfig, RouteType, ServarrAppSpec};

pub(super) fn validate_port_ranges(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let check_port = |port: i32, label: &str, errors: &mut Vec<String>| {
        if !(1..=65535).contains(&port) {
            errors.push(format!("{label}: port {port} out of range 1-65535"));
        }
    };

    if let Some(ref svc) = spec.service {
        for p in &svc.ports {
            check_port(p.port, &format!("service.ports[{}].port", p.name), errors);
            if let Some(cp) = p.container_port {
                check_port(
                    cp,
                    &format!("service.ports[{}].containerPort", p.name),
                    errors,
                );
            }
            if let Some(hp) = p.host_port {
                check_port(hp, &format!("service.ports[{}].hostPort", p.name), errors);
            }
        }
    }

    if let Some(AppConfig::Transmission(ref tc)) = spec.app_config
        && let Some(ref peer) = tc.peer_port
    {
        check_port(peer.port, "appConfig.transmission.peerPort.port", errors);
    }
}

pub(super) fn validate_resource_bounds(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(ref res) = spec.resources {
        // A value that does not parse skips the comparison below, so a
        // negative or non-finite CPU quantity needs its own error.
        for (field, value) in [("limits", &res.limits.cpu), ("requests", &res.requests.cpu)] {
            if is_negative_or_non_finite(value) {
                errors.push(format!(
                    "resources.{field}.cpu ({value}) is not a valid CPU quantity; \
                     use a value such as \"500m\" or \"1\""
                ));
            }
        }
        if let (Some(limit_val), Some(req_val)) =
            (parse_cpu(&res.limits.cpu), parse_cpu(&res.requests.cpu))
            && limit_val < req_val
        {
            errors.push(format!(
                "resources.limits.cpu ({}) must be >= resources.requests.cpu ({})",
                res.limits.cpu, res.requests.cpu
            ));
        }
        if let (Some(limit_val), Some(req_val)) = (
            parse_memory(&res.limits.memory),
            parse_memory(&res.requests.memory),
        ) && limit_val < req_val
        {
            errors.push(format!(
                "resources.limits.memory ({}) must be >= resources.requests.memory ({})",
                res.limits.memory, res.requests.memory
            ));
        }
    }
}

pub(super) fn validate_gateway_hosts(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let Some(ref gw) = spec.gateway else { return };
    if !gw.is_enabled() {
        return;
    }
    match gw.effective_route_type(&spec.app) {
        RouteType::Http => {
            if gw.hosts.is_empty() {
                errors
                    .push("gateway.hosts must be non-empty when an HTTP gateway is enabled".into());
            }
        }
        RouteType::Tcp => {
            if !gw.hosts.is_empty() {
                errors.push(
                    "gateway.hosts is not supported for TCP routes (TCPRoute has no hostname \
                     field); remove hosts or switch to an HTTP route type"
                        .into(),
                );
            }
        }
    }
}

fn is_negative_or_non_finite(cpu: &str) -> bool {
    let number = cpu.strip_suffix('m').unwrap_or(cpu);
    number.starts_with('-') || number.parse::<f64>().is_ok_and(|v| !v.is_finite())
}

/// Parse CPU quantity to millicores for comparison.
fn parse_cpu(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    if let Some(m) = s.strip_suffix('m') {
        m.parse().ok()
    } else {
        s.parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| (v * 1000.0) as u64)
    }
}

/// Parse memory quantity to bytes for comparison.
fn parse_memory(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    // A binary suffix comes before the decimal suffix that it ends with.
    for (suffix, multiplier) in [
        ("Ei", 1u64 << 60),
        ("Pi", 1u64 << 50),
        ("Ti", 1024u64 * 1024 * 1024 * 1024),
        ("Gi", 1024 * 1024 * 1024),
        ("Mi", 1024 * 1024),
        ("Ki", 1024),
        ("E", 1000 * 1000 * 1000 * 1000 * 1000 * 1000),
        ("P", 1000 * 1000 * 1000 * 1000 * 1000),
        ("T", 1000 * 1000 * 1000 * 1000),
        ("G", 1000 * 1000 * 1000),
        ("M", 1000 * 1000),
        ("K", 1000),
        ("k", 1000),
    ] {
        if let Some(num) = s.strip_suffix(suffix) {
            return num
                .parse::<u64>()
                .ok()
                .and_then(|v| v.checked_mul(multiplier));
        }
    }
    s.parse().ok()
}

#[cfg(test)]
#[path = "resources_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "resources_quantity_tests.rs"]
mod quantity_tests;
