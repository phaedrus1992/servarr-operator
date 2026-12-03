//! PVC claims for a `ServarrApp`.
//!
//! Storage-class resolution lives in [`plan`], so the #820 precedence is testable without a
//! cluster. This module only turns the plan into the claim list for one app.

use k8s_openapi::api::core::v1::{
    PersistentVolumeClaim, PersistentVolumeClaimSpec, VolumeResourceRequirements,
};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use servarr_crds::{AppConfig, AppDefaults, ServarrApp, SshMode};
use std::collections::BTreeMap;

use crate::common;
use plan::PvcBuildPlan;

mod plan;

pub use plan::PvcBuildPlan as PvcPlan;

/// # Errors
///
/// Two independent causes:
/// - `app.spec.app` has no `image-defaults.toml` entry or an unrecognized security profile (see
///   [`AppDefaults::try_for_app`]). Not reachable for any real `ServarrApp`: `spec.app` is a
///   closed [`servarr_crds::AppType`] enum, and
///   `AppDefaults::validate_all()`/`validate_all_passes_for_every_app_type` (servarr-crds'
///   `defaults_tests.rs`) prove every variant resolves. Kept as a `Result` rather than an
///   infallible call so a future `AppType` variant added without a matching
///   `image-defaults.toml` entry fails loudly here (and in that test) instead of panicking.
/// - `resolve_persistence`'s mount-path-collision check. This one *is* reachable for a real
///   `ServarrApp`: the admission webhook that normally catches it at apply-time is optional
///   (`WEBHOOK_ENABLED`), so a CR created without it running -- or whose collision only appears
///   after an operator upgrade adds a new operator-reserved mount -- can still exist in-cluster.
///
/// `default_storage_class` is the operator-wide `DEFAULT_CONFIG_STORAGE_CLASS` setting (#820).
pub fn build_all(
    app: &ServarrApp,
    default_storage_class: Option<&str>,
) -> Result<PvcBuildPlan, String> {
    let defaults = AppDefaults::try_for_app(&app.spec.app)
        .inspect_err(|e| common::log_app_defaults_error(app, e))?;
    let persistence = defaults
        .resolve_persistence(app)
        .inspect_err(|e| common::log_app_defaults_error(app, e))?;

    let mut plan = plan::plan_for(app, &persistence.volumes, default_storage_class);

    // Shell mode: one read-write PVC per user for persistent ~/.ssh state
    // (known_hosts, config, identity files).
    if let Some(AppConfig::SshBastion(ref sc)) = app.spec.app_config {
        for user in &sc.users {
            if user.mode == SshMode::Shell {
                plan.claims.push(build_ssh_home_pvc(app, &user.name));
            }
        }
    }

    // Derive the cleanup list from the final claim set so the two cannot diverge: orphan
    // cleanup detaches these ownerReferences before it deletes a child.
    plan.claim_names.extend(
        plan.claims
            .iter()
            .filter_map(|claim| claim.metadata.name.clone()),
    );
    plan.claim_names.sort_unstable();
    plan.claim_names.dedup();

    Ok(plan)
}

fn build_ssh_home_pvc(app: &ServarrApp, username: &str) -> PersistentVolumeClaim {
    PersistentVolumeClaim {
        metadata: common::metadata(app, &format!("ssh-home-{username}")),
        spec: Some(PersistentVolumeClaimSpec {
            access_modes: Some(vec!["ReadWriteOnce".into()]),
            resources: Some(VolumeResourceRequirements {
                requests: Some(BTreeMap::from([(
                    "storage".into(),
                    Quantity("10Mi".into()),
                )])),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}
