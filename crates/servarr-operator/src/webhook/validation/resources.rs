use servarr_crds::{AppConfig, AppDefaults, RouteType, ServarrAppSpec};

use super::quantity::parse_quantity;

pub(super) fn validate_port_ranges(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let check_port = |port: i32, label: &str, errors: &mut Vec<String>| {
        if !(1..=65535).contains(&port) {
            errors.push(format!("{label}: port {port} out of range 1-65535"));
        }
    };

    if let Some(ref svc) = spec.service {
        // A Service needs a port, and each URL to the app uses the first one.
        if svc.ports.is_empty() {
            errors.push("service.ports: give at least one port, or omit service".to_string());
        }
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
    let Some(ref own) = spec.resources else {
        return;
    };
    // The pod gets the built-in default for each empty value, so that is what is checked.
    let res = match AppDefaults::try_for_app(&spec.app) {
        Ok(defaults) => own.merge_with(&defaults.resources),
        Err(reason) => {
            errors.push(format!("resources: {reason}"));
            return;
        }
    };
    for (name, example, limit, request) in [
        (
            "cpu",
            "\"500m\" or \"1\"",
            &res.limits.cpu,
            &res.requests.cpu,
        ),
        (
            "memory",
            "\"512Mi\" or \"1.5Gi\"",
            &res.limits.memory,
            &res.requests.memory,
        ),
    ] {
        // An empty string means that the value is not set.
        let mut check = |side: &str, value: &str| {
            if value.is_empty() {
                return None;
            }
            parse_quantity(value)
                .map_err(|reason| {
                    errors.push(format!(
                        "resources.{side}.{name} ({value}) {reason}; use a value such as {example}"
                    ));
                })
                .ok()
        };
        let parsed = (check("limits", limit), check("requests", request));
        if let (Some(limit_value), Some(request_value)) = parsed
            && limit_value < request_value
        {
            errors.push(format!(
                "resources.limits.{name} ({limit}) must be >= resources.requests.{name} \
                 ({request}). An empty value takes the built-in default of the app"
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

#[cfg(test)]
#[path = "resources_tests.rs"]
mod tests;
