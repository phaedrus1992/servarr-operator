//! Kubernetes probe construction for app containers.

use k8s_openapi::api::core::v1::{ExecAction, HTTPGetAction, Probe, TCPSocketAction};
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use servarr_crds::{
    AppConfig, AppType, ProbeConfig, ProbeSpec, ProbeType, ServarrApp, ServiceSpec,
};

pub(super) fn build_probe(config: &ProbeConfig, svc_spec: &ServiceSpec) -> Probe {
    let first_port = svc_spec
        .ports
        .first()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "http".into());

    let mut probe = Probe {
        initial_delay_seconds: Some(config.initial_delay_seconds),
        period_seconds: Some(config.period_seconds),
        timeout_seconds: Some(config.timeout_seconds),
        failure_threshold: Some(config.failure_threshold),
        ..Default::default()
    };

    match config.probe_type.unwrap_or_default() {
        ProbeType::Http => {
            probe.http_get = Some(HTTPGetAction {
                path: Some(config.path.clone()),
                port: IntOrString::String(first_port),
                ..Default::default()
            });
        }
        ProbeType::Tcp => {
            probe.tcp_socket = Some(TCPSocketAction {
                port: IntOrString::String(first_port),
                ..Default::default()
            });
        }
        ProbeType::Exec => {
            probe.exec = Some(ExecAction {
                command: Some(config.command.clone()),
            });
        }
    }

    probe
}

/// Build a startup probe from the liveness config with generous timeouts.
/// This gives containers up to 600s to start before the liveness probe takes over.
///
/// 600s, not the more common 300s: a real MediaStack deploys many apps at once, and a
/// modest node (the operator's actual target — home servers, not a beefy cluster) sees
/// heavy CPU contention for the first minute or so while every container pulls its image
/// and starts. Measured directly: deploying all 14 apps at once on a kind node briefly
/// saturated 4+ CPU cores (350-440% in `docker stats`), which stretched a slow-starting
/// app's own network calls well past 300s in testing (#764) even though the same calls
/// completed in well under a second in isolation, with no contention. 300s only budgets
/// for one app's own worst-case startup, not for what "many apps at once" does to that
/// budget.
pub(super) fn build_startup_probe(liveness_config: &ProbeConfig, svc_spec: &ServiceSpec) -> Probe {
    let mut probe = build_probe(liveness_config, svc_spec);
    probe.initial_delay_seconds = None; // K8s strips default 0, avoid drift
    probe.period_seconds = Some(10);
    probe.timeout_seconds = Some(5);
    probe.failure_threshold = Some(60);
    probe
}

/// Run the Transmission HTTP probe as `curl` inside the pod.
///
/// An image that enables auth, or an RPC whitelist, rejects a plain HTTP probe from the node.
/// A request to localhost passes both, with the operator credentials when they exist (#879).
pub(super) fn maybe_override_probes_for_auth(app: &ServarrApp, probes: &ProbeSpec) -> ProbeSpec {
    let probe_type = probes.liveness.probe_type.unwrap_or_default();
    let has_operator_credentials = app.spec.admin_credentials.is_some()
        || app
            .spec
            .app_config
            .as_ref()
            .is_some_and(|c| matches!(c, AppConfig::Transmission(tc) if tc.auth.is_some()));
    // With credentials, any probe that is not already `exec` is replaced. Without them,
    // only an HTTP probe fails, so a TCP probe stays.
    let replace = match probe_type {
        ProbeType::Exec => false,
        ProbeType::Http => true,
        ProbeType::Tcp => has_operator_credentials,
    };
    if !matches!(app.spec.app, AppType::Transmission) || !replace {
        return probes.clone();
    }
    let request = if has_operator_credentials {
        r#"curl -sf -u "$USER:$PASS" http://localhost:9091/ >/dev/null"#
    } else {
        "curl -sf http://localhost:9091/ >/dev/null"
    };
    let command: Vec<String> = vec!["/bin/sh".into(), "-c".into(), request.into()];
    let exec = |probe: &ProbeConfig| ProbeConfig {
        probe_type: Some(ProbeType::Exec),
        command: command.clone(),
        initial_delay_seconds: probe.initial_delay_seconds,
        period_seconds: probe.period_seconds,
        timeout_seconds: probe.timeout_seconds,
        failure_threshold: probe.failure_threshold,
        ..Default::default()
    };
    ProbeSpec {
        liveness: exec(&probes.liveness),
        readiness: exec(&probes.readiness),
    }
}
