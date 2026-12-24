use kube::api::DynamicObject;
use serde_json::json;
use servarr_crds::{AppConfig, AppDefaults, AppType, GatewayParentRef, RouteType, ServarrApp};

use crate::common;

/// Build a TCPRoute (gateway.networking.k8s.io/v1alpha2) for TLS pass-through.
///
/// Returns `Some` only when the gateway is enabled and `route_type` is `Tcp`
/// (or TLS is enabled, which forces TCP mode).
pub fn build(app: &ServarrApp) -> Result<Option<DynamicObject>, String> {
    let Some(gateway) = app.spec.gateway.as_ref() else {
        return Ok(None);
    };
    build_route(app, common::app_name(app), &gateway.parent_refs, 0)
}

/// Every TCPRoute of the app. The file server has a second port, and a route to it needs
/// its own Gateway listener.
pub fn build_all(app: &ServarrApp) -> Result<Vec<DynamicObject>, String> {
    let mut routes: Vec<DynamicObject> = build(app)?.into_iter().collect();
    if let Some(AppConfig::FileServer(ref config)) = app.spec.app_config
        && !config.sftp_parent_refs.is_empty()
    {
        let name = format!("{}-sftp", common::app_name(app));
        routes.extend(build_route(app, name, &config.sftp_parent_refs, 1)?);
    }
    Ok(routes)
}

fn build_route(
    app: &ServarrApp,
    name: String,
    parents: &[GatewayParentRef],
    port_index: usize,
) -> Result<Option<DynamicObject>, String> {
    let Some(gateway) = app.spec.gateway.as_ref() else {
        return Ok(None);
    };
    if !gateway.is_enabled() {
        return Ok(None);
    }

    // Only build a TCPRoute when route_type is Tcp or TLS is enabled.
    // Use effective_route_type to get app-specific defaults (e.g., Tcp for SshBastion).
    let use_tcp = matches!(gateway.effective_route_type(&app.spec.app), RouteType::Tcp)
        || gateway.tls.as_ref().is_some_and(|t| t.enabled);

    if !use_tcp {
        return Ok(None);
    }

    let defaults = AppDefaults::try_for_app(&app.spec.app)
        .inspect_err(|e| common::log_app_defaults_error(app, e))?;
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    // The FileServer route must name the port that `sshd` listens on.
    let port = if app.spec.app == AppType::FileServer {
        let (rsync, sftp) = crate::file_server::ports(app);
        if port_index == 0 { rsync } else { sftp }
    } else {
        svc_spec.ports.get(port_index).map_or(80, |p| p.port)
    };

    let ns = common::app_namespace(app);

    let parent_refs: Vec<serde_json::Value> = parents
        .iter()
        .map(|pr| {
            let mut ref_obj = json!({
                "name": pr.name,
            });
            if !pr.namespace.is_empty() {
                ref_obj["namespace"] = json!(pr.namespace);
            }
            if !pr.section_name.is_empty() {
                ref_obj["sectionName"] = json!(pr.section_name);
            }
            ref_obj
        })
        .collect();

    let route = json!({
        "apiVersion": "gateway.networking.k8s.io/v1alpha2",
        "kind": "TCPRoute",
        "metadata": {
            "name": name,
            "namespace": ns,
            "labels": common::labels(app),
            "ownerReferences": [common::owner_reference(app)],
        },
        "spec": {
            "parentRefs": parent_refs,
            "rules": [{
                "backendRefs": [{
                    "name": common::service_name(app),
                    "port": port,
                }],
            }],
        },
    });

    Ok(Some(
        serde_json::from_value(route).map_err(|e| format!("failed to build TCPRoute: {e}"))?,
    ))
}
