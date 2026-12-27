//! Warning Events about a spec that the operator accepts but does not apply as written.

use super::*;

pub(super) async fn publish(pass: &Pass<'_>) {
    deprecated_image_override(pass).await;
    stale_default_image(pass).await;
    deprecated_transmission_auth(pass).await;
    skipped_seerr_migration(pass).await;
}

fn warning(reason: &'static str, note: TenantSafeMessage) -> TenantEvent {
    TenantEvent {
        type_: EventType::Warning,
        reason,
        note,
        action: "BuildDeployment",
    }
}

/// A stale `DEFAULT_IMAGE_OVERSEERR_*` variable can set the image through the legacy fallback
/// (#534). An explicit `spec.image` outranks the variable, so such an app gets no Event.
async fn deprecated_image_override(pass: &Pass<'_>) {
    let app_type = pass.app.spec.app.as_str();
    if pass.app.spec.image.is_none() && pass.ctx.legacy_image_override_apps.contains(app_type) {
        publish_deprecated_image_override(&pass.recorder, &pass.obj_ref, app_type).await;
    }
}

/// `helm upgrade --reuse-values` can keep an old `defaultImages.<app>` value (#638).
///
/// The note does not say that the value is stale, because an intentional pin looks the same. The
/// legacy-variable Event covers its apps, so they get no second Event.
async fn stale_default_image(pass: &Pass<'_>) {
    let app_type = pass.app.spec.app.as_str();
    let builtin = AppDefaults::try_for_app(&pass.app.spec.app).inspect_err(|e| {
        warn!(
            name = %pass.name, %app_type, error = %e,
            "AppDefaults::try_for_app failed for the StaleDefaultImage check -- should be \
             unreachable since deployment::build already resolved defaults for this app_type"
        );
    });
    if pass.app.spec.image.is_some() || pass.ctx.legacy_image_override_apps.contains(app_type) {
        return;
    }
    let (Some(env_override), Ok(builtin)) = (pass.ctx.image_overrides.get(app_type), builtin)
    else {
        return;
    };
    // Compare the merged image that `deployment::build` deploys. A repo-only or tag-only
    // override takes the other half from the builtin default.
    let effective = env_override.clone().merge_with(&builtin.image);
    if effective.repository == builtin.image.repository && effective.tag == builtin.image.tag {
        return;
    }
    let note = TenantSafeMessage::new(format!(
        "image resolved via defaultImages.{app_type} Helm value \
         ({effective_repo}:{effective_tag}) which differs from this \
         operator version's built-in default ({builtin_repo}:{builtin_tag}) \
         -- if this is left over from `helm upgrade --reuse-values`, \
         re-run with --reset-then-reuse-values (Helm 3.14+) or remove the \
         override; if intentional, ignore this warning",
        effective_repo = effective.repository,
        effective_tag = effective.tag,
        builtin_repo = builtin.image.repository,
        builtin_tag = builtin.image.tag,
    ));
    pass.publish(warning("StaleDefaultImage", note)).await;
}

/// `adminCredentials` supersedes `appConfig.transmission.auth` (#542).
async fn deprecated_transmission_auth(pass: &Pass<'_>) {
    let spec = &pass.app.spec;
    if spec.app == AppType::Transmission
        && spec.admin_credentials.is_some()
        && matches!(&spec.app_config, Some(AppConfig::Transmission(tc)) if tc.auth.is_some())
    {
        let note = TenantSafeMessage::new(
            "appConfig.transmission.auth is deprecated since v1.3 and ignored while \
             spec.adminCredentials is set — remove appConfig.transmission.auth",
        );
        pass.publish(warning("DeprecatedTransmissionAuth", note))
            .await;
    }
}

/// A requested migration that the gates stop must not be silent (#547).
async fn skipped_seerr_migration(pass: &Pass<'_>) {
    if !servarr_resources::seerr_migration::requested(&pass.app.spec) {
        return;
    }
    let blockers = servarr_resources::seerr_migration::blockers(&pass.app.spec);
    if blockers.is_empty() {
        return;
    }
    let note = TenantSafeMessage::new(format!(
        "appConfig.seerr.migrateConfigOwnership does not run while these are set: {}",
        blockers.join(", ")
    ));
    pass.publish(warning("SeerrMigrationSkipped", note)).await;
}
