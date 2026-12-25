//! Give Subgen the address and the API key of Jellyfin.

use super::*;

/// Patch Jellyfin env vars onto the Subgen Deployment.
///
/// Called on every reconcile when `subgen_sync.enabled` is true.
///
/// Returns one note for each Jellyfin app that Subgen does not use.
pub(super) async fn sync_subgen_jellyfin(
    client: &Client,
    subgen: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<Vec<String>, TenantSafeMessage> {
    let subgen_name = subgen.name_any();
    let ns = subgen.namespace().unwrap_or_else(|| "default".into());

    // The pod resolves its `secretKeyRef` in its own namespace.
    if target_ns != ns {
        return Err(TenantSafeMessage::new(format!(
            "subgenSync.namespaceScope is {target_ns}, but Subgen in {ns} cannot read a Secret \
             of another namespace. Remove namespaceScope, and run Jellyfin next to Subgen"
        )));
    }

    // Find Jellyfin in target namespace
    let all_apps = Api::<ServarrApp>::namespaced(client.clone(), target_ns);
    let app_list = all_apps
        .list(&kube::api::ListParams::default())
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to list ServarrApps: {}",
                kube_err_public_summary(&e)
            ))
        })?;

    let (primary, others) = pick_primary(app_list.items, AppType::Jellyfin);
    let jellyfin = match &primary {
        Some(j) => j,
        None => {
            warn!(subgen = %subgen_name,
                "subgen-sync: no Jellyfin CR found in namespace {target_ns}, skipping");
            return Err(TenantSafeMessage::new(format!(
                "no Jellyfin CR found in namespace {target_ns}"
            )));
        }
    };

    let skipped: Vec<String> = others
        .iter()
        .map(|app| format!("jellyfin {app} (Subgen holds one)"))
        .collect();
    let name_skipped =
        |message: String| TenantSafeMessage::new(with_skipped_suffix(message, &skipped));

    // Verify Jellyfin's API key secret is accessible (fail fast before patching Deployment).
    let jf_secret_name = match jellyfin.spec.api_key_secret.as_deref() {
        Some(s) => s.to_string(),
        None => {
            warn!(subgen = %subgen_name,
                "subgen-sync: Jellyfin CR has no apiKeySecret, skipping");
            return Err(name_skipped(format!(
                "Jellyfin {} has no apiKeySecret. The primary is the app with no \
                     spec.instance, or else the first by name",
                jellyfin.name_any()
            )));
        }
    };
    // Verify the secret is readable; the Deployment will reference it via secretKeyRef.
    servarr_api::read_secret_key(client, target_ns, &jf_secret_name, "api-key")
        .await
        .map_err(|e| {
            name_skipped(format!(
                "Jellyfin API key secret {jf_secret_name} unreadable: {}",
                e.public_summary()
            ))
        })?;

    let jf_app_name = servarr_resources::common::service_name(jellyfin);
    let jf_defaults = servarr_crds::AppDefaults::try_for_app(&jellyfin.spec.app)
        .map_err(|e| name_skipped(format!("failed to load app defaults: {e}")))?;
    let jf_svc_spec = jellyfin
        .spec
        .service
        .as_ref()
        .unwrap_or(&jf_defaults.service);
    // Jellyfin listens on 8096, so `url_port` is not the fallback here.
    let jf_port = jf_svc_spec.ports.first().map_or(8096, |p| p.port);
    let jf_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{jf_app_name}.{target_ns}.svc:{jf_port}"));

    // Patch the env vars onto the Subgen Deployment via SSA.
    // JELLYFIN_TOKEN uses secretKeyRef so the token is never stored plaintext in the Deployment.
    let deploy_api = Api::<Deployment>::namespaced(client.clone(), &ns);
    // A partial apply removes each field that its manager owns and omits, so this one does not
    // share the manager of the Deployment apply.
    let pp = PatchParams::apply("servarr-operator/subgen").force();
    let patch = serde_json::json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": &subgen_name },
        "spec": {
            "template": {
                "spec": {
                    "containers": [{
                        "name": subgen.spec.app.as_str(),
                        "env": [
                            { "name": "JELLYFIN_SERVER", "value": jf_url },
                            {
                                "name": "JELLYFIN_TOKEN",
                                "valueFrom": {
                                    "secretKeyRef": {
                                        "name": &jf_secret_name,
                                        "key": "api-key"
                                    }
                                }
                            },
                        ]
                    }]
                }
            }
        }
    });

    deploy_api
        .patch(&subgen_name, &pp, &Patch::Apply(patch))
        .await
        .map_err(|e| {
            name_skipped(format!(
                "failed to patch Subgen Deployment for Jellyfin {jf_app_name}: {}",
                kube_err_public_summary(&e)
            ))
        })?;

    info!(subgen = %subgen_name, jellyfin = %jf_app_name, "subgen-sync: injected Jellyfin env vars");
    Ok(skipped)
}
